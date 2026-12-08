//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{path::PathBuf, time::Duration};

use async_trait::async_trait;
use tokio::process::Command;

use crate::{
    process_definitions::{ARGS_SETTINGS_KEY, ProcessContext, ProcessDefinition},
    process_manager::{format_public_tcp_multiaddr, format_tcp_multiaddr},
};

#[derive(Debug, Default)]
pub struct MinotariNode;

impl MinotariNode {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl ProcessDefinition for MinotariNode {
    async fn get_command(&self, mut context: ProcessContext<'_>) -> anyhow::Result<Command> {
        let mut command = Command::new(context.bin());
        let p2p_port = context.get_free_port("p2p").await?;
        let grpc_port = context.get_free_port("grpc").await?;
        let http_api_port = context.get_free_port("http_api").await?;
        let listen_ip = *context.listen_ip();
        let listener_address = format_tcp_multiaddr(listen_ip, p2p_port);
        let public_address = format_public_tcp_multiaddr(context.get_setting("public_ip"), p2p_port);
        let grpc_address = format_tcp_multiaddr(listen_ip, grpc_port);

        let network = context.network();

        command
            .envs(context.environment())
            .arg("-b")
            .arg(context.base_path())
            .arg("--network")
            .arg(network.to_string())
            .arg("-pbase_node.p2p.transport.type=tcp")
            .arg(format!(
                "-pbase_node.p2p.transport.tcp.listener_address={listener_address}"
            ))
            .arg(format!("-p{network}.base_node.identity_file=config/base_node_id.json"))
            .arg(format!("-pbase_node.p2p.public_addresses={public_address}"))
            .arg(format!("-pbase_node.grpc_address={grpc_address}"))
            .arg(format!("-pbase_node.http_wallet_query_service.port={http_api_port}"))
            .arg("-pbase_node.grpc_server_allow_methods=list_headers")
            .args([
                "--non-interactive",
                "--enable-mining",
                "--enable-second-layer",
                "-pbase_node.p2p.allow_test_addresses=true",
                "-pbase_node.metadata_auto_ping_interval=3",
                "-pbase_node.report_grpc_error=true",
                "-pbase_node.grpc_tls_enabled=false",
            ]);

        if let Some(args) = context.get_setting(ARGS_SETTINGS_KEY) {
            for arg in args.split_whitespace() {
                command.arg(arg);
            }
        }

        Ok(command)
    }

    fn get_relative_data_path(&self) -> Option<PathBuf> {
        Some("data".into())
    }

    fn after_start_delay(&self) -> Duration {
        // The identity file take a little while to be created
        Duration::from_secs(1)
    }
}
