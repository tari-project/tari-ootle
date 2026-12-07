//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    path::Path,
    str::FromStr,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use log::info;
use tari_crypto::tari_utilities::SafePassword;
use tari_engine_types::commit_result::FinalizeResult;
use tari_ootle_common_types::Epoch;
use tari_ootle_transaction::{Network, Transaction, TransactionBuilder, TransactionId};
use tari_ootle_wallet_sdk::{
    IndexerTrust,
    WalletSdk as Sdk,
    WalletSdkConfig,
    apis::transaction::Submission,
    cipher_seed::CipherSeedRestore,
    local_key_store::LocalKeyStore,
    models::{EpochBirthday, TransactionStatus, WalletTransaction},
    network::WalletNetworkInterface,
};
use tari_ootle_wallet_sdk_services::indexer_rest_api::IndexerRestApiNetworkInterface;
use tari_ootle_wallet_storage_sqlite::SqliteWalletStore;
use tari_template_lib_types::TemplateAddress;
use tokio::time::sleep;
use url::Url;

use crate::{cli::CommonArgs, stats::Stats, templates::get_templates};

pub struct TariswapTestSdkSpec;

impl tari_ootle_wallet_sdk::WalletSdkSpec for TariswapTestSdkSpec {
    type KeyStore = LocalKeyStore;
    type NetworkInterface = IndexerRestApiNetworkInterface;
    type Store = SqliteWalletStore;
}

type WalletSdk = Sdk<TariswapTestSdkSpec>;
pub struct Runner {
    pub(crate) sdk: WalletSdk,
    pub(crate) cli: CommonArgs,
    pub(crate) faucet_template: TemplateAddress,
    pub(crate) tariswap_template: TemplateAddress,
    pub(crate) stats: Stats,
    /// Validity window shared by every transaction the bench builds, resolved once at startup. A
    /// bench run is short relative to this, so a single window covers the whole run.
    pub(crate) max_epoch: Epoch,
    /// Source of the per-transaction nonce. The transaction id excludes the seal signature, so
    /// the nonce is what makes each member of a batch that repeats the same instructions over the
    /// same unversioned inputs (pool creation, swaps) a distinct transaction.
    next_nonce: AtomicU64,
}

/// Epochs past the epoch at startup that bench transactions stay valid for.
const BENCH_TRANSACTION_VALIDITY_EPOCHS: u64 = 10;

impl Runner {
    pub async fn init(cli: CommonArgs) -> anyhow::Result<Self> {
        let sdk = initialize_wallet_sdk(&cli.db_path, cli.indexer_url.clone(), cli.network)?;
        let (faucet_template, tariswap_template) = get_templates(&cli).await?;
        let current_epoch = sdk.get_network_interface().get_current_epoch().await?;
        let max_epoch = Epoch(current_epoch.as_u64() + BENCH_TRANSACTION_VALIDITY_EPOCHS);
        Ok(Self {
            sdk,
            cli,
            faucet_template,
            tariswap_template,
            stats: Stats::default(),
            max_epoch,
            next_nonce: AtomicU64::new(0),
        })
    }

    pub async fn submit_transaction_and_wait(&mut self, transaction: Transaction) -> anyhow::Result<FinalizeResult> {
        let tx_id = self.submit_transaction(transaction).await?;
        let finalize = self.wait_for_transaction(tx_id).await?;
        Ok(finalize)
    }

    pub async fn submit_transaction(&mut self, transaction: Transaction) -> anyhow::Result<TransactionId> {
        let tx_id = self
            .sdk
            .transaction_api()
            .insert_new_transaction(transaction, None, &[], false, &[])?;

        loop {
            match self.sdk.transaction_api().submit_transaction(tx_id).await? {
                Submission::Submitted => break,
                Submission::Rejected => anyhow::bail!("Transaction {tx_id} was rejected"),
                Submission::Deferred => sleep(Duration::from_secs(1)).await,
            }
        }

        self.stats.inc_transaction();
        Ok(tx_id)
    }

    pub async fn wait_for_transaction(&mut self, tx_id: TransactionId) -> anyhow::Result<FinalizeResult> {
        loop {
            let Some(tx) = self
                .sdk
                .transaction_api()
                .check_and_store_finalized_transaction(tx_id)
                .await?
            else {
                sleep(Duration::from_secs(1)).await;
                continue;
            };

            let Some(finalize) = resolve_transaction_outcome(&tx)? else {
                sleep(Duration::from_secs(1)).await;
                continue;
            };

            if let Some(execution_time) = tx.execution_time {
                self.stats.add_execution_time(execution_time);
            }
            if let Some(finalized_time) = tx.finalized_time {
                self.stats.add_time_to_finalize(finalized_time);
            }

            self.stats
                .add_substate_created(finalize.result.any_accept().unwrap().up_len());

            return Ok(finalize.clone());
        }
    }

    pub fn log_stats(&self) {
        info!("Stats:");
        info!("  - Num transactions: {}", self.stats.num_transactions());
        info!("  - Total execution time: {:.2?}", self.stats.total_execution_time());
        info!(
            "  - Total time to finalize: {:.2?}",
            self.stats.total_time_to_finalize()
        );
        info!("  - Num substates created: {}", self.stats.num_substates_created());
    }

    pub fn new_transaction_builder(&self) -> TransactionBuilder {
        Transaction::builder(self.cli.network, self.max_epoch)
            .with_nonce(self.next_nonce.fetch_add(1, Ordering::Relaxed))
    }
}

fn initialize_wallet_sdk<P: AsRef<Path>>(
    db_path: P,
    indexer_url: Url,
    network: Network,
) -> Result<WalletSdk, anyhow::Error> {
    let store = SqliteWalletStore::try_open(db_path)?;
    store.run_migrations()?;

    let sdk_config = WalletSdkConfig {
        network,
        override_keyring_password: Some(SafePassword::from_str("N3Va g0nn4 gu355").unwrap()),
        indexer_trust: IndexerTrust::default(),
    };
    let indexer = IndexerRestApiNetworkInterface::new(indexer_url);
    let mut sdk = WalletSdk::initialize_with_local_key_store(store, indexer, sdk_config, EpochBirthday::far_future())?;
    sdk.initialize_cipher_seed(CipherSeedRestore::CreateNewIfRequired)?;
    Ok(sdk)
}

fn resolve_transaction_outcome(tx: &WalletTransaction) -> anyhow::Result<Option<&FinalizeResult>> {
    if let Some(ref finalize) = tx.finalize {
        if !finalize.is_full_accept() {
            let reason = finalize
                .result
                .any_reject()
                .map(|r| format!("{r:?}"))
                .unwrap_or_else(|| format!("{:?}", finalize.result));
            return Err(anyhow::anyhow!("Transaction {} failed: {reason}", tx.id));
        }
        return Ok(Some(finalize));
    }

    match tx.status {
        TransactionStatus::Rejected | TransactionStatus::InvalidTransaction | TransactionStatus::OnlyFeeAccepted => {
            Err(anyhow::anyhow!(
                "Transaction {} failed with status {:?}: {}",
                tx.id,
                tx.status,
                tx.failure_reason_as_string()
                    .unwrap_or_else(|| "no reason provided".to_string())
            ))
        },
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use tari_crypto::ristretto::RistrettoSecretKey;
    use tari_engine_types::{
        commit_result::{RejectReason, TransactionResult},
        fees::FeeReceipt,
        substate::SubstateDiff,
    };
    use tari_ootle_transaction::PrunedTransaction;
    use tari_template_lib_types::Hash32;
    use time::PrimitiveDateTime;

    use super::*;

    fn wallet_tx(
        status: TransactionStatus,
        finalize: Option<FinalizeResult>,
        invalid_reason: Option<&str>,
    ) -> WalletTransaction {
        let tx = Transaction::builder(Network::LocalNet, Epoch(1)).build_and_seal(&RistrettoSecretKey::default());
        WalletTransaction {
            id: tx.calculate_id(),
            transaction: PrunedTransaction::from(tx),
            status,
            finalize,
            final_fee: None,
            qcs: vec![],
            invalid_reason: invalid_reason.map(str::to_string),
            execution_time: None,
            finalized_time: None,
            new_account_info: None,
            is_dry_run: false,
            submitted_at: None,
            last_update_time: PrimitiveDateTime::MIN,
        }
    }

    #[test]
    fn terminal_failure_without_finalize_returns_error() {
        let expired = wallet_tx(TransactionStatus::InvalidTransaction, None, Some("expired"));
        let err = resolve_transaction_outcome(&expired).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("InvalidTransaction") && msg.contains("expired"), "{msg}");

        let aborted = wallet_tx(TransactionStatus::Rejected, None, None);
        let err = resolve_transaction_outcome(&aborted).unwrap_err();
        assert!(err.to_string().contains("Rejected"), "{err}");
    }

    #[test]
    fn pending_without_finalize_continues_polling() {
        let pending = wallet_tx(TransactionStatus::Pending, None, None);
        assert!(resolve_transaction_outcome(&pending).unwrap().is_none());
    }

    #[test]
    fn accepted_and_rejected_finalize_outcomes() {
        let accepted_finalize = FinalizeResult::new(
            Hash32::default(),
            vec![],
            vec![],
            TransactionResult::Accept(SubstateDiff::new()),
            FeeReceipt::default(),
        );
        let accepted = wallet_tx(TransactionStatus::Accepted, Some(accepted_finalize), None);
        assert!(resolve_transaction_outcome(&accepted).unwrap().is_some());

        let rejected_finalize = FinalizeResult::new_rejected(
            Hash32::default(),
            RejectReason::execution_failure_unclassified("boom"),
        );
        let rejected = wallet_tx(TransactionStatus::Rejected, Some(rejected_finalize), None);
        assert!(resolve_transaction_outcome(&rejected).is_err());
    }
}
