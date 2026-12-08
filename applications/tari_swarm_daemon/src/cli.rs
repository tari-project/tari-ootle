//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{fmt::Display, net::SocketAddr, path::PathBuf, str::FromStr};

use anyhow::{Context, anyhow};
use clap::{Parser, ValueEnum};
use tari_ootle_wallet_sdk::Network;

use crate::{
    config::{Config, InstanceType, add_ext},
    process_definitions::{WALLET_DAEMON_AUTH_SETTINGS_KEY, WALLET_DAEMON_SEED_WORDS_SETTINGS_KEY},
};

#[derive(Debug, Clone, Parser)]
pub struct Cli {
    #[clap(flatten)]
    pub common: CommonCli,
    #[clap(subcommand)]
    pub command: Commands,
}

impl Cli {
    pub fn init() -> Self {
        Self::parse()
    }

    pub fn get_config_path(&self) -> PathBuf {
        let Some(ref base_dir) = self.common.base_dir else {
            return self.common.config_path.clone();
        };
        if self.common.config_path.is_relative() {
            base_dir.join(&self.common.config_path)
        } else {
            self.common.config_path.clone()
        }
    }
}

#[derive(Debug, Clone, clap::Args)]
pub struct CommonCli {
    #[clap(short = 'b', long, parse(from_os_str))]
    pub base_dir: Option<PathBuf>,
    #[clap(short = 'c', long, parse(from_os_str), default_value = "./config.toml")]
    pub config_path: PathBuf,
    #[clap(short = 'n', long)]
    pub network: Option<Network>,
}

#[derive(Debug, Clone, clap::Subcommand)]
pub enum Commands {
    Init(InitArgs),
    Start(Overrides),
}

#[derive(Debug, Clone, clap::Args)]
pub struct InitArgs {
    /// Overwrite the config file even if it exists
    #[clap(long)]
    pub force: bool,
    #[clap(flatten)]
    pub overrides: Overrides,
}

#[derive(Debug, Clone, clap::Args)]
pub struct Overrides {
    #[clap(long, env = "TARI_SWARM_WEBUI_LISTEN_ADDRESS")]
    pub webui_listen_address: Option<SocketAddr>,
    #[clap(long)]
    pub no_compile: bool,
    #[clap(long)]
    pub binaries_root: Option<PathBuf>,
    #[clap(long)]
    pub start_port: Option<u16>,
    #[clap(short = 'k', long)]
    pub skip_registration: bool,
    #[clap(long, value_enum)]
    pub wallet_daemon_auth: Option<WalletDaemonAuth>,
    #[clap(long)]
    /// Seed words use to restore wallet
    pub wallet_seed_words: Option<String>,
}

impl Overrides {
    pub fn apply(&self, config: &mut Config) -> anyhow::Result<()> {
        let binaries_root = self
            .binaries_root
            .as_ref()
            .map(|root| root.canonicalize().context("Root override path does not exist"))
            .transpose()?;

        for exec_mut in &mut config.processes.executables {
            if let Some(ref root) = binaries_root {
                let package = exec_mut
                    .compile
                    .as_ref()
                    .map(|c| c.package_name.clone())
                    .unwrap_or_else(|| instance_type_to_package_name(exec_mut.instance_type));
                exec_mut.execuable_path = Some(add_ext(root.join(package)));
            }
            if self.no_compile {
                exec_mut.compile = None;
            }
        }

        if self.no_compile || binaries_root.is_some() {
            config.processes.force_compile = false;
        }

        if let Some(listen_addr) = self.webui_listen_address {
            config.webserver.bind_address = listen_addr;
        }

        if let Some(port) = self.start_port {
            config.start_port = port;
        }

        if self.skip_registration {
            config.skip_registration = true;
        }

        if let Some(auth) = self.wallet_daemon_auth {
            // set wallet daemon auth method for all instances using the override
            config.processes.instances.iter_mut().for_each(|instance| {
                if instance.instance_type.is_wallet_daemon() {
                    instance
                        .settings
                        .insert(WALLET_DAEMON_AUTH_SETTINGS_KEY.to_string(), auth.to_string());
                }
            });
        }

        if let Some(seed_words) = &self.wallet_seed_words {
            config.processes.instances.iter_mut().for_each(|instance| {
                if instance.instance_type.is_wallet_daemon() {
                    instance
                        .settings
                        .insert(WALLET_DAEMON_SEED_WORDS_SETTINGS_KEY.to_string(), seed_words.clone());
                }
            })
        }

        Ok(())
    }
}

fn instance_type_to_package_name(instance_type: InstanceType) -> String {
    match instance_type {
        InstanceType::MinoTariNode => "minotari_node".to_string(),
        InstanceType::MinoTariConsoleWallet => "minotari_console_wallet".to_string(),
        InstanceType::MinoTariMiner => "minotari_miner".to_string(),
        InstanceType::TariValidatorNode => "tari_validator_node".to_string(),
        InstanceType::TariIndexer => "tari_indexer".to_string(),
        InstanceType::TariWalletDaemon => "tari_ootle_walletd".to_string(),
        InstanceType::TariWalletDaemonCreateKey => "tari_wallet_daemon_create_key".to_string(),
    }
}

#[derive(Clone, Debug, ValueEnum, Default, Copy)]
pub enum WalletDaemonAuth {
    #[default]
    None,
    Webauthn,
}

impl FromStr for WalletDaemonAuth {
    type Err = anyhow::Error;

    fn from_str(auth_str: &str) -> Result<Self, Self::Err> {
        match auth_str {
            "none" => Ok(WalletDaemonAuth::None),
            "webauthn" => Ok(WalletDaemonAuth::Webauthn),
            _ => Err(anyhow!("Invalid auth option!")),
        }
    }
}

impl Display for WalletDaemonAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WalletDaemonAuth::None => write!(f, "none"),
            WalletDaemonAuth::Webauthn => write!(f, "webauthn"),
        }
    }
}
#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use tari_ootle_wallet_sdk::Network;

    use super::*;
    use crate::config::{CompileConfig, ExecutableConfig, ProcessesConfig, WebserverConfig};

    fn sample_config(executables: Vec<ExecutableConfig>) -> Config {
        Config {
            base_dir: PathBuf::from("data/swarm"),
            start_port: 12000,
            network: Network::LocalNet,
            settings: HashMap::new(),
            webserver: WebserverConfig::default(),
            processes: ProcessesConfig {
                force_compile: true,
                instances: vec![],
                executables,
            },
            skip_registration: false,
            enable_manual_validator_connect: false,
            public_ip: None,
            log_to_file: false,
        }
    }

    fn overrides_with_binaries_root(root: PathBuf) -> Overrides {
        Overrides {
            webui_listen_address: None,
            no_compile: false,
            binaries_root: Some(root),
            start_port: None,
            skip_registration: false,
            wallet_daemon_auth: None,
            wallet_seed_words: None,
        }
    }

    #[test]
    fn binaries_root_disables_force_compile_and_sets_executable_paths() {
        let dir = tempfile::tempdir().unwrap();
        let compile = CompileConfig {
            working_dir: Some(PathBuf::from("../tari")),
            package_name: "tari_validator_node".to_string(),
            target_dir: None,
            features: vec![],
            envs: vec![],
        };
        let mut config = sample_config(vec![ExecutableConfig {
            instance_type: InstanceType::TariValidatorNode,
            execuable_path: None,
            compile: Some(compile),
        }]);

        overrides_with_binaries_root(dir.path().to_path_buf())
            .apply(&mut config)
            .unwrap();

        assert!(!config.processes.force_compile);
        assert_eq!(
            config.processes.executables[0].execuable_path,
            Some(add_ext(dir.path().canonicalize().unwrap().join("tari_validator_node")))
        );
        assert!(config.processes.executables[0].compile.is_some());
    }

    #[test]
    fn binaries_root_rejects_nonexistent_directory_even_when_executables_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = sample_config(vec![]);
        let err = overrides_with_binaries_root(dir.path().join("does-not-exist"))
            .apply(&mut config)
            .unwrap_err();
        assert!(err.to_string().contains("Root override path does not exist"), "{err:#}");
    }
}
