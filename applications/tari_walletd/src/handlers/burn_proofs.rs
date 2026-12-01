//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use anyhow::anyhow;
use axum_extra::headers::authorization::Bearer;
use log::*;
use tari_ootle_walletd_client::{
    permissions::{Permission, ReadOnly},
    types::{
        BurnProofFileInfo,
        BurnProofsGetRequest,
        BurnProofsGetResponse,
        BurnProofsListRequest,
        BurnProofsListResponse,
    },
};
use tari_sidechain::CompleteClaimBurnProof;

use super::{
    context::HandlerContext,
    helpers::{complete_burn_proof_to_contents, validate_burn_proof_file_name},
};

const LOG_TARGET: &str = "tari::ootle::wallet_daemon::handlers::burn_proofs";

/// Extracts the public key prefix from a burn proof file name with format `{pubkey}-{commitment}.json`.
/// Returns `None` if the file name does not match this format.
fn extract_public_key_prefix(file_name: &str) -> Option<&str> {
    let stem = file_name.strip_suffix(".json")?;
    let (pk, _commitment) = stem.split_once('-')?;
    if pk.is_empty() {
        return None;
    }
    Some(pk)
}

pub async fn handle_list(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: BurnProofsListRequest,
) -> Result<BurnProofsListResponse, anyhow::Error> {
    context.authorize(token, &[Permission::BurnProofs(ReadOnly::Read)])?;
    let dir = context.config().get_burn_proof_dir(context.wallet_sdk().network());
    let proofs = list_burn_proofs_in_dir(&dir, req.filter_by_public_key.as_deref()).await;

    Ok(BurnProofsListResponse { proofs })
}

async fn list_burn_proofs_in_dir(dir: &std::path::Path, filter_by_public_key: Option<&str>) -> Vec<BurnProofFileInfo> {
    let mut read_dir = match tokio::fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Vec::new();
        },
        Err(e) => {
            warn!(target: LOG_TARGET, "Failed to read burn proofs directory {}: {}", dir.display(), e);
            return Vec::new();
        },
    };

    let mut proofs = Vec::new();
    loop {
        let entry = match read_dir.next_entry().await {
            Ok(Some(e)) => e,
            Ok(None) => break,
            Err(e) => {
                warn!(target: LOG_TARGET, "Failed to read directory entry: {}", e);
                continue;
            },
        };

        let is_file = entry.file_type().await.map(|ft| ft.is_file()).unwrap_or(false);
        let path = entry.path();
        if !is_file || path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        // Apply account public key filter if provided
        if let Some(filter_pk) = filter_by_public_key {
            // A file named `{pubkey}-{commitment}.json` must name the filter key; a parsed proof must be for it too.
            if let Some(file_pk) = extract_public_key_prefix(name) &&
                !file_pk.eq_ignore_ascii_case(filter_pk)
            {
                continue;
            }
        }

        // Read value from the proof file
        let value = match tokio::fs::read(&path).await {
            Ok(bytes) => match serde_json::from_slice::<CompleteClaimBurnProof>(&bytes) {
                Ok(proof) => {
                    if let Some(filter_pk) = filter_by_public_key &&
                        !proof
                            .claim_proof
                            .burn_public_key
                            .to_string()
                            .eq_ignore_ascii_case(filter_pk)
                    {
                        continue;
                    }
                    Some(proof.claim_proof.value)
                },
                Err(e) => {
                    warn!(target: LOG_TARGET, "Failed to parse burn proof {}: {}", path.display(), e);
                    if filter_by_public_key.is_some() {
                        continue;
                    }
                    None
                },
            },
            Err(e) => {
                warn!(target: LOG_TARGET, "Failed to read burn proof {}: {}", path.display(), e);
                if filter_by_public_key.is_some() {
                    continue;
                }
                None
            },
        };

        proofs.push(BurnProofFileInfo {
            file_name: name.to_string(),
            value,
        });
    }

    proofs.sort_by(|a, b| a.file_name.cmp(&b.file_name));

    proofs
}

pub async fn handle_get(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: BurnProofsGetRequest,
) -> Result<BurnProofsGetResponse, anyhow::Error> {
    context.authorize(token, &[Permission::BurnProofs(ReadOnly::Read)])?;
    let dir = context.config().get_burn_proof_dir(context.wallet_sdk().network());

    validate_burn_proof_file_name(&req.file_name)?;

    let path = dir.join(&req.file_name);
    let bytes = tokio::fs::read(&path).await.map_err(|e| {
        warn!(target: LOG_TARGET, "Failed to read burn proof file {}: {}", path.display(), e);
        anyhow!("Burn proof file not found: {}", req.file_name)
    })?;

    let complete_proof: CompleteClaimBurnProof = serde_json::from_slice(&bytes).map_err(|e| {
        warn!(target: LOG_TARGET, "Failed to parse burn proof file {}: {}", path.display(), e);
        anyhow!("Invalid burn proof file: {}", req.file_name)
    })?;

    let proof = complete_burn_proof_to_contents(complete_proof)?;

    Ok(BurnProofsGetResponse { proof })
}

#[cfg(test)]
mod tests {
    use super::{extract_public_key_prefix, list_burn_proofs_in_dir};

    #[test]
    fn extract_public_key_prefix_parses_hyphen_format() {
        assert_eq!(
            extract_public_key_prefix("0123456789abcdef-deadbeef.json"),
            Some("0123456789abcdef")
        );
        assert_eq!(extract_public_key_prefix("custom.json"), None);
        assert_eq!(extract_public_key_prefix("-deadbeef.json"), None);
    }

    #[tokio::test]
    async fn list_burn_proofs_skips_extensionless_and_non_json_files() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("README"), b"not a burn proof")
            .await
            .unwrap();
        tokio::fs::write(temp.path().join(".DS_Store"), b"\x00\x00\x00\x01Bud1")
            .await
            .unwrap();
        tokio::fs::write(temp.path().join("notes.txt"), b"also not json")
            .await
            .unwrap();

        let proofs = list_burn_proofs_in_dir(temp.path(), None).await;
        assert!(proofs.is_empty(), "expected non-json files to be ignored, got: {proofs:?}");
    }
}
