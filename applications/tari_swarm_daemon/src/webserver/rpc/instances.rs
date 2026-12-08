//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{collections::HashMap, path::PathBuf};

use axum_jrpc::error::{JsonRpcError, JsonRpcErrorReason};
use serde::{Deserialize, Serialize};

use crate::{config::InstanceType, process_manager::InstanceId, webserver::context::HandlerContext};

#[derive(Debug, Clone, Deserialize)]
pub struct StartAllRequest {
    instance_type: Option<InstanceType>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartAllResponse {
    pub num_instances: u32,
}

pub async fn start_all(context: &HandlerContext, req: StartAllRequest) -> Result<StartAllResponse, anyhow::Error> {
    let instances: Vec<_> = context
        .process_manager()
        .list_instances(req.instance_type)
        .await?
        .into_iter()
        .filter(|instance| {
            req.instance_type.is_some() ||
                (!instance.instance_type.is_wallet_daemon_create_key() && !instance.instance_type.is_miner())
        })
        .collect();

    let num_instances = instances.len() as u32;
    for instance in instances {
        context.process_manager().start_instance(instance.id).await?;
    }

    Ok(StartAllResponse { num_instances })
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartInstanceRequest {
    pub by_name: Option<String>,
    pub by_id: Option<InstanceId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartInstanceResponse {
    pub success: bool,
}

pub async fn start(
    context: &HandlerContext,
    req: StartInstanceRequest,
) -> Result<StartInstanceResponse, anyhow::Error> {
    let instance = match (req.by_name, req.by_id) {
        (_, Some(id)) => context.process_manager().get_instance(id).await?,
        (Some(name), None) => context.process_manager().get_instance_by_name(name).await?,
        (None, None) => {
            return Err(JsonRpcError::new(
                JsonRpcErrorReason::InvalidParams,
                "Either `by_name` or `by_id` must be provided".to_string(),
                serde_json::Value::Null,
            )
            .into());
        },
    };

    let instance = instance.ok_or_else(|| {
        JsonRpcError::new(
            JsonRpcErrorReason::ApplicationError(404),
            "Instance not found".to_string(),
            serde_json::Value::Null,
        )
    })?;

    context.process_manager().start_instance(instance.id).await?;

    Ok(StartInstanceResponse { success: true })
}

#[derive(Debug, Clone, Deserialize)]
pub struct StopInstanceRequest {
    pub by_name: Option<String>,
    pub by_id: Option<InstanceId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StopInstanceResponse {
    pub success: bool,
}

pub async fn stop(context: &HandlerContext, req: StopInstanceRequest) -> Result<StopInstanceResponse, anyhow::Error> {
    let instance = match (req.by_name, req.by_id) {
        (_, Some(id)) => context.process_manager().get_instance(id).await?,
        (Some(name), None) => context.process_manager().get_instance_by_name(name).await?,
        (None, None) => {
            return Err(JsonRpcError::new(
                JsonRpcErrorReason::InvalidParams,
                "Either `by_name` or `by_id` must be provided".to_string(),
                serde_json::Value::Null,
            )
            .into());
        },
    };

    let instance = instance.ok_or_else(|| {
        JsonRpcError::new(
            JsonRpcErrorReason::ApplicationError(404),
            "Instance not found".to_string(),
            serde_json::Value::Null,
        )
    })?;

    context.process_manager().stop_instance(instance.id).await?;

    Ok(StopInstanceResponse { success: true })
}

#[derive(Debug, Clone, Deserialize)]
pub struct StopAllRequest {
    instance_type: Option<InstanceType>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StopAllResponse {
    pub num_instances: u32,
}

pub async fn stop_all(context: &HandlerContext, req: StopAllRequest) -> Result<StopAllResponse, anyhow::Error> {
    let instances = context.process_manager().list_instances(req.instance_type).await?;

    let num_instances = instances.len() as u32;
    for instance in instances {
        context.process_manager().stop_instance(instance.id).await?;
    }

    Ok(StopAllResponse { num_instances })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListInstancesRequest {
    pub by_type: Option<InstanceType>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListInstancesResponse {
    pub instances: Vec<InstanceInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceInfo {
    pub id: InstanceId,
    pub name: String,
    pub ports: HashMap<&'static str, u16>,
    pub settings: HashMap<String, String>,
    pub base_path: PathBuf,
    pub instance_type: InstanceType,
    pub is_running: bool,
    pub is_config_dirty: bool,
}

impl From<crate::process_manager::InstanceInfo> for InstanceInfo {
    fn from(value: crate::process_manager::InstanceInfo) -> Self {
        Self {
            id: value.id,
            name: value.name,
            ports: value.ports.into_ports(),
            settings: value.settings,
            base_path: value.base_path,
            instance_type: value.instance_type,
            is_running: value.is_running,
            is_config_dirty: value.is_config_dirty,
        }
    }
}

pub async fn list(context: &HandlerContext, req: ListInstancesRequest) -> Result<ListInstancesResponse, anyhow::Error> {
    let instances = context.process_manager().list_instances(req.by_type).await?;
    Ok(ListInstancesResponse {
        instances: instances.into_iter().map(Into::into).collect(),
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeleteInstanceDataRequest {
    pub by_name: Option<String>,
    pub by_id: Option<InstanceId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeleteInstanceDataResponse {
    pub success: bool,
}

pub async fn delete_data(
    context: &HandlerContext,
    req: DeleteInstanceDataRequest,
) -> Result<DeleteInstanceDataResponse, anyhow::Error> {
    let instance = match (req.by_name, req.by_id) {
        (_, Some(id)) => context.process_manager().get_instance(id).await?,
        (Some(name), None) => context.process_manager().get_instance_by_name(name).await?,
        (None, None) => {
            return Err(JsonRpcError::new(
                JsonRpcErrorReason::InvalidParams,
                "Either `by_name` or `by_id` must be provided".to_string(),
                serde_json::Value::Null,
            )
            .into());
        },
    };

    let instance = instance.ok_or_else(|| {
        JsonRpcError::new(
            JsonRpcErrorReason::ApplicationError(404),
            "Instance not found".to_string(),
            serde_json::Value::Null,
        )
    })?;

    context.process_manager().stop_instance(instance.id).await?;
    context.process_manager().delete_instance_data(instance.id).await?;

    Ok(DeleteInstanceDataResponse { success: true })
}
#[cfg(test)]
mod tests {
    use tari_ootle_wallet_sdk::Network;
    use tokio::sync::mpsc;

    use super::*;
    use crate::{
        config::{Config, ProcessesConfig, WebserverConfig},
        process_manager::{InstanceInfo, PortAllocator, ProcessManagerHandle, ProcessManagerRequest},
    };

    fn test_config() -> Config {
        Config {
            base_dir: PathBuf::from("data/swarm"),
            start_port: 12000,
            network: Network::LocalNet,
            settings: HashMap::new(),
            webserver: WebserverConfig::default(),
            processes: ProcessesConfig {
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

    fn fake_instance(id: InstanceId, instance_type: InstanceType, ports: &mut PortAllocator) -> InstanceInfo {
        InstanceInfo {
            id,
            name: format!("{instance_type}-{id}"),
            ports: ports.create(instance_type),
            base_path: PathBuf::from(format!("/tmp/inst-{id}")),
            stdout_log_path: PathBuf::from(format!("/tmp/inst-{id}/stdout.log")),
            stderr_log_path: PathBuf::from(format!("/tmp/inst-{id}/stderr.log")),
            instance_type,
            settings: HashMap::new(),
            is_running: false,
            is_config_dirty: false,
        }
    }

    #[tokio::test]
    async fn start_all_without_filter_skips_one_shot_instances() {
        let (tx, mut rx) = mpsc::channel::<ProcessManagerRequest>(16);
        let context = HandlerContext::new(test_config(), ProcessManagerHandle::new(tx));

        let mock_pm = tokio::spawn(async move {
            let mut ports = PortAllocator::new(12000, &[]);
            let instances = vec![
                fake_instance(0, InstanceType::TariWalletDaemonCreateKey, &mut ports),
                fake_instance(1, InstanceType::MinoTariNode, &mut ports),
                fake_instance(2, InstanceType::MinoTariMiner, &mut ports),
                fake_instance(3, InstanceType::TariWalletDaemon, &mut ports),
            ];
            let mut started_ids = Vec::new();
            while let Some(req) = rx.recv().await {
                match req {
                    ProcessManagerRequest::ListInstances { reply, .. } => {
                        drop(reply.send(Ok(instances.clone())));
                    },
                    ProcessManagerRequest::StartInstance { instance_id, reply } => {
                        started_ids.push(instance_id);
                        drop(reply.send(Ok(())));
                    },
                    _ => panic!("unexpected ProcessManagerRequest"),
                }
            }
            started_ids
        });

        let resp = start_all(&context, StartAllRequest { instance_type: None })
            .await
            .unwrap();
        drop(context);

        let started_ids = mock_pm.await.unwrap();
        assert_eq!(resp.num_instances, 2);
        assert_eq!(started_ids, vec![1, 3]);
    }
}
