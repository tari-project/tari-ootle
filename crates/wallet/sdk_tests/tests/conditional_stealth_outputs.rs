//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! How a spending account treats stealth outputs that commit to a condition root. The wallet cannot see which
//! conditions the root commits to, so another party may be able to spend such an output.

mod support;

use ootle_byte_type::{FromByteType, ToByteType};
use tari_crypto::{keys::PublicKey as _, ristretto::RistrettoPublicKey};
use tari_engine_types::{Utxo, UtxoOutput, crypto::OutputBody};
use tari_ootle_address::RistrettoOotleAddress;
use tari_ootle_common_types::Epoch;
use tari_ootle_wallet_sdk::{
    apis::{
        stealth_outputs::{Candidates, MAX_TRANSFER_INPUTS, StealthOutputsApi, StealthOutputsApiError},
        stealth_transfer::{InputSelection, TransferOutput, TransferStatementSpec},
    },
    crypto::pay_to::PayTo,
    models::{AccountWithAddress, KeyBranch, KeyId, OutputStatus, StealthOutputModel},
};
use tari_template_lib::types::{
    Amount,
    Hash32,
    UtxoAddress,
    access_rules::AccessRule,
    constants::STEALTH_TARI_RESOURCE_ADDRESS,
    crypto::PedersenCommitmentBytes,
    stealth::SpendAuthorization,
};

use crate::support::{PanicNetworkInterface, Test, TestSdkSpec};

/// A wallet with one spending account, at the address the scanner derives from the account's key.
struct SpendingWallet {
    test: Test,
    account: AccountWithAddress,
}

impl SpendingWallet {
    fn new() -> Self {
        let test = Test::without_accounts(PanicNetworkInterface);
        let account_key = test
            .sdk()
            .key_manager_api()
            .derive_account_address(0)
            .unwrap()
            .address
            .account_key
            .to_byte_type();
        let accounts = test.sdk().accounts_api();
        let component_address = accounts.derive_account_address_from_public_key(&account_key);
        accounts
            .add_account(
                Some("spending"),
                &component_address,
                KeyId::derived(KeyBranch::ViewOnlyKey, 0),
                KeyId::derived(KeyBranch::Account, 0),
                Epoch::zero(),
                true,
                true,
            )
            .unwrap();
        let account = accounts.get_account_by_address(&component_address).unwrap();
        Self { test, account }
    }

    fn outputs(&self) -> StealthOutputsApi<'_, TestSdkSpec> {
        self.test.sdk().stealth_outputs_api()
    }

    /// An on-chain UTXO encrypted and tagged for the account's view key, with the authorisation `pay_to` creates.
    fn incoming_utxo(&self, value: u64, pay_to: PayTo) -> (UtxoAddress, Utxo) {
        let address: RistrettoOotleAddress = self.account.address().try_from_byte_type().unwrap();
        let created = self
            .outputs()
            .create_output_witness(&address, value, &STEALTH_TARI_RESOURCE_ADDRESS, None, None, pay_to)
            .unwrap();
        let commitment: PedersenCommitmentBytes = created.witness.to_commitment().to_byte_type();
        let utxo = Utxo::new(UtxoOutput {
            output: OutputBody {
                public_nonce: created.witness.sender_public_nonce.to_byte_type(),
                encrypted_data: created.witness.encrypted_data.clone(),
                minimum_value_promise: 0,
                viewable_balance: None,
            },
            auth: created.auth,
            tag: created.tag,
        });
        (UtxoAddress::new(STEALTH_TARI_RESOURCE_ADDRESS, commitment.into()), utxo)
    }

    /// A UTXO the account's spend key can spend, which also commits to a condition root.
    fn incoming_key_and_script_utxo(&self, value: u64) -> (UtxoAddress, Utxo) {
        let (address, mut utxo) = self.incoming_utxo(value, PayTo::StealthPublicKey);
        let output = utxo.output.as_mut().unwrap();
        output.auth = SpendAuthorization::KeyAndScript {
            spend_key: *output.auth.spend_key().unwrap(),
            condition_root: Hash32::from_array([7; 32]),
        };
        (address, utxo)
    }

    /// Scans `utxo` into the wallet and returns how the wallet holds it.
    fn scan(&self, address: &UtxoAddress, utxo: &Utxo) -> StealthOutputModel {
        self.outputs()
            .verify_and_update_outputs([(address.clone(), utxo)])
            .unwrap();
        self.stored(address)
    }

    fn stored(&self, address: &UtxoAddress) -> StealthOutputModel {
        self.outputs()
            .utxos_get_many(
                &STEALTH_TARI_RESOURCE_ADDRESS,
                Some(self.account.component_address()),
                None,
            )
            .unwrap()
            .into_iter()
            .find(|output| output.to_utxo_address() == *address)
            .expect("output is stored")
    }

    #[track_caller]
    fn assert_balance(&self, expected: u64) {
        let account = self.account.component_address();
        let total = self
            .outputs()
            .get_unspent_balance(&STEALTH_TARI_RESOURCE_ADDRESS)
            .unwrap();
        assert_eq!(total.balance, expected);
        let by_account = self
            .outputs()
            .get_unspent_balance_for_account_resource(account, &STEALTH_TARI_RESOURCE_ADDRESS)
            .unwrap();
        assert_eq!(by_account, expected);
        let listed = self.outputs().get_unspent_outputs_by_account(account, false).unwrap();
        assert_eq!(listed.iter().map(|output| output.value).sum::<u64>(), expected);
    }

    /// Asserts that selecting by amount, from every output or from `named`, reaches `available` and no more.
    #[track_caller]
    fn assert_selectable(&self, named: &[UtxoAddress], available: u64) {
        let account = self.account.component_address();
        for among in [Candidates::All, Candidates::Only(named)] {
            let lock = self.test.new_lock();
            let err = self
                .outputs()
                .lock_outputs_for_at_least_amount(
                    account,
                    &STEALTH_TARI_RESOURCE_ADDRESS,
                    lock.id(),
                    available + 1,
                    MAX_TRANSFER_INPUTS,
                    among,
                )
                .unwrap_err();
            assert!(matches!(err, StealthOutputsApiError::InsufficientFunds), "{err}");
            let (_, total) = self
                .outputs()
                .lock_outputs_until_partial_amount(
                    account,
                    &STEALTH_TARI_RESOURCE_ADDRESS,
                    Amount::from(available + 1),
                    lock.id(),
                    MAX_TRANSFER_INPUTS,
                    among,
                )
                .unwrap();
            assert_eq!(total, available);
        }
    }
}

#[test]
fn script_output_is_held_invalid_and_never_counts_as_balance() {
    let wallet = SpendingWallet::new();
    let (address, utxo) = wallet.incoming_utxo(1_000, PayTo::AccessRule(AccessRule::AllowAll));
    assert!(matches!(utxo.output().unwrap().auth, SpendAuthorization::Script(_)));

    let held = wallet.scan(&address, &utxo);

    assert_eq!(held.value, 1_000);
    assert_eq!(held.status, OutputStatus::Invalid);
    wallet.assert_balance(0);
    wallet.assert_selectable(&[address], 0);
}

#[test]
fn key_and_script_output_is_held_outside_the_balance_and_automatic_selection() {
    let wallet = SpendingWallet::new();
    let (key_address, key_utxo) = wallet.incoming_utxo(50, PayTo::StealthPublicKey);
    let (conditional_address, conditional_utxo) = wallet.incoming_key_and_script_utxo(1_000);

    assert_eq!(wallet.scan(&key_address, &key_utxo).status, OutputStatus::Unspent);
    assert_eq!(
        wallet.scan(&conditional_address, &conditional_utxo).status,
        OutputStatus::Unspent
    );

    wallet.assert_balance(50);
    wallet.assert_selectable(&[key_address, conditional_address], 50);
}

#[test]
fn key_and_script_output_with_a_foreign_spend_key_is_invalid() {
    let wallet = SpendingWallet::new();
    let (address, mut utxo) = wallet.incoming_utxo(1_000, PayTo::StealthPublicKey);
    let (_, foreign_key) = RistrettoPublicKey::random_keypair(&mut rand::rng());
    utxo.output.as_mut().unwrap().auth = SpendAuthorization::KeyAndScript {
        spend_key: foreign_key.to_byte_type(),
        condition_root: Hash32::from_array([7; 32]),
    };

    assert_eq!(wallet.scan(&address, &utxo).status, OutputStatus::Invalid);

    wallet.assert_balance(0);
    let lock = wallet.test.new_lock();
    wallet
        .outputs()
        .lock_specific_outputs(
            wallet.account.component_address(),
            &STEALTH_TARI_RESOURCE_ADDRESS,
            lock.id(),
            &[address],
        )
        .unwrap_err();
}

#[test]
fn releasing_a_named_key_and_script_output_does_not_add_it_to_the_balance() {
    let wallet = SpendingWallet::new();
    let (address, utxo) = wallet.incoming_key_and_script_utxo(1_000);
    wallet.scan(&address, &utxo);

    let lock = wallet.test.new_lock();
    let inputs = wallet
        .outputs()
        .lock_specific_outputs(
            wallet.account.component_address(),
            &STEALTH_TARI_RESOURCE_ADDRESS,
            lock.id(),
            std::slice::from_ref(&address),
        )
        .unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(wallet.stored(&address).status, OutputStatus::LockedForSpend);
    drop(lock);

    assert_eq!(wallet.stored(&address).status, OutputStatus::Unspent);
    wallet.assert_balance(0);
}

#[test]
fn key_and_script_output_is_not_a_candidate_for_selection_by_amount() {
    let wallet = SpendingWallet::new();
    let (address, utxo) = wallet.incoming_key_and_script_utxo(1_000);
    wallet.scan(&address, &utxo);

    let lock = wallet.test.new_lock();
    let err = wallet
        .outputs()
        .ensure_spendable(wallet.account.component_address(), lock.id(), &[address])
        .unwrap_err();
    assert!(
        matches!(err, StealthOutputsApiError::InvalidParameter {
            param: "utxo_addresses",
            ..
        }),
        "{err}"
    );
}

#[tokio::test]
async fn key_and_script_output_can_be_swept_to_a_key_only_output() {
    let wallet = SpendingWallet::new();
    let (address, utxo) = wallet.incoming_key_and_script_utxo(1_000);
    let held = wallet.scan(&address, &utxo);

    let lock = wallet.test.new_lock();
    let created = wallet
        .test
        .sdk()
        .stealth_transfer_api()
        .create_transfer_statements(lock.id(), &[TransferStatementSpec {
            sender: wallet.account.clone(),
            resource_address: STEALTH_TARI_RESOURCE_ADDRESS,
            input_selection: InputSelection::Specific {
                utxo_addresses: vec![address],
            },
            outputs: vec![TransferOutput {
                address: wallet.account.address().clone(),
                revealed_amount: Amount::zero(),
                blinded_amount: 1_000,
                memo: None,
                pay_to: PayTo::StealthPublicKey,
            }],
        }])
        .await
        .unwrap();

    let statement = &created.statements[0];
    let inputs = &statement.inputs_statement.inputs;
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].commitment, held.commitment);
    assert!(inputs[0].witness.is_key_path());
    assert_eq!(created.utxo_signers.len(), 1);
    assert_eq!(created.utxo_signers[0].public_nonce, held.sender_public_nonce);
    assert!(matches!(
        statement.outputs_statement.outputs[0].auth,
        SpendAuthorization::Key(_)
    ));
    // The swept value counts as balance only once the sweep finalizes
    wallet.assert_balance(0);
}
