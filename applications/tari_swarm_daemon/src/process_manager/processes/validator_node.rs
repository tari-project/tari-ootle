//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    fmt::Display,
    ops::ControlFlow,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail};
use log::info;
use tari_validator_node_client::{
    ValidatorNodeClient,
    types::{LayerOneTransactionParams, PrepareLayerOneTransactionRequest},
};
use tokio::time::{self, sleep};
use url::Url;

use crate::process_manager::Instance;

pub struct ValidatorNodeProcess {
    instance: Instance,
}

impl ValidatorNodeProcess {
    pub fn new(instance: Instance) -> Self {
        Self { instance }
    }

    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    pub fn instance_mut(&mut self) -> &mut Instance {
        &mut self.instance
    }

    pub fn connect_client(&self) -> anyhow::Result<ValidatorNodeClient> {
        let client = ValidatorNodeClient::connect(self.json_rpc_address())?;
        Ok(client)
    }

    pub async fn wait_for_startup(&self, timeout: Duration) -> anyhow::Result<()> {
        let client = self.connect_client()?;

        attempt(timeout, || {
            let mut client = client.clone();
            async move {
                match client.get_identity().await {
                    Ok(_) => Ok(ControlFlow::Break(())),
                    Err(err) => {
                        log::error!("Failed to connect to validator node: {}", err);
                        log::info!(
                            "Waiting for validator node {} ({}) to start up...",
                            self.instance().id(),
                            self.instance().name()
                        );
                        Ok(ControlFlow::Continue(()))
                    },
                }
            }
        })
        .await
    }

    pub async fn wait_for_initial_scanning_to_complete(&self, timeout: Duration) -> anyhow::Result<()> {
        let client = self.connect_client()?;

        attempt(timeout, || {
            let mut client = client.clone();
            async move {
                let stats = client.get_epoch_manager_stats().await?;
                if stats.is_initial_scanning_complete {
                    return Ok(ControlFlow::Break(()));
                }
                log::info!(
                    "Waiting for validator node {} ({}) to complete initial scanning...",
                    self.instance().id(),
                    self.instance().name()
                );
                Ok(ControlFlow::Continue(()))
            }
        })
        .await
    }

    /// Whether the epoch manager lists this node in the current epoch's validator set.
    pub async fn is_registered(&self) -> anyhow::Result<bool> {
        let stats = self.connect_client()?.get_epoch_manager_stats().await?;
        Ok(stats.is_valid)
    }

    pub async fn prepare_registration_transaction(&self) -> anyhow::Result<PathBuf> {
        let mut client = self.connect_client()?;
        let resp = client
            .prepare_layer_one_transaction(PrepareLayerOneTransactionRequest {
                params: LayerOneTransactionParams::Registration,
            })
            .await?;
        info!(
            "🟢 Submitted validator node registration prepare request to {self}: path: {}",
            resp.path.display()
        );
        Ok(resp.path)
    }

    pub async fn prepare_exit_transaction(&self) -> anyhow::Result<()> {
        let mut client = self.connect_client()?;
        client
            .prepare_layer_one_transaction(PrepareLayerOneTransactionRequest {
                params: LayerOneTransactionParams::Exit,
            })
            .await?;
        info!("🟢 Submitted validator node exit prepare request to {self}");
        Ok(())
    }

    pub fn json_rpc_address(&self) -> Url {
        let jrpc_port = self.instance().allocated_ports().get("jrpc").unwrap();
        Url::parse(&format!("http://localhost:{jrpc_port}/json_rpc")).unwrap()
    }

    pub fn layer_one_transaction_path(&self) -> PathBuf {
        self.instance.base_path().join("data/layer_one_transactions")
    }
}

impl Display for ValidatorNodeProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.instance().name(), self.instance().id())
    }
}

pub async fn attempt<F, Fut, T>(timeout: Duration, mut f: F) -> anyhow::Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<ControlFlow<T>>>,
{
    let start = Instant::now();
    loop {
        let Some(remaining) = timeout.checked_sub(start.elapsed()).filter(|d| !d.is_zero()) else {
            bail!("Operation timed out");
        };

        let outcome = time::timeout(remaining, f())
            .await
            .map_err(|_| anyhow!("Operation timed out"))??;

        match outcome {
            ControlFlow::Break(result) => return Ok(result),
            ControlFlow::Continue(_) => {
                let Some(remaining) = timeout.checked_sub(start.elapsed()).filter(|d| !d.is_zero()) else {
                    bail!("Operation timed out");
                };
                sleep(Duration::from_secs(1).min(remaining)).await;
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future;

    use super::*;

    #[tokio::test]
    async fn attempt_times_out_when_inner_future_hangs() {
        let result = time::timeout(
            Duration::from_secs(1),
            attempt(Duration::from_millis(50), || {
                future::pending::<anyhow::Result<ControlFlow<()>>>()
            }),
        )
        .await
        .expect("attempt must enforce its own deadline");
        let err = result.unwrap_err();
        assert!(err.to_string().contains("Operation timed out"), "{err}");
    }

    #[tokio::test]
    async fn attempt_caps_retry_sleep_to_remaining_timeout() {
        let start = Instant::now();
        let err = attempt(Duration::from_millis(50), || async {
            Ok(ControlFlow::<()>::Continue(()))
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Operation timed out"), "{err}");
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "attempt overslept past timeout: {:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn attempt_rejects_zero_timeout_without_invoking_closure() {
        let err = attempt(Duration::ZERO, || async {
            panic!("closure should not be called when timeout is zero");
            #[allow(unreachable_code)]
            Ok(ControlFlow::<()>::Break(()))
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Operation timed out"), "{err}");
    }

    #[tokio::test]
    async fn attempt_returns_break_value_and_propagates_inner_error() {
        let value = attempt(Duration::from_secs(1), || async { Ok(ControlFlow::Break(42)) })
            .await
            .unwrap();
        assert_eq!(value, 42);

        let err = attempt(Duration::from_secs(1), || async {
            Err::<ControlFlow<u32>, _>(anyhow!("boom"))
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("boom"), "{err}");
    }
}
