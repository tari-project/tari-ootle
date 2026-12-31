//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    net::SocketAddr,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum_extra::headers::authorization::Bearer;
use axum_jrpc::{
    JrpcResult,
    JsonRpcExtractor,
    JsonRpcResponse,
    error::{JsonRpcError, JsonRpcErrorReason},
};
use log::*;
use tari_ootle_walletd_client::{
    permissions::{Permission, Permissions},
    types::{WebRtcStartRequest, WebRtcStartResponse},
};

use super::{HandlerContext, auth::jwt::AuthError};
use crate::{server::ApplicationErrorCode, webrtc::webrtc_start_session};

const LOG_TARGET: &str = "tari::ootle::wallet_daemon::json_rpc";

pub fn handle_start(
    context: Arc<HandlerContext>,
    value: JsonRpcExtractor,
    token: Option<&Bearer>,
    addresses: (SocketAddr, SocketAddr),
) -> JrpcResult {
    let answer_id = value.get_answer_id();
    if !context.config().enable_webrtc {
        return Err(JsonRpcResponse::error(
            answer_id,
            JsonRpcError::new(
                JsonRpcErrorReason::ApplicationError(ApplicationErrorCode::InvalidRequest as i32),
                "WebRTC connections are disabled on this wallet daemon. Start it with --enable-webrtc (or set \
                 enable_webrtc = true) to let apps connect."
                    .to_string(),
                serde_json::Value::Null,
            ),
        ));
    }
    let identity = context
        .authorize_with_identity(token, &[Permission::Webrtc])
        .and_then(|identity| {
            if identity.delegated {
                Err(AuthError::UserAuthOnly)
            } else {
                Ok(identity)
            }
        })
        .map_err(|e| {
            JsonRpcResponse::error(
                answer_id.clone(),
                JsonRpcError::new(
                    JsonRpcErrorReason::ApplicationError(ApplicationErrorCode::Unauthorized as i32),
                    format!("Not authorized: {e}"),
                    serde_json::Value::Null,
                ),
            )
        })?;
    let webrtc_start_request = value.parse_params::<WebRtcStartRequest>()?;
    let permissions_token =
        issue_delegated_permissions_token(&context, &answer_id, &identity, webrtc_start_request.permissions)?;
    tokio::spawn(async move {
        let (preferred_address, signaling_server_address) = addresses;
        if let Err(err) = webrtc_start_session(
            webrtc_start_request.signaling_server_token,
            permissions_token,
            preferred_address,
            signaling_server_address,
            context.shutdown_signal().clone(),
        )
        .await
        {
            error!(target: LOG_TARGET, "Error starting webrtc session: {}", err);
        }
    });
    Ok(JsonRpcResponse::success(answer_id, WebRtcStartResponse {}))
}

fn issue_delegated_permissions_token(
    context: &HandlerContext,
    answer_id: &axum_jrpc::Id,
    identity: &super::context::AuthIdentity,
    raw_permissions: serde_json::Value,
) -> Result<tari_ootle_walletd_client::types::EncodedJwtString, JsonRpcResponse> {
    let requested_permissions = serde_json::from_value::<Permissions>(raw_permissions).map_err(|e| {
        JsonRpcResponse::error(
            answer_id.clone(),
            JsonRpcError::new(
                JsonRpcErrorReason::InvalidRequest,
                e.to_string(),
                serde_json::Value::Null,
            ),
        )
    })?;
    // The session token must never carry more than the caller's own grant, so drop anything
    // requested that the caller isn't already authorised for instead of trusting it verbatim.
    let permissions: Permissions = requested_permissions
        .into_vec()
        .into_iter()
        .filter(|p| identity.permissions.satisfies(p))
        .collect();
    if permissions.is_empty() {
        return Err(JsonRpcResponse::error(
            answer_id.clone(),
            JsonRpcError::new(
                JsonRpcErrorReason::InvalidParams,
                "WebRTC session must grant at least one permission held by the caller".to_string(),
                serde_json::Value::Null,
            ),
        ));
    }
    let jwt = context.jwt_api();
    let mut claim = jwt.generate_auth_claims(permissions).map_err(|e| {
        JsonRpcResponse::error(
            answer_id.clone(),
            JsonRpcError::new(
                JsonRpcErrorReason::InternalError,
                e.to_string(),
                serde_json::Value::Null,
            ),
        )
    })?;
    if let Some(caller_exp) = identity.expires_at {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| {
                JsonRpcResponse::error(
                    answer_id.clone(),
                    JsonRpcError::new(
                        JsonRpcErrorReason::InternalError,
                        e.to_string(),
                        serde_json::Value::Null,
                    ),
                )
            })?
            .as_secs();
        if caller_exp <= now_secs {
            return Err(JsonRpcResponse::error(
                answer_id.clone(),
                JsonRpcError::new(
                    JsonRpcErrorReason::ApplicationError(ApplicationErrorCode::Unauthorized as i32),
                    format!("Not authorized: {}", AuthError::AccessDeniedExpiredToken),
                    serde_json::Value::Null,
                ),
            ));
        }
        claim.exp = claim.exp.min(caller_exp);
    }
    claim.delegated = true;
    claim.delegation_id = Some(rand::random());
    jwt.grant(&claim).map_err(|e| {
        JsonRpcResponse::error(
            answer_id.clone(),
            JsonRpcError::new(
                JsonRpcErrorReason::InternalError,
                e.to_string(),
                serde_json::Value::Null,
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use axum_jrpc::Id;

    use super::*;
    use crate::handlers::test_support::TestDaemon;

    #[tokio::test]
    async fn webrtc_start_is_refused_unless_enabled() {
        let daemon = TestDaemon::start().await;
        assert!(!daemon.context.config().enable_webrtc);
        let api_key = daemon.api_key("dapp-bridge", "admin");

        let request = JsonRpcExtractor {
            parsed: serde_json::json!({ "signaling_server_token": "token", "permissions": ["Admin"] }),
            method: "webrtc.start".to_string(),
            id: Id::Num(1),
        };
        let addresses = ("127.0.0.1:1".parse().unwrap(), "127.0.0.1:2".parse().unwrap());
        let response = handle_start(Arc::new(daemon.context.clone()), request, Some(&api_key), addresses).unwrap_err();

        let body = serde_json::to_string(&response).unwrap();
        assert!(body.contains("WebRTC connections are disabled"), "{body}");
    }

    #[tokio::test]
    async fn webrtc_start_rejects_delegated_tokens() {
        let daemon = TestDaemon::start().await;
        let mut config = daemon.context.config().clone();
        config.enable_webrtc = true;
        let store = daemon.context.wallet_sdk().store().clone();
        let context = Arc::new(HandlerContext::new(
            daemon.context.wallet_sdk().clone(),
            daemon.context.notifier().clone(),
            daemon.context.transaction_service().clone(),
            daemon.context.account_monitor().clone(),
            config.clone(),
            crate::handlers::auth::create_authenticator(&config, store).unwrap(),
            "test jwt secret".parse().unwrap(),
            daemon.context.shutdown_signal().clone(),
        ));

        for scope in ["admin", "webrtc"] {
            let delegated = daemon.delegated_session(scope);
            let request = JsonRpcExtractor {
                parsed: serde_json::json!({ "signaling_server_token": "token", "permissions": ["webrtc"] }),
                method: "webrtc.start".to_string(),
                id: Id::Num(1),
            };
            let addresses = ("127.0.0.1:1".parse().unwrap(), "127.0.0.1:2".parse().unwrap());
            let response = handle_start(context.clone(), request, Some(&delegated), addresses).unwrap_err();
            let body = serde_json::to_string(&response).unwrap();
            assert!(
                body.contains("requires an interactive user session"),
                "delegated token with scope '{scope}' must be rejected: {body}"
            );
        }
    }

    fn webrtc_enabled_context(daemon: &TestDaemon) -> Arc<HandlerContext> {
        let mut config = daemon.context.config().clone();
        config.enable_webrtc = true;
        config.jwt_expiry = std::time::Duration::from_secs(3600);
        let store = daemon.context.wallet_sdk().store().clone();
        Arc::new(HandlerContext::new(
            daemon.context.wallet_sdk().clone(),
            daemon.context.notifier().clone(),
            daemon.context.transaction_service().clone(),
            daemon.context.account_monitor().clone(),
            config.clone(),
            crate::handlers::auth::create_authenticator(&config, store).unwrap(),
            "test jwt secret".parse().unwrap(),
            daemon.context.shutdown_signal().clone(),
        ))
    }

    #[tokio::test]
    async fn webrtc_start_rejects_empty_grants_and_expired_caller_jwt() {
        use axum_extra::headers::Authorization;
        use serde_json::json;
        use tari_ootle_walletd_client::permissions::{Claims, Crud};

        let daemon = TestDaemon::start().await;
        let context = webrtc_enabled_context(&daemon);
        let api_key = daemon.api_key("scoped-bridge", "webrtc,accounts:read");
        let dummy_addrs = ("127.0.0.1:1".parse().unwrap(), "127.0.0.1:2".parse().unwrap());

        for bad_perms in [
            json!([]),
            serde_json::to_value(vec![Permission::Transactions(Crud::Create)]).unwrap(),
        ] {
            let req = JsonRpcExtractor {
                parsed: json!({ "signaling_server_token": "tok", "permissions": bad_perms }),
                method: "webrtc.start".to_string(),
                id: Id::Num(1),
            };
            let err = handle_start(context.clone(), req, Some(&api_key), dummy_addrs).unwrap_err();
            let body = serde_json::to_string(&err).unwrap();
            assert!(
                body.contains("-32602"),
                "expected InvalidParams (-32602) on empty effective grant, got: {body}"
            );
        }

        // A caller JWT already past its `exp` (even within jsonwebtoken's clock-skew leeway) must not mint a session.
        let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let read_accounts_json = serde_json::to_value(vec![Permission::Accounts(Crud::Read, None)]).unwrap();
        let past_claims = Claims {
            permissions: ["webrtc".parse().unwrap(), "accounts:read".parse().unwrap()]
                .into_iter()
                .collect(),
            exp: now_secs.saturating_sub(5),
            delegated: false,
            delegation_id: None,
        };
        let past_jwt = Authorization::<Bearer>::bearer(context.jwt_api().grant(&past_claims).unwrap().as_str())
            .unwrap()
            .0;
        let past_req = JsonRpcExtractor {
            parsed: json!({ "signaling_server_token": "tok", "permissions": read_accounts_json }),
            method: "webrtc.start".to_string(),
            id: Id::Num(2),
        };
        let past_err = handle_start(context, past_req, Some(&past_jwt), dummy_addrs).unwrap_err();
        let past_body = serde_json::to_string(&past_err).unwrap();
        assert!(
            past_body.contains("401"),
            "expected 401 Unauthorized for past-exp caller JWT, got: {past_body}"
        );
    }

    #[tokio::test]
    async fn webrtc_start_caps_delegated_jwt_expiry_to_caller_credential() {
        use axum_extra::headers::Authorization;
        use tari_ootle_walletd_client::{
            permissions::{Claims, Crud},
            types::AuthCreateApiKeyRequest,
        };

        use crate::handlers::auth::api_keys;

        let daemon = TestDaemon::start().await;
        let context = webrtc_enabled_context(&daemon);
        let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let caller_exp = i64::try_from(now_secs + 25).unwrap();
        let created_key = api_keys::handle_create_api_key(&context, Some(&daemon.session), AuthCreateApiKeyRequest {
            name: "short-lived-bridge".to_string(),
            permissions: vec!["webrtc".to_string(), "accounts:read".to_string()],
            expires_at: Some(caller_exp),
            confirm_admin: false,
        })
        .await
        .unwrap();
        let short_lived_api_key = Authorization::<Bearer>::bearer(created_key.api_key.as_str()).unwrap().0;
        let read_accounts_json = serde_json::to_value(vec![Permission::Accounts(Crud::Read, None)]).unwrap();

        let api_key_identity = context
            .authorize_with_identity(Some(&short_lived_api_key), &[Permission::Webrtc])
            .unwrap();
        let minted_from_api_key =
            issue_delegated_permissions_token(&context, &Id::Num(3), &api_key_identity, read_accounts_json.clone())
                .unwrap();
        let api_key_delegated_bearer = Authorization::<Bearer>::bearer(minted_from_api_key.as_str()).unwrap().0;
        let api_key_delegated_claims = context
            .jwt_api()
            .check_auth_claims(Some(&api_key_delegated_bearer))
            .unwrap();
        assert!(api_key_delegated_claims.delegated);
        assert_eq!(api_key_delegated_claims.exp, u64::try_from(caller_exp).unwrap());

        let short_jwt_exp = now_secs + 20;
        let short_jwt_claims = Claims {
            permissions: ["webrtc".parse().unwrap(), "accounts:read".parse().unwrap()]
                .into_iter()
                .collect(),
            exp: short_jwt_exp,
            delegated: false,
            delegation_id: None,
        };
        let short_jwt_bearer =
            Authorization::<Bearer>::bearer(context.jwt_api().grant(&short_jwt_claims).unwrap().as_str())
                .unwrap()
                .0;
        let jwt_identity = context
            .authorize_with_identity(Some(&short_jwt_bearer), &[Permission::Webrtc])
            .unwrap();
        let minted_from_jwt =
            issue_delegated_permissions_token(&context, &Id::Num(4), &jwt_identity, read_accounts_json).unwrap();
        let jwt_delegated_bearer = Authorization::<Bearer>::bearer(minted_from_jwt.as_str()).unwrap().0;
        let jwt_delegated_claims = context
            .jwt_api()
            .check_auth_claims(Some(&jwt_delegated_bearer))
            .unwrap();
        assert!(jwt_delegated_claims.delegated);
        assert_eq!(jwt_delegated_claims.exp, short_jwt_exp);
    }
}
