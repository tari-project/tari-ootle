//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{collections::HashMap, ops::Range};

use log::info;
use ootle_byte_type::ToByteType;
use tari_engine_types::{indexed_value::decode_value_at_path, substate::SubstateDiff};
use tari_ootle_common_types::{InputDeclaration, SubstateVersion, optional::Optional};
use tari_ootle_transaction::args;
use tari_ootle_wallet_sdk::models::Account;
use tari_template_lib_types::{
    Amount,
    ComponentAddress,
    ResourceAddress,
    ResourceType,
    VaultId,
    constants::{DEFAULT_DIVISIBILITY, TARI_TOKEN},
};

use crate::{faucet::Faucet, runner::Runner, timer::TraceTimer};

pub struct TariSwap {
    pub component_address: ComponentAddress,
    pub vaults: HashMap<ResourceAddress, VaultId>,
    pub lp_resource_address: ResourceAddress,
}

impl Runner {
    pub async fn create_tariswaps(
        &mut self,
        in_account: &Account,
        faucet: &Faucet,
        num_tariswaps: usize,
    ) -> anyhow::Result<Vec<TariSwap>> {
        let key = self.sdk.key_manager_api().derive_account_key(0)?;

        let fee_vault = self
            .sdk
            .accounts_api()
            .get_vault_by_resource(&in_account.component_address, &TARI_TOKEN)?;

        let transaction = self
            .new_transaction_builder()
            .pay_fee_from_component(
                in_account.component_address,
                Amount::from_usize(num_tariswaps) * crate::MAX_FEE,
            )
            .then(|mut builder| {
                for _ in 0..num_tariswaps {
                    builder = builder.call_function(self.tariswap_template, "new", args![
                        TARI_TOKEN,
                        faucet.resource_address,
                        1 // fee
                    ]);
                }
                builder
            })
            .with_inputs([
                InputDeclaration::write(in_account.component_address),
                InputDeclaration::write(fee_vault.id),
                InputDeclaration::write(TARI_TOKEN),
                InputDeclaration::write(faucet.resource_address),
            ])
            .build_and_seal(&key.key);

        let finalize = self.submit_transaction_and_wait(transaction).await?;
        let diff = finalize.result.any_accept().unwrap();
        Ok(diff
            .up_iter()
            .filter_map(|(addr, value)| {
                let addr = addr.as_component_address().filter(|_| {
                    *value.substate_value().component().unwrap().template_address() == self.tariswap_template
                })?;
                // TariSwapPool fields are minicbor-tagged in declaration order:
                // 0 = pools, 1 = lp_resource (see templates/tariswap/src/lib.rs).
                let vaults = decode_value_at_path(value.substate_value().component().unwrap().state(), "$.0")
                    .unwrap()
                    .unwrap();
                let lp_resource_address =
                    decode_value_at_path(value.substate_value().component().unwrap().state(), "$.1")
                        .unwrap()
                        .unwrap();
                Some(TariSwap {
                    component_address: addr,
                    vaults,
                    lp_resource_address,
                })
            })
            .collect())
    }

    #[allow(clippy::too_many_lines)]
    pub async fn add_liquidity(
        &mut self,
        tariswaps: &[TariSwap],
        primary_account: &Account,
        accounts: &[Account],
        amount_a: Amount,
        amount_b: Amount,
        faucet: &Faucet,
    ) -> anyhow::Result<()> {
        let primary_account_key = self
            .sdk
            .key_manager_api()
            .get_public_key(primary_account.owner_key_id.expect("no owner key id"))?;
        let primary_account_pk = primary_account_key.public_key().to_byte_type();

        const BATCH_SIZE: usize = 100;
        let mut tx_ids = Vec::with_capacity(tariswaps.len());

        for batch in batch_ranges(tariswaps.len(), BATCH_SIZE) {
            let batch_start = batch.start;
            let batch_end = batch.end;
            let _timer = TraceTimer::info("tariswap", "add_liquidity").with_iterations(batch.len());

            for (i, tariswap) in tariswaps[batch]
                .iter()
                .enumerate()
                .map(|(offset, t)| (batch_start + offset, t))
            {
                let account = &accounts[i % accounts.len()];
                let xtr_vault = self
                    .sdk
                    .accounts_api()
                    .get_vault_by_resource(&account.component_address, &TARI_TOKEN)?;
                let faucet_vault = self
                    .sdk
                    .accounts_api()
                    .get_vault_by_resource(&account.component_address, &faucet.resource_address)?;
                let maybe_lp_vault = self
                    .sdk
                    .accounts_api()
                    .get_vault_by_resource(&account.component_address, &tariswap.lp_resource_address)
                    .optional()?;

                let transaction = self
                    .new_transaction_builder()
                    .with_inputs(maybe_lp_vault.map(|v| InputDeclaration::write(v.id)))
                    .with_inputs([
                        InputDeclaration::write(account.component_address),
                        InputDeclaration::write(xtr_vault.id),
                        InputDeclaration::write(faucet_vault.id),
                        InputDeclaration::write(tariswap.component_address),
                        InputDeclaration::write(tariswap.lp_resource_address),
                        InputDeclaration::write(faucet.resource_address),
                    ])
                    .with_inputs(tariswap.vaults.values().map(|v| InputDeclaration::write(*v)))
                    .pay_fee_from_component(account.component_address, crate::MAX_FEE)
                    .call_method(account.component_address, "withdraw", args![TARI_TOKEN, amount_a])
                    .put_last_instruction_output_on_workspace("a")
                    .call_method(account.component_address, "withdraw", args![
                        faucet.resource_address,
                        amount_b
                    ])
                    .put_last_instruction_output_on_workspace("b")
                    .call_method(tariswap.component_address, "add_liquidity", args![
                        Workspace("a"),
                        Workspace("b")
                    ])
                    .put_last_instruction_output_on_workspace("lp")
                    .call_method(account.component_address, "deposit", args![Workspace("lp")])
                    .finish();

                // First sign with the account key to authorize the use of the account component
                let transaction = self.sdk.signer_api().authorize(
                    &primary_account_pk,
                    &[account.owner_key_id.expect("no owner key id")],
                    &[],
                    transaction,
                )?;

                // Then sign with the primary account key to pay the fee
                let transaction = self.sdk.signer_api().sign(primary_account_key.key_id(), transaction)?;

                assert!(
                    transaction.verify_all_signatures(),
                    "Transaction signature verification failed"
                );

                tx_ids.push((
                    account.component_address,
                    tariswap.lp_resource_address,
                    self.submit_transaction(transaction).await?,
                ));
            }

            info!("⏳️ Added liquidity to pools {batch_start}-{batch_end}");
        }

        info!("⏳️ Waiting for {} transactions to finalize", tariswaps.len());
        for (account, lp_resource, tx_id) in tx_ids.drain(..) {
            let result = self.wait_for_transaction(tx_id).await?;
            if let Some(reject) = result.result.any_reject() {
                return Err(anyhow::anyhow!("Transaction failed: {}", reject));
            }
            let diff = result.result.any_accept().unwrap();
            let (lp_vault, lp_resource_type) = find_lp_vault(diff, lp_resource)
                .ok_or_else(|| anyhow::anyhow!("LP Vault not found in {tx_id} result"))?;
            self.sdk.accounts_api().add_vault(
                account,
                lp_vault,
                SubstateVersion::ZERO,
                lp_resource,
                lp_resource_type,
                Some("LP".to_string()),
                DEFAULT_DIVISIBILITY,
            )?;
        }

        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    pub async fn do_tariswap_swaps(
        &mut self,
        tariswaps: &[TariSwap],
        primary_account: &Account,
        accounts: &[Account],
        amount_a_for_b: Amount,
        amount_b_for_a: Amount,
        faucet: &Faucet,
    ) -> anyhow::Result<()> {
        const SWAP_FEE: u64 = crate::MAX_FEE;
        let primary_account_key = self
            .sdk
            .key_manager_api()
            .get_public_key(primary_account.owner_key_id.expect("no owner key id"))?;
        let primary_account_pk = primary_account_key.public_key.to_byte_type();

        let mut tx_ids = vec![];
        // Swap XTR for faucet
        for i in 0..5 {
            for (i, account) in accounts.iter().enumerate().skip(i * 200).take(200) {
                let tariswap = &tariswaps[i % tariswaps.len()];
                let xtr_vault = self
                    .sdk
                    .accounts_api()
                    .get_vault_by_resource(&account.component_address, &TARI_TOKEN)?;
                let faucet_vault = self
                    .sdk
                    .accounts_api()
                    .get_vault_by_resource(&account.component_address, &faucet.resource_address)?;
                let maybe_lp_vault = self
                    .sdk
                    .accounts_api()
                    .get_vault_by_resource(&account.component_address, &tariswap.lp_resource_address)
                    .optional()?;
                let transaction = self
                    .new_transaction_builder()
                    .with_inputs(maybe_lp_vault.map(|v| InputDeclaration::write(v.id)))
                    .with_inputs([
                        InputDeclaration::write(account.component_address),
                        InputDeclaration::write(xtr_vault.id),
                        InputDeclaration::write(faucet_vault.id),
                        InputDeclaration::write(tariswap.component_address),
                        InputDeclaration::write(faucet.resource_address),
                        InputDeclaration::write(TARI_TOKEN),
                        InputDeclaration::write(tariswap.lp_resource_address),
                    ])
                    .with_inputs(tariswap.vaults.values().map(|v| InputDeclaration::write(*v)))
                    .pay_fee_from_component(account.component_address, SWAP_FEE)
                    .call_method(account.component_address, "withdraw", args![TARI_TOKEN, amount_a_for_b])
                    .put_last_instruction_output_on_workspace("a")
                    .call_method(tariswap.component_address, "swap", args![
                        Workspace("a"),
                        faucet.resource_address,
                    ])
                    .put_last_instruction_output_on_workspace("swapped")
                    .call_method(account.component_address, "deposit", args![Workspace("swapped")])
                    .finish();

                let transaction = self.sdk.signer_api().authorize(
                    &primary_account_pk,
                    &[account.owner_key_id.expect("no owner key id")],
                    &[],
                    transaction,
                )?;

                let transaction = self.sdk.signer_api().sign(primary_account_key.key_id(), transaction)?;

                tx_ids.push(self.submit_transaction(transaction).await?);
            }

            for (j, tx_id) in tx_ids.drain(..).enumerate() {
                self.wait_for_transaction(tx_id).await?;
                info!("Swap {n} for {amount_a_for_b} XTR -> FAUCET", n = i * 200 + j + 1);
            }
        }

        // Swap faucet for XTR
        for i in 0..5 {
            for (i, account) in accounts.iter().enumerate().skip(i * 200).take(200) {
                let xtr_vault = self
                    .sdk
                    .accounts_api()
                    .get_vault_by_resource(&account.component_address, &TARI_TOKEN)?;
                let faucet_vault = self
                    .sdk
                    .accounts_api()
                    .get_vault_by_resource(&account.component_address, &faucet.resource_address)?;
                let tariswap = &tariswaps[i % tariswaps.len()];
                let transaction = self
                    .new_transaction_builder()
                    .with_inputs([
                        InputDeclaration::write(account.component_address),
                        InputDeclaration::write(xtr_vault.id),
                        InputDeclaration::write(faucet_vault.id),
                        InputDeclaration::write(tariswap.component_address),
                        InputDeclaration::write(faucet.resource_address),
                        InputDeclaration::write(TARI_TOKEN),
                        InputDeclaration::write(tariswap.lp_resource_address),
                    ])
                    .with_inputs(tariswap.vaults.values().map(|v| InputDeclaration::write(*v)))
                    .pay_fee_from_component(account.component_address, SWAP_FEE)
                    .call_method(account.component_address, "withdraw", args![
                        faucet.resource_address,
                        amount_b_for_a
                    ])
                    .put_last_instruction_output_on_workspace("b")
                    .call_method(tariswap.component_address, "swap", args![Workspace("b"), TARI_TOKEN,])
                    .put_last_instruction_output_on_workspace("swapped")
                    .call_method(account.component_address, "deposit", args![Workspace("swapped")])
                    .finish();

                let transaction = self
                    .sdk
                    .signer_api()
                    .sign(account.owner_key_id().expect("no owner key id"), transaction)?;

                tx_ids.push(self.submit_transaction(transaction).await?);
            }

            for (j, tx_id) in tx_ids.drain(..).enumerate() {
                self.wait_for_transaction(tx_id).await?;
                info!("Swap {n} for {amount_b_for_a} FAUCET -> XTR", n = i * 200 + j + 1);
            }
        }

        Ok(())
    }
}

fn batch_ranges(total: usize, batch_size: usize) -> impl Iterator<Item = Range<usize>> {
    (0..total)
        .step_by(batch_size)
        .map(move |start| start..(start + batch_size).min(total))
}

fn find_lp_vault(diff: &SubstateDiff, lp_resource: ResourceAddress) -> Option<(VaultId, ResourceType)> {
    diff.up_iter().find_map(|(addr, s)| {
        let addr = addr.as_vault_id()?;
        let vault = s.substate_value().vault()?;
        if *vault.resource_address() == lp_resource {
            Some((addr, vault.resource_type()))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use tari_engine_types::{resource_container::ResourceContainer, substate::Substate, vault::Vault};
    use tari_template_lib_types::ObjectKey;

    use super::*;

    #[test]
    fn batch_ranges_includes_partial_trailing_batches() {
        assert_eq!(batch_ranges(0, 100).collect::<Vec<_>>(), Vec::<Range<usize>>::new());
        assert_eq!(batch_ranges(1, 100).collect::<Vec<_>>(), vec![0..1]);
        assert_eq!(batch_ranges(50, 100).collect::<Vec<_>>(), vec![0..50]);
        assert_eq!(batch_ranges(100, 100).collect::<Vec<_>>(), vec![0..100]);
        assert_eq!(batch_ranges(150, 100).collect::<Vec<_>>(), vec![0..100, 100..150]);
    }

    #[test]
    fn find_lp_vault_returns_fungible_resource_type() {
        let lp_resource = ResourceAddress::new(ObjectKey::from_array([0x11; ObjectKey::LENGTH]));
        let lp_vault_id = VaultId::new(ObjectKey::from_array([0x22; ObjectKey::LENGTH]));
        let mut diff = SubstateDiff::new();
        diff.up(
            lp_vault_id.into(),
            Substate::new(
                0,
                Vault::new(ResourceContainer::public_fungible(lp_resource, Amount::new(100))),
            ),
        );

        assert_eq!(find_lp_vault(&diff, lp_resource), Some((lp_vault_id, ResourceType::Fungible)));
    }
}
