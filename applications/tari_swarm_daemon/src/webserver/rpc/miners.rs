//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::time::{Duration, Instant};

use log::warn;
use serde::{Deserialize, Serialize};
use tari_shutdown::Shutdown;
use tokio::{select, time::MissedTickBehavior};

use crate::{process_manager::ProcessManagerHandle, webserver::context::HandlerContext};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MineRequest {
    num_blocks: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MineResponse {}

pub async fn mine(context: &HandlerContext, req: MineRequest) -> Result<MineResponse, anyhow::Error> {
    context.process_manager().mine_blocks(req.num_blocks).await?;
    Ok(MineResponse {})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartMiningRequest {
    interval_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartMiningResponse {}

pub async fn start_mining(
    context: &HandlerContext,
    req: StartMiningRequest,
) -> Result<StartMiningResponse, anyhow::Error> {
    let interval_duration = validate_mining_interval(req.interval_seconds)?;
    let shutdown = Shutdown::new();
    context.start_mining(shutdown.clone()).await?;

    let process_manager = context.process_manager().clone();
    tokio::spawn(run_mining_loop(shutdown, interval_duration, process_manager));
    Ok(StartMiningResponse {})
}

async fn run_mining_loop(shutdown: Shutdown, interval_duration: Duration, process_manager: ProcessManagerHandle) {
    let shutdown_signal = shutdown.to_signal();
    let mut interval = tokio::time::interval(interval_duration);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tokio::pin!(shutdown_signal);
    tokio::pin!(interval);
    loop {
        select! {
            biased;
            _ = &mut shutdown_signal => {
                break;
            }
            _ = interval.tick() => {
                if let Err(error) = process_manager.mine_blocks(1).await {
                    warn!("Failed to mine a block: {error:?}");
                }
            }
        }
    }
}

/// Validates that the auto-mining period is non-zero before calling `tokio::time::interval`,
/// which panics on `Duration::ZERO`, and small enough not to overflow `Instant` when
/// `tokio::time::Interval` advances its deadline (`timeout + period`).
fn validate_mining_interval(interval_seconds: u64) -> Result<Duration, anyhow::Error> {
    if interval_seconds == 0 {
        anyhow::bail!("interval_seconds must be greater than 0");
    }
    let period = Duration::from_secs(interval_seconds);
    if period
        .checked_mul(2)
        .and_then(|d| Instant::now().checked_add(d))
        .is_none()
    {
        anyhow::bail!("interval_seconds is too large");
    }
    Ok(period)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsMiningRequest {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsMiningResponse {
    result: bool,
}

pub async fn is_mining(context: &HandlerContext, _req: IsMiningRequest) -> Result<IsMiningResponse, anyhow::Error> {
    Ok(IsMiningResponse {
        result: context.is_mining().await,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopMiningRequest {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopMiningResponse {
    result: bool,
}

pub async fn stop_mining(
    context: &HandlerContext,
    _req: StopMiningRequest,
) -> Result<StopMiningResponse, anyhow::Error> {
    context.stop_mining().await;
    Ok(StopMiningResponse { result: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_mining_interval_rejects_zero() {
        assert!(validate_mining_interval(0).is_err());
    }

    #[test]
    fn validate_mining_interval_rejects_overflow() {
        assert!(validate_mining_interval(u64::MAX).is_err());
    }

    #[test]
    fn validate_mining_interval_accepts_nonzero() {
        assert_eq!(validate_mining_interval(5).unwrap(), Duration::from_secs(5));
    }

    fn test_config() -> crate::config::Config {
        crate::config::Config {
            base_dir: std::path::PathBuf::from("data/swarm"),
            start_port: 12000,
            network: tari_ootle_common_types::Network::LocalNet,
            settings: std::collections::HashMap::new(),
            webserver: crate::config::WebserverConfig::default(),
            processes: crate::config::ProcessesConfig {
                force_compile: false,
                instances: vec![],
                executables: vec![],
            },
            skip_registration: false,
            enable_manual_validator_connect: false,
            public_ip: None,
            log_to_file: false,
        }
    }

    #[tokio::test]
    async fn stop_mining_before_first_poll_never_mines() {
        use tokio::sync::mpsc;

        let (tx, mut rx) = mpsc::channel(8);
        let context = HandlerContext::new(test_config(), ProcessManagerHandle::new(tx));

        for _ in 0..64 {
            start_mining(&context, StartMiningRequest { interval_seconds: 1 })
                .await
                .unwrap();
            stop_mining(&context, StopMiningRequest {}).await.unwrap();
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            assert!(
                matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
                "auto-mining task must not mine after stop_mining has triggered shutdown"
            );
        }
    }

    #[tokio::test]
    async fn slow_mining_waits_full_interval_instead_of_bursting() {
        use tokio::sync::mpsc;

        use crate::process_manager::ProcessManagerRequest;

        let (tx, mut rx) = mpsc::channel(4);
        let shutdown = Shutdown::new();
        let handle = tokio::spawn(run_mining_loop(
            shutdown.clone(),
            Duration::from_millis(80),
            ProcessManagerHandle::new(tx),
        ));

        let reply1 = match tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            ProcessManagerRequest::MineBlocks { blocks, reply } => {
                assert_eq!(blocks, 1);
                reply
            },
            other => panic!("unexpected request: {other:?}"),
        };

        tokio::time::sleep(Duration::from_millis(200)).await;
        let finished_first = Instant::now();
        reply1.send(Ok(())).unwrap();

        let reply2 = match tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            ProcessManagerRequest::MineBlocks { blocks, reply } => {
                assert_eq!(blocks, 1);
                reply
            },
            other => panic!("unexpected request: {other:?}"),
        };
        let elapsed = finished_first.elapsed();
        assert!(
            elapsed >= Duration::from_millis(50),
            "expected delay between ticks after slow mine, got {elapsed:?}"
        );

        shutdown.trigger();
        reply2.send(Ok(())).unwrap();
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .unwrap()
            .unwrap();
    }
}
