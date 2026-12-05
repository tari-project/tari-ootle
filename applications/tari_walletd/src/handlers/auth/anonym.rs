// Copyright 2025 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

use tari_ootle_walletd_client::types::AuthCredentials;

use crate::handlers::{auth::Authenticator, helpers::unauthorized};

#[derive(Debug, Clone, Copy)]
pub struct AnonymousAuth;

impl AnonymousAuth {
    pub fn new() -> Self {
        Self {}
    }
}

impl Authenticator for AnonymousAuth {
    async fn authenticate(&self, cred: &AuthCredentials) -> Result<(), anyhow::Error> {
        match cred {
            AuthCredentials::None => Ok(()),
            _ => Err(unauthorized("Invalid credentials for anonymous authentication!")),
        }
    }
}

#[cfg(test)]
mod tests {
    use axum_jrpc::error::{JsonRpcError, JsonRpcErrorReason};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use tari_ootle_walletd_client::types::WebauthnFinishAuthRequest;
    use webauthn_rs::prelude::PublicKeyCredential;

    use super::*;
    use crate::server::ApplicationErrorCode;

    fn dummy_public_key_credential() -> PublicKeyCredential {
        let cred_id = URL_SAFE_NO_PAD.encode([7u8; 16]);
        let client_data_json = serde_json::json!({
            "type": "webauthn.get",
            "challenge": cred_id,
            "origin": "http://localhost:5100",
        })
        .to_string();
        serde_json::from_value(serde_json::json!({
            "id": cred_id,
            "rawId": cred_id,
            "type": "public-key",
            "response": {
                "authenticatorData": URL_SAFE_NO_PAD.encode([7u8; 37]),
                "clientDataJSON": URL_SAFE_NO_PAD.encode(client_data_json),
                "signature": URL_SAFE_NO_PAD.encode([0x30, 0x45, 0x02, 0x21, 0x00, 0xf1])
            },
            "extensions": {}
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn anonymous_auth_rejects_non_empty_credentials_with_unauthorized() {
        let auth = AnonymousAuth::new();
        auth.authenticate(&AuthCredentials::None).await.unwrap();

        let err = auth
            .authenticate(&AuthCredentials::WebAuthN(Box::new(WebauthnFinishAuthRequest {
                session_id: "session".to_string(),
                credential: dummy_public_key_credential(),
            })))
            .await
            .unwrap_err();
        let jrpc = err
            .downcast_ref::<JsonRpcError>()
            .expect("must map to JsonRpcError::Unauthorized");
        assert!(matches!(
            jrpc.error_reason(),
            JsonRpcErrorReason::ApplicationError(code) if code == ApplicationErrorCode::Unauthorized as i32
        ));
    }
}
