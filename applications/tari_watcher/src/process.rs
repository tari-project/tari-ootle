// Copyright 2024 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::bail;
use log::*;
use ootle_network::Network;
use tari_shutdown::ShutdownSignal;
use tokio::{
    fs::{self, OpenOptions},
    io::AsyncWriteExt,
    process::{Child, Command as TokioCommand},
    sync::mpsc::{self},
    time::sleep,
};
use url::Url;

use crate::{
    constants::DEFAULT_VALIDATOR_PID_PATH,
    monitoring::{ProcessStatus, monitor_child},
};

#[allow(unused)]
pub async fn clean_stale_pid_file(pid_file_path: PathBuf) -> anyhow::Result<()> {
    log::info!("Checking for stale PID file at {}", pid_file_path.display());
    if !pid_file_path.exists() {
        info!("PID file for VN does not exist, create new one");
        return Ok(());
    }

    if let Ok(pid_str) = fs::read_to_string(&pid_file_path).await &&
        let Ok(pid) = pid_str.trim().parse::<u32>()
    {
        // check if still running
        let status = TokioCommand::new("kill").arg("-0").arg(pid.to_string()).status().await;
        if status.map(|s| !s.success()).unwrap_or(true) {
            log::info!("Removing stale PID file");
            fs::remove_file(&pid_file_path).await?;
            return Ok(());
        }

        log::info!("Process with PID {} is still running", pid);
        bail!("PID file is locked by an active process");
    }

    Ok(())
}

async fn spawn_validator_node(
    binary_path: PathBuf,
    base_dir: PathBuf,
    minotari_node_grpc_url: &Url,
    network: Network,
) -> anyhow::Result<Child> {
    debug!("Using VN binary at: {}", binary_path.display());
    debug!("Using VN base dir in directory: {}", base_dir.display());
    // Needed to ensure the base dir exists before we create the pid file
    fs::create_dir_all(&base_dir).await?;

    let child = TokioCommand::new(binary_path)
        .arg(format!("--network={}", network.as_key_str()))
        .arg(format!("-b{}", base_dir.display()))
        .arg(format!("--node-grpc={minotari_node_grpc_url}"))
        .stdin(Stdio::null())
        // TODO: redirect these to a file and optionally stdout
        // .stdout(Stdio::null())
        // .stderr(Stdio::null())
        .kill_on_drop(false)
        .spawn()?;

    Ok(child)
}

const EXISTING_PID_POLL_INTERVAL: Duration = Duration::from_secs(2);

pub fn spawn_validator_node_os(
    binary_path: PathBuf,
    vn_base_dir: PathBuf,
    auto_restart: bool,
    minotari_node_grpc_url: Url,
    network: Network,
    tx_log: mpsc::Sender<ProcessStatus>,
    tx_alert: mpsc::Sender<ProcessStatus>,
    shutdown_signal: ShutdownSignal,
) {
    supervise_validator_node_os(
        binary_path,
        vn_base_dir,
        auto_restart,
        minotari_node_grpc_url,
        network,
        tx_log,
        tx_alert,
        shutdown_signal,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn supervise_validator_node_os(
    binary_path: PathBuf,
    vn_base_dir: PathBuf,
    auto_restart: bool,
    minotari_node_grpc_url: Url,
    network: Network,
    tx_log: mpsc::Sender<ProcessStatus>,
    tx_alert: mpsc::Sender<ProcessStatus>,
    mut shutdown_signal: ShutdownSignal,
    mut existing_pid: Option<u32>,
) {
    let (tx_restart, mut rx_restart) = mpsc::channel(1);
    let pid_path = vn_base_dir.join(DEFAULT_VALIDATOR_PID_PATH);

    tokio::spawn(async move {
        loop {
            if let Some(pid) = existing_pid.take() {
                info!("Picking up existing VN process with id: {}", pid);
                tokio::spawn(monitor_existing_pid(
                    pid,
                    binary_path.clone(),
                    pid_path.clone(),
                    tx_log.clone(),
                    tx_alert.clone(),
                    tx_restart.clone(),
                    shutdown_signal.clone(),
                    EXISTING_PID_POLL_INTERVAL,
                ));
            } else {
                let child_res = spawn_validator_node(
                    binary_path.clone(),
                    vn_base_dir.clone(),
                    &minotari_node_grpc_url,
                    network,
                )
                .await;

                match child_res {
                    Ok(child) => {
                        let pid = child.id().unwrap_or(0);
                        info!("Spawned validator child process with id {}", pid);

                        // TODO: the VN should create a PID file in its base dir
                        if let Err(err) = create_pid_file(&pid_path, pid).await {
                            error!("Failed to create VN PID file: {}", err);
                        }

                        let tx_log_monitor = tx_log.clone();
                        let tx_alert_monitor = tx_alert.clone();
                        let tx_restart_monitor = tx_restart.clone();
                        let pid_path_monitor = pid_path.clone();
                        // spawn monitoring and handle logs and alerts
                        tokio::spawn(async move {
                            monitor_child(child, tx_log_monitor, tx_alert_monitor, tx_restart_monitor).await;
                            remove_pid_file_if_matches(&pid_path_monitor, pid).await;
                        });
                    },
                    Err(e) => {
                        error!("Failed to spawn child process: {}. Retrying in 5s", e);
                        tokio::select! {
                            _ = shutdown_signal.wait() => break,
                            _ = sleep(Duration::from_secs(5)) => continue,
                        }
                    },
                }
            }

            // block channel until we receive a restart signal or shutdown
            tokio::select! {
                _ = shutdown_signal.wait() => {
                    info!("Shutdown signal received, stopping validator node supervisor");
                    break;
                },
                restart = rx_restart.recv() => match restart {
                    Some(_) => {
                        if !auto_restart {
                            info!("Received restart signal, but auto restart is disabled, exiting");
                            break;
                        }

                        info!("Received signal, preparing to restart VN process in 5s");
                        tokio::select! {
                            _ = shutdown_signal.wait() => break,
                            _ = sleep(Duration::from_secs(5)) => {},
                        }
                    },
                    None => {
                        error!("Failed to receive restart signal, exiting");
                        break;
                    },
                },
            }
        }
    });
}

pub async fn create_pid_file<P: AsRef<Path>>(path: P, pid: u32) -> anyhow::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .await?;

    file.write_all(pid.to_string().as_bytes()).await?;

    Ok(())
}

async fn remove_pid_file_if_matches(pid_path: &Path, expected_pid: u32) {
    if let Ok(pid_str) = fs::read_to_string(pid_path).await &&
        pid_str.trim().parse::<u32>().ok() == Some(expected_pid)
    {
        let _ = fs::remove_file(pid_path).await;
    }
}

async fn is_validator_process(pid: u32, validator_path: &Path) -> bool {
    let Some(expected_name) = validator_path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let expected_canon = fs::canonicalize(validator_path).await.ok();

    #[cfg(target_os = "linux")]
    {
        let Ok(exe) = fs::read_link(format!("/proc/{pid}/exe")).await else {
            return false;
        };
        if expected_canon.as_ref().is_some_and(|canon| exe == *canon) {
            return true;
        }
        exe.file_name().and_then(|n| n.to_str()).is_some_and(|actual| {
            let actual = actual.strip_suffix(" (deleted)").unwrap_or(actual);
            actual == expected_name
        })
    }

    #[cfg(not(target_os = "linux"))]
    {
        let output = match TokioCommand::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
            .await
        {
            Ok(output) if output.status.success() => output,
            _ => return false,
        };
        let comm = String::from_utf8_lossy(&output.stdout);
        let comm = comm.trim();
        if comm.is_empty() {
            return false;
        }
        let comm_name = Path::new(comm).file_name().and_then(|n| n.to_str()).unwrap_or(comm);
        comm_name == expected_name ||
            expected_canon
                .as_deref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .is_some_and(|canon_name| comm_name == canon_name)
    }
}

#[allow(clippy::too_many_arguments)]
async fn monitor_existing_pid(
    pid: u32,
    validator_path: PathBuf,
    pid_path: PathBuf,
    tx_logging: mpsc::Sender<ProcessStatus>,
    tx_alerting: mpsc::Sender<ProcessStatus>,
    tx_restart: mpsc::Sender<()>,
    mut shutdown_signal: ShutdownSignal,
    poll_interval: Duration,
) {
    if let Err(e) = tx_logging.send(ProcessStatus::Running).await {
        warn!("Failed to send process running status to logging: {}", e);
    }
    if let Err(e) = tx_alerting.send(ProcessStatus::Running).await {
        warn!("Failed to send process running status to alerting: {}", e);
    }

    loop {
        tokio::select! {
            _ = shutdown_signal.wait() => return,
            _ = sleep(poll_interval) => {
                if !is_validator_process(pid, &validator_path).await {
                    break;
                }
            },
        }
    }

    remove_pid_file_if_matches(&pid_path, pid).await;
    warn!("Adopted validator process with PID {} is no longer running", pid);
    if let Err(e) = tx_logging.send(ProcessStatus::Crashed).await {
        warn!("Failed to send status to logging: {}", e);
    }
    if let Err(e) = tx_alerting.send(ProcessStatus::Crashed).await {
        warn!("Failed to send status to alerting: {}", e);
    }
    if let Err(e) = tx_restart.send(()).await {
        warn!("Failed to send restart node signal: {}", e);
    }
}

async fn check_existing_node_os(base_dir: &Path, validator_path: &Path) -> Option<u32> {
    if let Ok(pid_str) = fs::read_to_string(base_dir.join(DEFAULT_VALIDATOR_PID_PATH)).await {
        debug!("Found PID file: {}", pid_str);

        if let Ok(pid) = pid_str.trim().parse::<u32>() {
            if is_validator_process(pid, validator_path).await {
                info!("Found existing running validator process with PID: {}", pid);
                return Some(pid);
            }
            debug!(
                "PID {} from PID file is not a running validator process for {}",
                pid,
                validator_path.display()
            );
        } else {
            error!("Unable to parse PID file to number, this should not happen");
        }
    }

    None
}

pub async fn start_validator(
    validator_path: PathBuf,
    vn_base_dir: PathBuf,
    minotari_node_grpc_url: Url,
    auto_restart: bool,
    network: Network,
    tx_log: mpsc::Sender<ProcessStatus>,
    tx_alert: mpsc::Sender<ProcessStatus>,
    shutdown_signal: ShutdownSignal,
) {
    let existing_pid = check_existing_node_os(&vn_base_dir, &validator_path).await;
    if existing_pid.is_none() {
        debug!("No existing VN process found, spawn new one");
    }

    supervise_validator_node_os(
        validator_path,
        vn_base_dir,
        auto_restart,
        minotari_node_grpc_url,
        network,
        tx_log,
        tx_alert,
        shutdown_signal,
        existing_pid,
    );
}

#[cfg(all(test, unix))]
mod tests {
    use tari_shutdown::Shutdown;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tari_watcher_{label}_{}_{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn check_existing_node_os_verifies_executable_and_rejects_mismatched_or_dead_pids() {
        let dir = TempDir::new("pid_check");
        let pid_path = dir.0.join(DEFAULT_VALIDATOR_PID_PATH);
        let current_exe = std::env::current_exe().unwrap();
        let pid = std::process::id();

        create_pid_file(&pid_path, pid).await.unwrap();
        assert!(!dir.0.join("processes").exists());

        // Matching executable is recognized.
        assert_eq!(check_existing_node_os(&dir.0, &current_exe).await, Some(pid));

        // Live process belonging to a different executable is rejected.
        assert_eq!(
            check_existing_node_os(&dir.0, Path::new("/nonexistent/tari_validator_node")).await,
            None
        );

        // Dead PID is rejected.
        let mut child = TokioCommand::new("true").spawn().unwrap();
        let dead_pid = child.id().unwrap();
        let _ = child.wait().await;
        create_pid_file(&pid_path, dead_pid).await.unwrap();
        assert_eq!(check_existing_node_os(&dir.0, &current_exe).await, None);
    }

    #[tokio::test]
    async fn monitor_existing_pid_reports_exit_cleans_pid_file_and_signals_restart() {
        let dir = TempDir::new("monitor_existing");
        let pid_path = dir.0.join(DEFAULT_VALIDATOR_PID_PATH);
        let current_exe = std::env::current_exe().unwrap();

        let mut child = TokioCommand::new("true").spawn().unwrap();
        let dead_pid = child.id().unwrap();
        let _ = child.wait().await;
        create_pid_file(&pid_path, dead_pid).await.unwrap();

        let (tx_log, mut rx_log) = mpsc::channel(4);
        let (tx_alert, mut rx_alert) = mpsc::channel(4);
        let (tx_restart, mut rx_restart) = mpsc::channel(1);
        let shutdown = Shutdown::new();

        monitor_existing_pid(
            dead_pid,
            current_exe,
            pid_path.clone(),
            tx_log,
            tx_alert,
            tx_restart,
            shutdown.to_signal(),
            Duration::from_millis(10),
        )
        .await;

        assert!(matches!(rx_log.try_recv(), Ok(ProcessStatus::Running)));
        assert!(matches!(rx_log.try_recv(), Ok(ProcessStatus::Crashed)));
        assert!(matches!(rx_alert.try_recv(), Ok(ProcessStatus::Running)));
        assert!(matches!(rx_alert.try_recv(), Ok(ProcessStatus::Crashed)));
        assert_eq!(rx_restart.try_recv(), Ok(()));
        assert!(!pid_path.exists());
    }
}
