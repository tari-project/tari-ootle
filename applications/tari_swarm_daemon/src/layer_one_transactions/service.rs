//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::path::{Path, PathBuf};

use minotari_wallet_grpc_client::WalletGrpcClient;
use serde::de::DeserializeOwned;
use tari_ootle_common_types::layer_one_transaction::LayerOneTransactionDef;
use tokio::fs;

use super::submitter;

pub struct LayerOneTransactionService {
    watch_list: Vec<PathBuf>,
    submitter: submitter::LayerOneTransactionSubmitter,
}

impl LayerOneTransactionService {
    pub fn init(wallet_client: WalletGrpcClient<tonic::transport::Channel>) -> anyhow::Result<Self> {
        let submitter = submitter::LayerOneTransactionSubmitter::new(wallet_client);
        Ok(Self {
            watch_list: vec![],
            submitter,
        })
    }

    pub fn add_watch<P: AsRef<Path>>(&mut self, path: P) {
        let path = path.as_ref();
        assert!(path.is_dir(), "watch path must be a directory");
        let path_buf = path.to_path_buf();
        if !self.watch_list.contains(&path_buf) {
            self.watch_list.push(path_buf);
        }
    }

    async fn find_new_transaction_files(&self) -> anyhow::Result<Vec<PathBuf>> {
        let mut new_files = vec![];
        for path in &self.watch_list {
            if !path.exists() {
                continue;
            }
            let mut read_dir = fs::read_dir(path).await?;
            while let Some(entry) = read_dir.next_entry().await? {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "json") {
                    new_files.push(path);
                }
            }
        }
        Ok(new_files)
    }

    /// Processes every new `.json` file in the watched directories.
    ///
    /// Every file in the batch is attempted: a file that succeeds is renamed to `.json.processed` and
    /// recorded in [`ProcessBatchResult::processed`], while a file that fails to decode or submit is
    /// renamed to `.json.failed` and recorded in [`ProcessBatchResult::failed`] without stopping the
    /// remaining files. Filesystem errors from scanning or renaming propagate directly.
    ///
    /// NOTE: the future returns `Poll::Ready(Ok(_))` when no new files exist (not `Poll::Pending`), so
    /// callers polling in a loop should sleep between calls.
    pub async fn process_any(&mut self) -> anyhow::Result<ProcessBatchResult> {
        let new_files = self.find_new_transaction_files().await?;
        process_files(new_files, &mut self.submitter).await
    }
}

/// Outcome of a single [`LayerOneTransactionService::process_any`] pass.
pub struct ProcessBatchResult {
    pub processed: Vec<(LayerOneTransactionDef<serde_json::Value>, u64)>,
    pub failed: Vec<(PathBuf, anyhow::Error)>,
}

trait TransactionSubmitter {
    async fn submit_transaction(
        &mut self,
        transaction_def: LayerOneTransactionDef<serde_json::Value>,
    ) -> anyhow::Result<u64>;
}

impl TransactionSubmitter for submitter::LayerOneTransactionSubmitter {
    async fn submit_transaction(
        &mut self,
        transaction_def: LayerOneTransactionDef<serde_json::Value>,
    ) -> anyhow::Result<u64> {
        submitter::LayerOneTransactionSubmitter::submit_transaction(self, transaction_def).await
    }
}

async fn process_files<S: TransactionSubmitter>(
    new_files: Vec<PathBuf>,
    submitter: &mut S,
) -> anyhow::Result<ProcessBatchResult> {
    let mut processed = vec![];
    let mut failed = vec![];

    for path in new_files {
        log::info!("Processing file: {}", path.display());
        let transaction: LayerOneTransactionDef<serde_json::Value> = match decode_json_file(&path).await {
            Ok(transaction) => transaction,
            Err(err) => {
                log::error!("Failed to decode transaction file {}: {}", path.display(), err);
                fs::rename(&path, path.with_extension("json.failed")).await?;
                failed.push((path, err));
                continue;
            },
        };
        match submitter.submit_transaction(transaction.clone()).await {
            Ok(tx_id) => {
                log::info!("Transaction submitted successfully: {}", path.display());
                fs::rename(&path, path.with_extension("json.processed")).await?;
                processed.push((transaction, tx_id));
            },
            Err(err) => {
                log::error!("Failed to submit transaction: {}", err);
                fs::rename(&path, path.with_extension("json.failed")).await?;
                failed.push((path, err));
                continue;
            },
        }
    }

    Ok(ProcessBatchResult { processed, failed })
}

async fn decode_json_file<P: AsRef<Path>, T: DeserializeOwned>(path: P) -> anyhow::Result<T> {
    let file = fs::File::open(path).await?.into_std().await;
    let reader = std::io::BufReader::new(file);
    let t = serde_json::from_reader(reader)?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockSubmitter {
        fail_on_payload: Option<u64>,
        next_tx_id: u64,
    }

    impl TransactionSubmitter for MockSubmitter {
        async fn submit_transaction(
            &mut self,
            transaction_def: LayerOneTransactionDef<serde_json::Value>,
        ) -> anyhow::Result<u64> {
            if let Some(fail) = self.fail_on_payload &&
                transaction_def.payload.as_u64() == Some(fail)
            {
                anyhow::bail!("simulated submission failure");
            }
            let id = self.next_tx_id;
            self.next_tx_id += 1;
            Ok(id)
        }
    }

    fn valid_tx_json(n: u64) -> String {
        format!(r#"{{"payload_type":"ValidatorRegistration","payload":{n}}}"#)
    }

    #[tokio::test]
    async fn process_files_continues_after_malformed_json_file() {
        let dir = tempfile::tempdir().unwrap();
        let f1 = dir.path().join("01_valid.json");
        let f2 = dir.path().join("02_bad.json");
        let f3 = dir.path().join("03_valid.json");
        fs::write(&f1, valid_tx_json(1)).await.unwrap();
        fs::write(&f2, "{not valid json").await.unwrap();
        fs::write(&f3, valid_tx_json(3)).await.unwrap();

        let mut submitter = MockSubmitter {
            fail_on_payload: None,
            next_tx_id: 100,
        };
        let batch = process_files(vec![f1.clone(), f2.clone(), f3.clone()], &mut submitter)
            .await
            .unwrap();

        assert_eq!(batch.processed.len(), 2);
        assert_eq!(batch.processed[0].1, 100);
        assert_eq!(batch.processed[1].1, 101);
        assert_eq!(batch.failed.len(), 1);
        assert_eq!(batch.failed[0].0, f2);
        assert!(f1.with_extension("json.processed").exists());
        assert!(f2.with_extension("json.failed").exists());
        assert!(f3.with_extension("json.processed").exists());
    }

    #[tokio::test]
    async fn process_files_continues_after_submission_failure_and_keeps_prior_tx_ids() {
        let dir = tempfile::tempdir().unwrap();
        let f1 = dir.path().join("01_ok.json");
        let f2 = dir.path().join("02_fail.json");
        let f3 = dir.path().join("03_ok.json");
        fs::write(&f1, valid_tx_json(1)).await.unwrap();
        fs::write(&f2, valid_tx_json(2)).await.unwrap();
        fs::write(&f3, valid_tx_json(3)).await.unwrap();

        let mut submitter = MockSubmitter {
            fail_on_payload: Some(2),
            next_tx_id: 200,
        };
        let batch = process_files(vec![f1.clone(), f2.clone(), f3.clone()], &mut submitter)
            .await
            .unwrap();

        assert_eq!(batch.processed.len(), 2);
        assert_eq!(batch.processed[0].0.payload, serde_json::json!(1));
        assert_eq!(batch.processed[0].1, 200);
        assert_eq!(batch.processed[1].0.payload, serde_json::json!(3));
        assert_eq!(batch.processed[1].1, 201);
        assert_eq!(batch.failed.len(), 1);
        assert_eq!(batch.failed[0].0, f2);
        assert!(f1.with_extension("json.processed").exists());
        assert!(f2.with_extension("json.failed").exists());
        assert!(f3.with_extension("json.processed").exists());
    }
}
