//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    borrow::Cow,
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
};

use tokio::sync::{mpsc, oneshot};
use url::Url;

use crate::{
    config::InstanceType,
    process_manager::{AllocatedPorts, Instance, InstanceId},
};

type Reply<T> = oneshot::Sender<anyhow::Result<T>>;

pub enum ProcessManagerRequest {
    CreateInstance {
        name: Option<String>,
        instance_type: InstanceType,
        settings: HashMap<String, String>,
        reply: Reply<InstanceId>,
    },
    ListInstances {
        by_type: Option<InstanceType>,
        reply: Reply<Vec<InstanceInfo>>,
    },
    StartInstance {
        instance_id: InstanceId,
        reply: Reply<()>,
    },
    StopInstance {
        instance_id: InstanceId,
        reply: Reply<()>,
    },
    DeleteInstanceData {
        instance_id: InstanceId,
        reply: Reply<()>,
    },
    MineBlocks {
        blocks: u64,
        reply: Reply<()>,
    },
    RegisterValidatorNode {
        instance_id: InstanceId,
        reply: Reply<()>,
    },
    ExitValidatorNode {
        instance_id: InstanceId,
        reply: Reply<()>,
    },
    BurnFunds {
        amount: u64,
        wallet_instance_id: InstanceId,
        account_name: String,
        out_path: PathBuf,
        reply: Reply<PathBuf>,
    },
    GetMinotariNodeDetails {
        instance_id: InstanceId,
        reply: Reply<MinotariNodeDetails>,
    },
}

#[derive(Debug, Clone)]
pub struct MinotariNodeDetails {
    pub instance_info: InstanceInfo,
    pub height: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct InstanceInfo {
    pub id: InstanceId,
    pub name: String,
    pub ports: AllocatedPorts,
    pub base_path: PathBuf,
    /// Where the daemon captures this process's stdout and stderr. The parent of `base_path`, which points at the
    /// network subdirectory the process writes its own logs into.
    pub stdout_log_path: PathBuf,
    pub stderr_log_path: PathBuf,
    pub instance_type: InstanceType,
    pub settings: HashMap<String, String>,
    pub is_running: bool,
    /// True if the config file has been modified since this instance was last started.
    /// The user should restart the instance to apply the new configuration.
    pub is_config_dirty: bool,
}

/// Formats a `public_ip` setting as a URL host component.
/// Loopback literals map to `"localhost"` (required for WebAuthn) and IPv6 addresses are bracketed.
pub(crate) fn format_public_host(public_ip: Option<&str>) -> Cow<'_, str> {
    let Some(host) = public_ip else {
        return Cow::Borrowed("localhost");
    };
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) if v4 == Ipv4Addr::LOCALHOST => Cow::Borrowed("localhost"),
        Ok(IpAddr::V6(v6)) if v6 == Ipv6Addr::LOCALHOST => Cow::Borrowed("localhost"),
        Ok(IpAddr::V6(v6)) => Cow::Owned(format!("[{v6}]")),
        _ => Cow::Borrowed(host),
    }
}

/// Formats an IP address and TCP port as a multiaddr (`/ip4/...` or `/ip6/...`).
pub(crate) fn format_tcp_multiaddr(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("/ip4/{v4}/tcp/{port}"),
        IpAddr::V6(v6) => format!("/ip6/{v6}/tcp/{port}"),
    }
}

/// Formats a `public_ip` setting and TCP port as a multiaddr, defaulting to `127.0.0.1`.
pub(crate) fn format_public_tcp_multiaddr(public_ip: Option<&str>, port: u16) -> String {
    let host = public_ip.unwrap_or("127.0.0.1").trim_matches(['[', ']']);
    match host.parse::<IpAddr>() {
        Ok(ip) => format_tcp_multiaddr(ip, port),
        Err(_) => format!("/dns4/{host}/tcp/{port}"),
    }
}

impl InstanceInfo {
    pub fn get_public_web_url(&self) -> Url {
        match self.settings.get("public_web_url") {
            Some(url) => url
                .parse()
                .expect("Invalid web URL. Please check `public_web_url` in your config."),
            None => {
                let public_host = format_public_host(self.settings.get("public_ip").map(String::as_str));
                let web_port = self.ports.get("web").expect("web port not found");
                format!("http://{public_host}:{web_port}")
                    .parse()
                    .expect("Invalid web URL")
            },
        }
    }

    pub fn get_public_json_rpc_url(&self) -> Url {
        match self.settings.get("public_json_rpc_url") {
            Some(url) => url
                .parse()
                .expect("Invalid JSON RPC URL. Please check `public_json_rpc_url` in your config."),
            None => {
                let public_host = format_public_host(self.settings.get("public_ip").map(String::as_str));
                let web_port = self.ports.get("jrpc").expect("jrpc port not found");
                format!("http://{public_host}:{web_port}/json_rpc")
                    .parse()
                    .expect("Invalid JSON-RPC URL")
            },
        }
    }

    pub fn get_public_api_url(&self) -> Url {
        match self.settings.get("public_api_url") {
            Some(url) => url
                .parse()
                .expect("Invalid API URL. Please check `public_api_url` in your config."),
            None => {
                let public_host = format_public_host(self.settings.get("public_ip").map(String::as_str));
                let web_port = self.ports.get("api").expect("api port not found");
                format!("http://{public_host}:{web_port}")
                    .parse()
                    .expect("Invalid api URL")
            },
        }
    }
}

impl From<&Instance> for InstanceInfo {
    fn from(instance: &Instance) -> Self {
        Self {
            id: instance.id(),
            name: instance.name().to_string(),
            ports: instance.allocated_ports().clone(),
            base_path: instance.base_path().clone(),
            stdout_log_path: instance.stdout_log_path(),
            stderr_log_path: instance.stderr_log_path(),
            instance_type: instance.instance_type(),
            settings: instance.settings().clone(),
            is_running: instance.is_running(),
            is_config_dirty: instance.is_config_dirty(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessManagerHandle {
    tx_request: mpsc::Sender<ProcessManagerRequest>,
}

impl ProcessManagerHandle {
    pub fn new(tx_request: mpsc::Sender<ProcessManagerRequest>) -> Self {
        Self { tx_request }
    }

    pub async fn create_instance<A: Into<HashMap<String, String>>>(
        &self,
        name: Option<String>,
        instance_type: InstanceType,
        settings: A,
    ) -> anyhow::Result<InstanceId> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::CreateInstance {
                name,
                instance_type,
                settings: settings.into(),
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub async fn list_instances(&self, by_type: Option<InstanceType>) -> anyhow::Result<Vec<InstanceInfo>> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::ListInstances {
                by_type,
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub async fn get_instance_by_name(&self, name: String) -> anyhow::Result<Option<InstanceInfo>> {
        let (tx_reply, rx_reply) = oneshot::channel();
        // TODO: consider optimizing this by adding a new request variant
        self.tx_request
            .send(ProcessManagerRequest::ListInstances {
                by_type: None,
                reply: tx_reply,
            })
            .await?;

        let intances = rx_reply.await??;
        Ok(intances.into_iter().find(|i| i.name == name))
    }

    pub async fn get_instance(&self, id: InstanceId) -> anyhow::Result<Option<InstanceInfo>> {
        let (tx_reply, rx_reply) = oneshot::channel();
        // TODO: consider optimizing this by adding a new request variant
        self.tx_request
            .send(ProcessManagerRequest::ListInstances {
                by_type: None,
                reply: tx_reply,
            })
            .await?;

        let intances = rx_reply.await??;
        Ok(intances.into_iter().find(|i| i.id == id))
    }

    pub async fn get_minotari_node_details(&self, id: InstanceId) -> anyhow::Result<MinotariNodeDetails> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::GetMinotariNodeDetails {
                instance_id: id,
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    // pub async fn list_minotari_nodes(&self) -> anyhow::Result<Vec<InstanceInfo>> {
    //     self.list_instances(Some(InstanceType::MinoTariNode)).await
    // }
    //
    // pub async fn list_minotari_console_wallets(&self) -> anyhow::Result<Vec<InstanceInfo>> {
    //     self.list_instances(Some(InstanceType::MinoTariConsoleWallet)).await
    // }

    pub async fn list_validator_nodes(&self) -> anyhow::Result<Vec<InstanceInfo>> {
        self.list_instances(Some(InstanceType::TariValidatorNode)).await
    }

    // pub async fn list_minotari_miners(&self) -> anyhow::Result<Vec<InstanceInfo>> {
    //     self.list_instances(Some(InstanceType::MinoTariMiner)).await
    // }

    pub async fn list_indexers(&self) -> anyhow::Result<Vec<InstanceInfo>> {
        self.list_instances(Some(InstanceType::TariIndexer)).await
    }

    pub async fn list_wallet_daemons(&self) -> anyhow::Result<Vec<InstanceInfo>> {
        self.list_instances(Some(InstanceType::TariWalletDaemon)).await
    }

    pub async fn mine_blocks(&self, blocks: u64) -> anyhow::Result<()> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::MineBlocks {
                blocks,
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub async fn start_instance(&self, instance_id: InstanceId) -> anyhow::Result<()> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::StartInstance {
                instance_id,
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub async fn stop_instance(&self, instance_id: InstanceId) -> anyhow::Result<()> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::StopInstance {
                instance_id,
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub async fn delete_instance_data(&self, instance_id: InstanceId) -> anyhow::Result<()> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::DeleteInstanceData {
                instance_id,
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub async fn register_validator_node(&self, instance_id: InstanceId) -> anyhow::Result<()> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::RegisterValidatorNode {
                instance_id,
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub async fn exit_validator_node(&self, instance_id: InstanceId) -> anyhow::Result<()> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::ExitValidatorNode {
                instance_id,
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub async fn burn_funds<P: AsRef<Path>>(
        &self,
        amount: u64,
        wallet_instance_id: InstanceId,
        account_name: String,
        out_path: P,
    ) -> anyhow::Result<PathBuf> {
        let (tx_reply, rx_reply) = oneshot::channel();
        self.tx_request
            .send(ProcessManagerRequest::BurnFunds {
                amount,
                wallet_instance_id,
                account_name,
                out_path: out_path.as_ref().to_path_buf(),
                reply: tx_reply,
            })
            .await?;

        rx_reply.await?
    }

    pub(crate) async fn stop_all(&self) -> anyhow::Result<usize> {
        let instances = self.list_instances(None).await?;
        log::info!("Stopping {} instances", instances.len());
        let num_instances = instances.len();
        for instance in instances {
            log::info!("Stopping instance: {}", instance.name);
            self.stop_instance(instance.id).await?;
        }
        log::info!("Stopped {} instances", num_instances);
        Ok(num_instances)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_manager::PortAllocator;

    fn test_instance_info(public_ip: Option<&str>) -> InstanceInfo {
        let mut ports = PortAllocator::new(18000, &[]).create(InstanceType::TariValidatorNode);
        ports.set_port("web", 18001);
        ports.set_port("jrpc", 18002);
        ports.set_port("api", 18003);

        let mut settings = HashMap::new();
        if let Some(ip) = public_ip {
            settings.insert("public_ip".to_string(), ip.to_string());
        }

        InstanceInfo {
            id: 1,
            name: "vn-0".to_string(),
            ports,
            base_path: PathBuf::from("/tmp/vn-0"),
            stdout_log_path: PathBuf::from("/tmp/stdout.log"),
            stderr_log_path: PathBuf::from("/tmp/stderr.log"),
            instance_type: InstanceType::TariValidatorNode,
            settings,
            is_running: false,
            is_config_dirty: false,
        }
    }

    #[test]
    fn public_urls_bracket_ipv6_and_map_loopback_to_localhost() {
        let ipv6 = test_instance_info(Some("2001:db8::1"));
        assert_eq!(ipv6.get_public_web_url().as_str(), "http://[2001:db8::1]:18001/");
        assert_eq!(
            ipv6.get_public_json_rpc_url().as_str(),
            "http://[2001:db8::1]:18002/json_rpc"
        );
        assert_eq!(ipv6.get_public_api_url().as_str(), "http://[2001:db8::1]:18003/");

        for loopback in [Some("::1"), Some("127.0.0.1"), None] {
            let info = test_instance_info(loopback);
            assert_eq!(info.get_public_web_url().as_str(), "http://localhost:18001/");
            assert_eq!(info.get_public_json_rpc_url().as_str(), "http://localhost:18002/json_rpc");
            assert_eq!(info.get_public_api_url().as_str(), "http://localhost:18003/");
        }

        let ipv4 = test_instance_info(Some("10.0.0.1"));
        assert_eq!(ipv4.get_public_web_url().as_str(), "http://10.0.0.1:18001/");
        assert_eq!(ipv4.get_public_json_rpc_url().as_str(), "http://10.0.0.1:18002/json_rpc");
        assert_eq!(ipv4.get_public_api_url().as_str(), "http://10.0.0.1:18003/");
    }

    #[test]
    fn format_public_host_preserves_hostnames_and_bracketed_ipv6() {
        assert_eq!(format_public_host(Some("node.example.com")).as_ref(), "node.example.com");
        assert_eq!(format_public_host(Some("[2001:db8::1]")).as_ref(), "[2001:db8::1]");
    }

    #[test]
    fn tcp_multiaddr_helpers_select_ip4_ip6_or_dns4() {
        assert_eq!(
            format_tcp_multiaddr(IpAddr::V4(Ipv4Addr::LOCALHOST), 18100),
            "/ip4/127.0.0.1/tcp/18100"
        );
        assert_eq!(
            format_tcp_multiaddr(IpAddr::V6(Ipv6Addr::LOCALHOST), 18100),
            "/ip6/::1/tcp/18100"
        );
        assert_eq!(format_public_tcp_multiaddr(None, 18100), "/ip4/127.0.0.1/tcp/18100");
        assert_eq!(
            format_public_tcp_multiaddr(Some("2001:db8::1"), 18100),
            "/ip6/2001:db8::1/tcp/18100"
        );
        assert_eq!(
            format_public_tcp_multiaddr(Some("[2001:db8::1]"), 18100),
            "/ip6/2001:db8::1/tcp/18100"
        );
        assert_eq!(
            format_public_tcp_multiaddr(Some("node.example.com"), 18100),
            "/dns4/node.example.com/tcp/18100"
        );
    }
}
