// Copyright 2024 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

use std::{
    future::Future,
    path::{Path, PathBuf},
};

use anyhow::bail;
use log::*;
use tari_ootle_common_types::layer_one_transaction::{
    LayerOnePayloadType,
    LayerOneTransactionDef,
    ValidatorExitParams,
    ValidatorRegistrationParams,
};
use tokio::{
    fs,
    time::{self, Duration},
};

use crate::{
    config::Config,
    helpers::{read_registration_file, to_vn_public_keys},
    manager::ManagerHandle,
};

// TODO: make configurable
// Amount of time to wait before the watcher runs a check again
const REGISTRATION_LOOP_INTERVAL: Duration = Duration::from_secs(30);

// Periodically checks that the local node is still registered on the network.
// If it is no longer registered or close to expiry (1 epoch of blocks or less), it will attempt to re-register.
// It will do nothing if it is registered already and not close to expiry.
pub async fn worker_loop(config: Config, handle: ManagerHandle) -> anyhow::Result<ManagerHandle> {
    let mut is_registered = false;
    let vn_registration_file = config.get_registration_file();
    let mut watch_dirs = vec![config.get_layer_one_transaction_path()];
    for dir in &config.watch_dirs {
        if !watch_dirs.contains(dir) {
            watch_dirs.push(dir.clone());
        }
    }

    loop {
        time::sleep(REGISTRATION_LOOP_INTERVAL).await;

        if !is_registered {
            if config.auto_register {
                match ensure_registered(&handle, &vn_registration_file).await {
                    Ok(registered) => {
                        is_registered = registered;
                    },
                    Err(e) => {
                        error!("Unable to ensure validator registration: {}", e);
                    },
                }
            } else {
                debug!("Auto registration is disabled, skipping registration check");
            }
        }

        for dir in &watch_dirs {
            if let Err(e) = check_and_submit_layer_one_transactions(&handle, dir).await {
                warn!("Error checking layer one transactions in {}: {}", dir.display(), e);
            }
        }
    }
}

async fn ensure_registered(handle: &ManagerHandle, vn_registration_file: &PathBuf) -> anyhow::Result<bool> {
    let Some(vn_reg_data) = read_registration_file(&vn_registration_file).await? else {
        info!("No registration data found, will try again in 30s");
        return Ok(false);
    };
    let public_key = vn_reg_data.public_key;
    debug!("Local public key: {}", public_key.clone());

    let tip_info = handle.get_tip_info().await?;

    let current_height = tip_info.height();

    let vn_status = handle.get_active_validator_nodes().await?;
    let active_keys = to_vn_public_keys(vn_status);
    info!("Amount of active validator node keys: {}", active_keys.len());
    for key in &active_keys {
        info!("{key}");
    }

    // if the node is already registered
    if active_keys.contains(&public_key) {
        info!("VN has an active registration");
        return Ok(true);
    }

    info!("VN not active, attempting to register..");
    let tx = handle.register_validator_node(current_height).await?;
    if !tx.is_success {
        bail!("Failed to register VN: {}", tx.failure_message);
    }
    info!(
        "Registered VN at block {} with transaction id: {}",
        current_height, tx.transaction_id
    );

    Ok(true)
}

fn validate_layer_one_payload(
    transaction_def: &LayerOneTransactionDef<serde_json::Value>,
) -> Result<(), serde_json::Error> {
    match transaction_def.payload_type {
        LayerOnePayloadType::ValidatorRegistration => {
            serde_json::from_value::<ValidatorRegistrationParams>(transaction_def.payload.clone())?;
        },
        LayerOnePayloadType::ValidatorExit => {
            serde_json::from_value::<ValidatorExitParams>(transaction_def.payload.clone())?;
        },
    }
    Ok(())
}

async fn check_and_submit_layer_one_transactions(
    handle: &ManagerHandle,
    vn_layer_one_transactions: &Path,
) -> anyhow::Result<()> {
    check_and_submit_layer_one_transactions_with(vn_layer_one_transactions, |transaction_def| {
        handle.submit_transaction(transaction_def)
    })
    .await
}

async fn check_and_submit_layer_one_transactions_with<F, Fut>(
    vn_layer_one_transactions: &Path,
    mut submit: F,
) -> anyhow::Result<()>
where
    F: FnMut(LayerOneTransactionDef<serde_json::Value>) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
{
    let complete_dir = vn_layer_one_transactions.join("complete");
    fs::create_dir_all(&complete_dir).await?;
    let failed_dir = vn_layer_one_transactions.join("failed");
    fs::create_dir_all(&failed_dir).await?;

    info!("Checking for layer one transactions to submit..");
    let mut files = fs::read_dir(vn_layer_one_transactions).await?;
    while let Some(file) = files.next_entry().await.transpose() {
        let file = file?;
        if file.path() == complete_dir || file.path() == failed_dir {
            continue;
        }
        if !file.file_type().await?.is_file() {
            trace!("Skipping non-file: {}", file.path().display());
            continue;
        }
        if file.path().extension().is_none_or(|s| s != "json") {
            debug!("Skipping non-JSON file: {}", file.path().display());
            continue;
        }

        let f = match fs::File::open(file.path()).await {
            Ok(f) => f.into_std().await,
            Err(e) => {
                warn!("Failed to open file: {e}");
                continue;
            },
        };
        match serde_json::from_reader::<_, LayerOneTransactionDef<serde_json::Value>>(f) {
            Ok(transaction_def) => {
                if let Err(err) = validate_layer_one_payload(&transaction_def) {
                    warn!(
                        "Invalid {} payload in {}: {}. Moving to {}",
                        transaction_def.payload_type,
                        file.path().display(),
                        err,
                        failed_dir.display()
                    );
                    fs::rename(file.path(), failed_dir.join(file.file_name())).await?;
                    continue;
                }
                info!("Submitting {} transaction", transaction_def.payload_type);
                if let Err(err) = submit(transaction_def).await {
                    warn!(
                        "Failed to submit transaction {}: {}. Will retry on next poll",
                        file.path().display(),
                        err
                    );
                    continue;
                }
                info!(
                    "Transaction submitted successfully! Moving to complete: {}",
                    complete_dir.display()
                );
                fs::rename(file.path(), complete_dir.join(file.file_name())).await?;
            },
            Err(e) => {
                warn!("Failed to parse JSON file {}: {}", file.path().display(), e);
                fs::rename(file.path(), failed_dir.join(file.file_name())).await?;
                continue;
            },
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use anyhow::anyhow;
    use tari_ootle_common_types::Epoch;
    use tari_template_lib_types::crypto::{RistrettoPublicKeyBytes, SchnorrSignatureBytes};

    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "tari_watcher_tx_worker_{label}_{}_{id}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    fn valid_exit_tx_json() -> String {
        let tx = LayerOneTransactionDef {
            payload_type: LayerOnePayloadType::ValidatorExit,
            payload: ValidatorExitParams {
                sidechain_public_key: None,
                public_key: RistrettoPublicKeyBytes::zero(),
                signature: SchnorrSignatureBytes::zero(),
                activation_epoch: Epoch(1),
                max_epoch: Epoch(5),
            },
        };
        serde_json::to_string(&tx).unwrap()
    }

    #[tokio::test]
    async fn transient_submission_error_keeps_file_for_retry_and_moves_to_complete_on_recovery() {
        let tmp = TempDirGuard::new("retry");
        let tx_file = tmp.0.join("exit.json");
        fs::write(&tx_file, valid_exit_tx_json()).await.unwrap();

        check_and_submit_layer_one_transactions_with(&tmp.0, |_| async { Err(anyhow!("connection refused")) })
            .await
            .unwrap();

        assert!(tx_file.exists(), "valid tx file must stay in watch dir for retry");
        assert!(!tmp.0.join("failed").join("exit.json").exists());
        assert!(!tmp.0.join("complete").join("exit.json").exists());

        check_and_submit_layer_one_transactions_with(&tmp.0, |_| async { Ok(()) })
            .await
            .unwrap();

        assert!(!tx_file.exists());
        assert!(tmp.0.join("complete").join("exit.json").exists());
        assert!(!tmp.0.join("failed").join("exit.json").exists());
    }

    #[tokio::test]
    async fn malformed_payload_is_moved_to_failed_without_submitting() {
        let tmp = TempDirGuard::new("bad_payload");
        let bad_file = tmp.0.join("bad_payload.json");
        let bad_tx = LayerOneTransactionDef {
            payload_type: LayerOnePayloadType::ValidatorRegistration,
            payload: serde_json::json!({ "unexpected": true }),
        };
        fs::write(&bad_file, serde_json::to_string(&bad_tx).unwrap())
            .await
            .unwrap();

        check_and_submit_layer_one_transactions_with(&tmp.0, |_| async {
            panic!("submitter must not be called for malformed payloads")
        })
        .await
        .unwrap();

        assert!(!bad_file.exists());
        assert!(tmp.0.join("failed").join("bad_payload.json").exists());
        assert!(!tmp.0.join("complete").join("bad_payload.json").exists());
    }

    #[tokio::test]
    async fn invalid_json_file_is_moved_to_failed_without_submitting() {
        let tmp = TempDirGuard::new("bad_json");
        let bad_file = tmp.0.join("corrupt.json");
        fs::write(&bad_file, "{not valid json").await.unwrap();

        check_and_submit_layer_one_transactions_with(&tmp.0, |_| async {
            panic!("submitter must not be called for invalid JSON")
        })
        .await
        .unwrap();

        assert!(!bad_file.exists());
        assert!(tmp.0.join("failed").join("corrupt.json").exists());
    }
}
