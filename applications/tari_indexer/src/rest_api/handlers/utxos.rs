//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::collections::HashSet;

use axum::{
    Extension,
    Json,
    http::{
        HeaderValue,
        header::{self, HeaderMap},
    },
    response::{IntoResponse, Response},
};
use log::*;
use tari_indexer_client::types::{GetUtxoUpdatesRequest, GetUtxosRequest, GetUtxosResponse};
use tari_ootle_common_types::NumPreshards;

use crate::rest_api::{
    context::HandlerContext,
    error::ErrorResponse,
    handlers::HandlerResult,
    streaming::{UtxoUpdateStream, disable_proxy_buffering, encoding},
};

const LOG_TARGET: &str = "tari::ootle::indexer::rest_api::handlers::utxos";

/// The most unspent UTXOs one `/utxos/fetch` response returns. Any number of UTXOs may share a tag and nonce pair, so
/// a request for at most 1000 pairs may match more.
const MAX_FETCHED_UTXOS: u32 = 1000;

#[utoipa::path(post, path = "/utxos/stream", description = "Streams UTXO updates",
    request_body = GetUtxoUpdatesRequest,
    responses(
        (status = 200, description = "Stream of UTXO updates"),
        (status = BAD_REQUEST, description = "Invalid request parameters", body = ErrorResponse),
        (status = INTERNAL_SERVER_ERROR, description = "Failed to start UTXO update stream", body = ErrorResponse),
    )
)]
pub async fn stream_utxo_updates(
    headers: HeaderMap,
    Extension(context): Extension<HandlerContext>,
    Json(req): Json<GetUtxoUpdatesRequest>,
) -> HandlerResult<Response> {
    if req.per_shard_limit > 1000 {
        return Err(ErrorResponse::bad_request(
            "per_shard_limit cannot be greater than 1000",
        ));
    }

    // A shard's updates are served in whole state versions, so a limit of zero would still return
    // one version rather than the empty response it asks for.
    if req.per_shard_limit == 0 {
        return Err(ErrorResponse::bad_request("per_shard_limit must be greater than 0"));
    }

    if req.shard_state_versions.len() > NumPreshards::MAX_SHARD.as_u32() as usize {
        return Err(ErrorResponse::bad_request(format!(
            "shard_state_versions cannot contain more than {} entries",
            NumPreshards::MAX_SHARD.as_u32()
        )));
    }

    if req
        .shard_state_versions
        .iter()
        .any(|(shard, _)| shard.is_global() || *shard > NumPreshards::MAX_SHARD)
    {
        return Err(ErrorResponse::bad_request(format!(
            "shard_state_versions contains invalid shard. Cannot query UTXOs in global shard or greater than max \
             shard {} exceeded",
            NumPreshards::MAX_SHARD.as_u32()
        )));
    }

    debug!(
        target: LOG_TARGET,
        "Starting UTXO update stream for {} shard(s)",
        req.shard_state_versions.len()
    );

    let accept_header = headers.get("accept").and_then(|v| v.to_str().ok());
    let encoder = match accept_header {
        Some(mime) => encoding::from_media_type(mime).ok_or_else(|| {
            ErrorResponse::bad_request(format!(
                "Unsupported Accept header '{}', supported types are 'application/x-protobuf', 'application/x-ndjson' \
                 and 'application/json'",
                mime
            ))
        })?,
        None => encoding::MimeTypeEncoder::protobuf(),
    };

    // Check for duplicate shards
    let mut seen = HashSet::new();
    for (shard, _) in &req.shard_state_versions {
        if !seen.insert(shard) {
            return Err(ErrorResponse::bad_request(format!(
                "Duplicate shard {} in shard_state_versions",
                shard.as_u32()
            )));
        }
    }

    let stream = UtxoUpdateStream::new(context.read_only_store().clone(), req, encoder);
    let mut response = stream.into_response();
    // The body encoding is negotiated from `Accept`, so a cache keyed on the URL alone would serve
    // protobuf bytes to a client that asked for JSON.
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("accept"));
    disable_proxy_buffering(response.headers_mut());
    Ok(response)
}

#[utoipa::path(
    post,
    path = "/utxos/fetch",
    description = "Gets full UTXO data for a list of tag and nonce pairs, and which of the pairs are spent or burnt",
    request_body = GetUtxosRequest,
    responses(
        (status = 200, description = "UTXO details", body = GetUtxosResponse),
        (status = BAD_REQUEST, description = "Too many UTXOs requested or invalid parameters", body = ErrorResponse),
        (status = INTERNAL_SERVER_ERROR, description = "Failed to fetch UTXOs", body = ErrorResponse),
    )
)]
pub async fn fetch_utxos(
    Extension(context): Extension<HandlerContext>,
    Json(req): Json<GetUtxosRequest>,
) -> HandlerResult<Json<GetUtxosResponse>> {
    validate_fetch_utxos_request(&req)?;
    let fetched = context
        .substate_manager()
        .fetch_utxos(
            &req.resource_address,
            &req.tag_and_nonce_pairs,
            &req.unspent_at,
            req.cursor,
            MAX_FETCHED_UTXOS,
        )
        .await
        .map_err(ErrorResponse::anyhow)?;

    Ok(Json(GetUtxosResponse {
        utxos: fetched.utxos,
        spent: fetched.spent,
        next_cursor: fetched.next_cursor,
    }))
}

fn validate_fetch_utxos_request(req: &GetUtxosRequest) -> Result<(), ErrorResponse> {
    if req.tag_and_nonce_pairs.len() > 1000 {
        return Err(ErrorResponse::bad_request("cannot query more than 1000 UTXOs"));
    }
    if !req.unspent_at.is_empty() && req.unspent_at.len() != req.tag_and_nonce_pairs.len() {
        return Err(ErrorResponse::bad_request(
            "unspent_at must be empty or hold one entry for each tag and nonce pair",
        ));
    }
    if req
        .unspent_at
        .iter()
        .flatten()
        .any(|(shard, _)| shard.is_global() || *shard > NumPreshards::MAX_SHARD)
    {
        return Err(ErrorResponse::bad_request(format!(
            "unspent_at contains invalid shard. Cannot query UTXOs in global shard or greater than max shard {} \
             exceeded",
            NumPreshards::MAX_SHARD.as_u32()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tari_ootle_common_types::{StateVersion, shard::Shard};
    use tari_template_lib_types::{
        ObjectKey,
        ResourceAddress,
        crypto::{RistrettoPublicKeyBytes, UtxoTag},
    };

    use super::*;

    #[test]
    fn fetch_utxos_rejects_global_or_out_of_range_shards_in_unspent_at() {
        let pair = (UtxoTag::new(1), RistrettoPublicKeyBytes::zero());
        let resource_address = ResourceAddress::new(ObjectKey::from_array([1; ObjectKey::LENGTH]));
        for invalid_shard in [Shard::global(), Shard::from(NumPreshards::MAX_SHARD.as_u32() + 1)] {
            let req = GetUtxosRequest {
                tag_and_nonce_pairs: vec![pair],
                resource_address,
                unspent_at: vec![Some((invalid_shard, StateVersion::new(1)))],
                cursor: None,
            };
            let err = validate_fetch_utxos_request(&req).unwrap_err();
            assert_eq!(
                err.status,
                axum::http::StatusCode::BAD_REQUEST,
                "invalid shard {invalid_shard} must be rejected"
            );
        }
    }
}
