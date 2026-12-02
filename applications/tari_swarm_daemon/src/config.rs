//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    collections::HashMap,
    fmt,
    fmt::Display,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

use tari_ootle_wallet_sdk::Network;
use tokio::{
    fs::File,
    io,
    io::{AsyncReadExt, AsyncWriteExt},
};

use crate::cli::Cli;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct Config {
    pub base_dir: PathBuf,
    pub start_port: u16,
    pub network: Network,
    #[serde(default)]
    pub settings: HashMap<String, String>,
    pub webserver: WebserverConfig,
    #[serde(flatten)]
    pub processes: ProcessesConfig,
    #[serde(default)]
    pub skip_registration: bool,
    #[serde(default)]
    pub enable_manual_validator_connect: bool,
    pub public_ip: Option<IpAddr>,
    #[serde(default)]
    pub log_to_file: bool,
}

impl Config {
    pub async fn load_with_cli(cli: &Cli) -> anyhow::Result<Self> {
        let mut config = Self::load_from_file(cli.get_config_path()).await?;
        config.overrides_from_cli(cli);
        Ok(config)
    }

    pub async fn load_from_file<P: AsRef<Path>>(file: P) -> anyhow::Result<Self> {
        let mut file = File::open(file).await?;
        Self::load_from_reader(&mut file).await
    }

    pub async fn load_from_reader<R: io::AsyncRead + Unpin>(reader: &mut R) -> anyhow::Result<Self> {
        let mut s = String::new();
        reader.read_to_string(&mut s).await?;
        let config = toml::from_str(&s)?;
        Ok(config)
    }

    pub(crate) async fn write<W: io::AsyncWrite + Unpin>(&self, mut writer: W) -> anyhow::Result<()> {
        let toml = toml::to_string_pretty(self)?;
        writer.write_all(toml.as_bytes()).await?;
        Ok(())
    }

    fn overrides_from_cli(&mut self, cli: &Cli) {
        if let Some(ref base_dir) = cli.common.base_dir {
            self.base_dir.clone_from(base_dir);
        }
        if let Some(network) = cli.common.network {
            self.network = network;
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WebserverConfig {
    pub bind_address: SocketAddr,
    pub base_auth: Option<BasicAuthConfig>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BasicAuthConfig {
    pub username: String,
    pub password: String,
}

impl Default for WebserverConfig {
    fn default() -> Self {
        Self {
            bind_address: SocketAddr::from(([127, 0, 0, 1], 8080)),
            base_auth: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessesConfig {
    /// If true, the executables will be compiled even if the target binary file exists
    pub force_compile: bool,
    pub instances: Vec<InstanceConfig>,
    pub executables: Vec<ExecutableConfig>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceConfig {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default)]
    pub use_execution_for: Option<InstanceType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default)]
    pub base_path: Option<PathBuf>,
    pub instance_type: InstanceType,
    pub num_instances: u32,
    #[serde(default)]
    pub settings: HashMap<String, String>,
    #[serde(default)]
    pub envs: Vec<(String, String)>,
    /// Override the initial port-allocation port for this instance.
    #[serde(default, rename = "start_port")]
    pub start_port_override: Option<u16>,
    /// Start-up waits for each of these instances to exit successfully before starting the instances
    /// configured after it, for a one-shot whose output those instances read when they start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run_to_completion: bool,
}

impl InstanceConfig {
    pub fn new(instance_type: InstanceType) -> Self {
        Self {
            name: instance_type.to_string(),
            use_execution_for: None,
            base_path: None,
            instance_type,
            num_instances: 1,
            settings: HashMap::new(),
            start_port_override: None,
            envs: Vec::new(),
            run_to_completion: false,
        }
    }

    pub fn with_name<S: Into<String>>(mut self, name: S) -> Self {
        self.name = name.into();
        self
    }

    pub fn use_execution_for(mut self, instance_type: InstanceType) -> Self {
        self.use_execution_for = Some(instance_type);
        self
    }

    pub fn with_base_path_override<P: Into<PathBuf>>(mut self, base_path: P) -> Self {
        self.base_path = Some(base_path.into());
        self
    }

    #[allow(dead_code)]
    pub fn with_setting<K: Into<String>, V: ToString>(mut self, key: K, value: V) -> Self {
        self.settings.insert(key.into(), value.to_string());
        self
    }

    pub fn run_to_completion(mut self) -> Self {
        self.run_to_completion = true;
        self
    }

    pub fn with_num_instances(mut self, num_instances: u32) -> Self {
        self.num_instances = num_instances;
        self
    }

    pub fn execution_instance_type(&self) -> InstanceType {
        self.use_execution_for.unwrap_or(self.instance_type)
    }

    pub fn instance_name(&self, index: u32) -> String {
        format!("{}-#{:02}", self.name, index)
    }

    pub fn base_path_override(&self) -> Option<&PathBuf> {
        self.base_path.as_ref()
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub enum InstanceType {
    MinoTariNode,
    MinoTariConsoleWallet,
    MinoTariMiner,
    TariValidatorNode,
    TariIndexer,
    TariWalletDaemon,
    TariWalletDaemonCreateKey,
}

impl InstanceType {
    pub fn is_base_layer_node(self) -> bool {
        matches!(self, InstanceType::MinoTariNode | InstanceType::MinoTariConsoleWallet)
    }

    pub fn is_tari_node(self) -> bool {
        matches!(
            self,
            InstanceType::TariValidatorNode | InstanceType::TariIndexer | InstanceType::TariWalletDaemon
        )
    }

    pub fn is_miner(self) -> bool {
        matches!(self, InstanceType::MinoTariMiner)
    }

    pub fn is_wallet_daemon(self) -> bool {
        matches!(self, InstanceType::TariWalletDaemon)
    }

    pub fn is_validator(self) -> bool {
        matches!(self, InstanceType::TariValidatorNode)
    }

    pub fn is_wallet_daemon_create_key(self) -> bool {
        matches!(self, InstanceType::TariWalletDaemonCreateKey)
    }
}

impl Display for InstanceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutableConfig {
    pub instance_type: InstanceType,
    pub execuable_path: Option<PathBuf>,
    pub compile: Option<CompileConfig>,
}

impl ExecutableConfig {
    pub fn get_executable_path(&self) -> Option<PathBuf> {
        self.execuable_path
            .clone()
            .or_else(|| self.compile.as_ref().map(CompileConfig::bin_path))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompileConfig {
    pub working_dir: Option<PathBuf>,
    pub package_name: String,
    pub target_dir: Option<PathBuf>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub envs: Vec<(String, String)>,
}

impl CompileConfig {
    pub fn target_dir(&self) -> PathBuf {
        self.target_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("target/release"))
    }

    pub fn working_dir(&self) -> PathBuf {
        self.working_dir.clone().unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn bin_path(&self) -> PathBuf {
        add_ext(self.working_dir().join(self.target_dir()).join(&self.package_name))
    }
}

pub(crate) fn add_ext(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        path.with_extension("exe")
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Commands, CommonCli, Overrides};

    fn sample_config() -> Config {
        Config {
            base_dir: PathBuf::from("data/swarm"),
            start_port: 12000,
            network: Network::LocalNet,
            settings: HashMap::new(),
            webserver: WebserverConfig::default(),
            processes: ProcessesConfig {
                force_compile: true,
                instances: vec![],
                executables: vec![],
            },
            skip_registration: false,
            enable_manual_validator_connect: false,
            public_ip: None,
            log_to_file: false,
        }
    }

    fn sample_overrides(skip_registration: bool) -> Overrides {
        Overrides {
            webui_listen_address: None,
            no_compile: false,
            binaries_root: None,
            start_port: None,
            skip_registration,
            wallet_daemon_auth: None,
            wallet_seed_words: None,
        }
    }

    #[test]
    fn run_to_completion_is_read_from_the_config_and_off_by_default() {
        let one_shot: InstanceConfig = toml::from_str(
            r#"
            name = "Wallet Daemon Create Key"
            instance_type = "TariWalletDaemonCreateKey"
            num_instances = 1
            run_to_completion = true
            "#,
        )
        .unwrap();
        assert!(one_shot.run_to_completion);

        let node: InstanceConfig = toml::from_str(
            r#"
            name = "Validator node"
            instance_type = "TariValidatorNode"
            num_instances = 1
            "#,
        )
        .unwrap();
        assert!(!node.run_to_completion);
        assert!(!toml::to_string(&node).unwrap().contains("run_to_completion"));
    }

    #[test]
    fn get_executable_path_uses_compile_bin_path() {
        let compile = CompileConfig {
            working_dir: Some(PathBuf::from("../tari")),
            package_name: "minotari_node".to_string(),
            target_dir: None,
            features: vec![],
            envs: vec![],
        };
        let exec = ExecutableConfig {
            instance_type: InstanceType::MinoTariNode,
            execuable_path: None,
            compile: Some(compile.clone()),
        };

        assert_eq!(exec.get_executable_path(), Some(compile.bin_path()));
    }

    #[test]
    fn skip_registration_is_preserved_and_overridden_from_cli() {
        let mut config = sample_config();
        config.skip_registration = true;

        let cli_without_flag = Cli {
            common: CommonCli {
                base_dir: None,
                config_path: PathBuf::from("./config.toml"),
                network: None,
            },
            command: Commands::Start(sample_overrides(false)),
        };
        config.overrides_from_cli(&cli_without_flag);
        sample_overrides(false).apply(&mut config).unwrap();
        assert!(config.skip_registration);

        let mut config_default = sample_config();
        sample_overrides(true).apply(&mut config_default).unwrap();
        assert!(config_default.skip_registration);
    }

    #[tokio::test]
    async fn enable_manual_validator_connect_roundtrips_through_toml() {
        let mut enabled = sample_config();
        enabled.enable_manual_validator_connect = true;
        let mut buf = Vec::new();
        enabled.write(&mut buf).await.unwrap();
        let serialized = String::from_utf8(buf).unwrap();
        assert!(serialized.contains("enable_manual_validator_connect = true"), "{serialized}");
        let reloaded = Config::load_from_reader(&mut serialized.as_bytes()).await.unwrap();
        assert!(reloaded.enable_manual_validator_connect);

        let disabled = sample_config();
        let mut buf = Vec::new();
        disabled.write(&mut buf).await.unwrap();
        let serialized = String::from_utf8(buf).unwrap();
        assert!(serialized.contains("enable_manual_validator_connect = false"), "{serialized}");
        let reloaded = Config::load_from_reader(&mut serialized.as_bytes()).await.unwrap();
        assert!(!reloaded.enable_manual_validator_connect);

        let without_key: String = serialized
            .lines()
            .filter(|line| !line.starts_with("enable_manual_validator_connect"))
            .collect::<Vec<_>>()
            .join("\n");
        let reloaded = Config::load_from_reader(&mut without_key.as_bytes()).await.unwrap();
        assert!(!reloaded.enable_manual_validator_connect);
    }
}
