//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{collections::HashMap, path::PathBuf, process::ExitStatus};

use tokio::process::Child;

use crate::{config::InstanceType, process_manager::AllocatedPorts};

pub type InstanceId = u32;

#[cfg(target_family = "unix")]
const TERMINATE_GRACE_PERIOD: std::time::Duration = std::time::Duration::from_secs(10);

pub struct Instance {
    id: InstanceId,
    name: String,
    instance_type: InstanceType,
    child: Child,
    allocated_ports: AllocatedPorts,
    /// Caller-supplied base path (relative to `processes/` or absolute) passed back to `fork` on restart.
    base_path_override: Option<PathBuf>,
    base_path: PathBuf,
    /// Directory holding the forwarded stdout/stderr of this process. The parent of `base_path`, which points at the
    /// network subdirectory the process itself writes to.
    process_dir: PathBuf,
    settings: HashMap<String, String>,
    envs: Vec<(String, String)>,
    exit_status: Option<ExitStatus>,
    is_config_dirty: bool,
}

impl Instance {
    pub(super) fn new_started(
        id: InstanceId,
        name: String,
        instance_type: InstanceType,
        child: Child,
        allocated_ports: AllocatedPorts,
        base_path_override: Option<PathBuf>,
        base_path: PathBuf,
        process_dir: PathBuf,
        envs: Vec<(String, String)>,
        settings: HashMap<String, String>,
    ) -> Self {
        Self {
            id,
            name,
            instance_type,
            child,
            allocated_ports,
            base_path_override,
            base_path,
            process_dir,
            envs,
            settings,
            exit_status: None,
            is_config_dirty: false,
        }
    }

    pub fn id(&self) -> InstanceId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn instance_type(&self) -> InstanceType {
        self.instance_type
    }

    pub fn child(&self) -> &Child {
        &self.child
    }

    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    pub fn allocated_ports(&self) -> &AllocatedPorts {
        &self.allocated_ports
    }

    pub fn base_path_override(&self) -> Option<&PathBuf> {
        self.base_path_override.as_ref()
    }

    pub fn base_path(&self) -> &PathBuf {
        &self.base_path
    }

    #[cfg(test)]
    pub fn process_dir(&self) -> &PathBuf {
        &self.process_dir
    }

    pub fn stdout_log_path(&self) -> PathBuf {
        self.process_dir.join("stdout.log")
    }

    pub fn stderr_log_path(&self) -> PathBuf {
        self.process_dir.join("stderr.log")
    }

    pub fn envs(&self) -> &[(String, String)] {
        &self.envs
    }

    pub fn settings(&self) -> &HashMap<String, String> {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: HashMap<String, String>) {
        self.settings = settings;
    }

    pub fn set_envs(&mut self, envs: Vec<(String, String)>) {
        self.envs = envs;
    }

    pub fn is_config_dirty(&self) -> bool {
        self.is_config_dirty
    }

    pub fn set_config_dirty(&mut self, dirty: bool) {
        self.is_config_dirty = dirty;
    }

    pub fn is_running(&self) -> bool {
        self.exit_status.is_none()
    }

    pub fn check_running(&mut self) -> anyhow::Result<Option<ExitStatus>> {
        if let Some(status) = self.exit_status {
            return Ok(Some(status));
        }

        // try_wait returns none if not exited
        let status = self.child_mut().try_wait()?;
        self.exit_status = status;
        Ok(status)
    }

    pub async fn wait(&mut self) -> anyhow::Result<ExitStatus> {
        if let Some(status) = self.exit_status {
            return Ok(status);
        }

        let status = self.child_mut().wait().await?;
        self.exit_status = Some(status);
        Ok(status)
    }

    pub async fn terminate(&mut self) -> anyhow::Result<()> {
        if self.check_running()?.is_some() {
            return Ok(());
        }

        // Base layer node does not support clean shutdown, so we use SIGTERM
        #[cfg(target_family = "unix")]
        self.terminate_nix(self.instance_type.is_tari_node(), TERMINATE_GRACE_PERIOD)
            .await?;
        #[cfg(target_family = "windows")]
        self.terminate_win().await?;

        Ok(())
    }

    #[cfg(target_family = "unix")]
    async fn terminate_nix(&mut self, use_sig_int: bool, grace_period: std::time::Duration) -> anyhow::Result<()> {
        use nix::{
            errno::Errno,
            sys::signal::{Signal, kill},
            unistd::Pid,
        };
        let Some(pid) = self.child().id() else {
            return Ok(());
        };

        let pid = Pid::from_raw(pid as i32);
        let sig = if use_sig_int { Signal::SIGINT } else { Signal::SIGTERM };
        match kill(pid, sig) {
            Ok(()) | Err(Errno::ESRCH) => {},
            Err(err) => return Err(err.into()),
        }
        let status = match tokio::time::timeout(grace_period, self.child_mut().wait()).await {
            Ok(result) => result?,
            Err(_) => {
                log::warn!(
                    "Instance {} (id: {}, pid: {}) did not exit within {:?} after {sig}; sending SIGKILL",
                    self.name,
                    self.id,
                    pid,
                    grace_period
                );
                if let Some(status) = self.child_mut().try_wait()? {
                    status
                } else {
                    self.child_mut().start_kill()?;
                    self.child_mut().wait().await?
                }
            },
        };
        self.exit_status = Some(status);
        Ok(())
    }

    #[cfg(target_family = "windows")]
    async fn terminate_win(&mut self) -> anyhow::Result<()> {
        // Should probably also implement a clean exit
        if let Some(status) = self.child_mut().try_wait()? {
            self.exit_status = Some(status);
            return Ok(());
        }
        self.child_mut().start_kill()?;
        let status = self.child_mut().wait().await?;
        self.exit_status = Some(status);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tokio::process::Command;

    use super::*;
    use crate::process_manager::PortAllocator;

    #[cfg(target_family = "unix")]
    #[tokio::test]
    async fn terminate_nix_escalates_to_sigkill_when_child_ignores_sigint() {
        use std::{os::unix::process::ExitStatusExt, time::Duration};

        let child = Command::new("sh")
            .args(["-c", "trap '' INT TERM; exec sleep 60"])
            .spawn()
            .unwrap();
        let mut ports = PortAllocator::new(0, &[]);
        let mut instance = Instance::new_started(
            1,
            "stuck".to_string(),
            InstanceType::TariValidatorNode,
            child,
            ports.create(InstanceType::TariValidatorNode),
            None,
            PathBuf::new(),
            PathBuf::new(),
            vec![],
            HashMap::new(),
        );

        tokio::time::timeout(
            Duration::from_secs(5),
            instance.terminate_nix(true, Duration::from_millis(100)),
        )
        .await
        .expect("terminate_nix must not hang when child ignores SIGINT")
        .unwrap();

        assert!(!instance.is_running());
        let status = instance.check_running().unwrap().expect("exit status recorded");
        assert_eq!(status.signal(), Some(9));
    }

    #[cfg(target_family = "windows")]
    #[tokio::test]
    async fn terminate_win_records_non_success_exit_status() {
        let child = Command::new("cmd")
            .args(["/C", "ping -n 60 127.0.0.1 >NUL"])
            .spawn()
            .unwrap();
        let mut ports = PortAllocator::new(0, &[]);
        let mut instance = Instance::new_started(
            1,
            "stuck".to_string(),
            InstanceType::TariValidatorNode,
            child,
            ports.create(InstanceType::TariValidatorNode),
            None,
            PathBuf::new(),
            PathBuf::new(),
            vec![],
            HashMap::new(),
        );

        instance.terminate().await.unwrap();
        assert!(!instance.is_running());
        let status = instance.check_running().unwrap().expect("exit status recorded");
        assert!(!status.success());
    }
}
