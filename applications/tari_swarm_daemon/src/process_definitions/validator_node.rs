//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{net::SocketAddr, path::PathBuf};

use anyhow::anyhow;
use async_trait::async_trait;
use log::debug;
use tokio::process::Command;

use crate::process_definitions::{
    ARGS_SETTINGS_KEY,
    CLAIM_KEY_FILE_NAME,
    CLAIM_PUBLIC_KEY_SETTINGS_KEY,
    ProcessContext,
    ProcessDefinition,
};

#[derive(Debug, Default)]
pub struct ValidatorNode;

impl ValidatorNode {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl ProcessDefinition for ValidatorNode {
    async fn get_command(&self, mut context: ProcessContext<'_>) -> anyhow::Result<Command> {
        // The validator refuses to start without a fee claim key, so the swarm reports the missing key
        // before allocating ports or forking a process that would exit immediately.
        let claim_public_key = context
            .get_setting(CLAIM_PUBLIC_KEY_SETTINGS_KEY)
            .ok_or_else(|| {
                anyhow!(
                    "Validator node #{} has no fee claim public key: {} was not found in {}. Add a \
                     TariWalletDaemonCreateKey instance before the validators, or set \
                     `{CLAIM_PUBLIC_KEY_SETTINGS_KEY}` in the validator instance settings",
                    context.instance_id(),
                    CLAIM_KEY_FILE_NAME,
                    context.processes_path().display()
                )
            })?
            .to_string();
        let mut command = Command::new(context.bin());
        let jrpc_port = context.get_free_port("jrpc").await?;
        // The web UI is served from the JSON-RPC port. Some other components expect a "web" port.
        context.port_allocator_mut().set_port("web", jrpc_port);
        let p2p_port = context.get_free_port("p2p").await?;
        let metrics_port = context.get_free_port("metrics").await?;
        let listen_ip = *context.listen_ip();

        let json_rpc_address = SocketAddr::new(listen_ip, jrpc_port);
        let metrics_address = SocketAddr::new(listen_ip, metrics_port);

        let base_node = context
            .minotari_nodes()
            .next()
            .ok_or_else(|| anyhow!("Base nodes should be started before validator nodes"))?;

        let base_node_grpc_url = base_node
            .instance()
            .allocated_ports()
            .get("grpc")
            .map(|port| format!("http://127.0.0.1:{port}"))
            .ok_or_else(|| anyhow!("grpc port not found for base node"))?;

        debug!(
            "Starting validator node #{} with base node grpc address: {}",
            context.instance_id(),
            base_node_grpc_url
        );

        command.arg(format!("-pvalidator_node.fee_claim_public_key={claim_public_key}"));
        // The one claim key is shared by every validator in the swarm, so seating it as a council
        // of one gives every node the same genesis and the swarm's wallet the power to move the
        // burn rate.
        command.arg("-pvalidator_node.genesis_council.threshold=1");
        command.arg(format!("-pvalidator_node.genesis_council.members={claim_public_key}"));

        command
            .envs(context.environment())
            .arg("-b")
            .arg(context.base_path())
            .arg("--network")
            .arg(context.network().to_string())
            // The swarm web UI polls each validator's JSON-RPC from its own origin
            .arg("--enable-permissive-cors")
            .arg(format!(
                "-pepoch_oracle.base_layer.base_node_grpc_url={base_node_grpc_url}"
            ))
            .arg(format!("-pvalidator_node.p2p.listener_port={p2p_port}"))
            .arg(format!("-pvalidator_node.json_rpc_listener_address={json_rpc_address}"))
            .arg(format!("-pvalidator_node.metrics_listener_address={metrics_address}"))
            .arg(format!(
                "-pvalidator_node.localnet_consensus_constants_file={}",
                context.consensus_constants_file().display()
            ));
        // .arg("-pepoch_oracle.base_layer.scanning_interval=1");

        if let Some(console_port) = context.get_setting("tokio_console_port") {
            command.arg(format!("--tokio-console-port={console_port}"));
        }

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
}
