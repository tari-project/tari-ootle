// Copyright 2025 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

use std::{fmt::Debug, sync::Arc};

use tari_ootle_wallet_sdk::storage::WalletStore;
use tari_ootle_walletd_client::types::AuthCredentials;
use webauthn_rs::Webauthn;

use crate::{
    handlers::{auth::Authenticator, helpers::unauthorized},
    services::{WebauthnService, WebauthnServiceError},
};

#[derive(Debug, Clone)]
pub struct WebAuthnAuth<TStore> {
    webauthn: Arc<Webauthn>,
    webauthn_service: WebauthnService<TStore>,
}

impl<TStore: WalletStore + Debug + Send + Sync> WebAuthnAuth<TStore> {
    pub fn new(webauthn: Webauthn, webauthn_service: WebauthnService<TStore>) -> Self {
        WebAuthnAuth {
            webauthn: Arc::new(webauthn),
            webauthn_service,
        }
    }

    pub fn webauthn(&self) -> &Webauthn {
        &self.webauthn
    }

    pub fn webauthn_service(&self) -> &WebauthnService<TStore> {
        &self.webauthn_service
    }
}

fn map_authentication_error(err: WebauthnServiceError) -> anyhow::Error {
    match err {
        WebauthnServiceError::SessionStore(_) |
        WebauthnServiceError::UnknownCredential |
        WebauthnServiceError::CounterNotAdvanced { .. } |
        WebauthnServiceError::NotEnrolled |
        WebauthnServiceError::Webauthn(_) => unauthorized(err),
        other => other.into(),
    }
}

impl<TStore: WalletStore + Debug + Send + Sync> Authenticator for WebAuthnAuth<TStore> {
    async fn authenticate(&self, credentials: &AuthCredentials) -> Result<(), anyhow::Error> {
        match credentials.as_webauthn() {
            Some(req) => {
                let credential = &req.credential;
                let auth_passkey = self
                    .webauthn_service
                    .take_auth_passkey(req.session_id.as_str())
                    .await
                    .map_err(map_authentication_error)?;
                let result = self
                    .webauthn
                    .finish_passkey_authentication(credential, &auth_passkey)
                    .map_err(|error| unauthorized(format!("Authentication failed: {error:?}")))?;
                self.webauthn_service
                    .record_authentication(&result)
                    .map_err(map_authentication_error)?;
                Ok(())
            },
            None => Err(unauthorized("No webauthn finish login request present in request!")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum_jrpc::error::{JsonRpcError, JsonRpcErrorReason};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use tari_ootle_wallet_storage_sqlite::SqliteWalletStore;
    use tari_ootle_walletd_client::types::WebauthnFinishAuthRequest;
    use url::Url;
    use uuid::Uuid;
    use webauthn_rs::{
        WebauthnBuilder,
        prelude::{Passkey, PublicKeyCredential},
    };

    use super::*;
    use crate::server::ApplicationErrorCode;

    fn enrolled_passkey() -> Passkey {
        let cred_id = URL_SAFE_NO_PAD.encode([7u8; 16]);
        let coord = URL_SAFE_NO_PAD.encode([7u8; 32]);
        serde_json::from_value(serde_json::json!({
            "cred": {
                "cred_id": cred_id,
                "cred": {
                    "type_": "ES256",
                    "key": {
                        "EC_EC2": {
                            "curve": "SECP256R1",
                            "x": coord,
                            "y": coord
                        }
                    }
                },
                "counter": 0,
                "transports": null,
                "user_verified": true,
                "backup_eligible": false,
                "backup_state": false,
                "registration_policy": "required",
                "extensions": {},
                "attestation": { "data": "None", "metadata": "None" },
                "attestation_format": "none"
            }
        }))
        .unwrap()
    }

    fn forged_assertion() -> PublicKeyCredential {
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

    fn assert_is_unauthorized(err: &anyhow::Error) {
        let jrpc = err
            .downcast_ref::<JsonRpcError>()
            .unwrap_or_else(|| panic!("expected JsonRpcError::Unauthorized, got: {err:?}"));
        assert!(matches!(
            jrpc.error_reason(),
            JsonRpcErrorReason::ApplicationError(code) if code == ApplicationErrorCode::Unauthorized as i32
        ));
    }

    #[tokio::test]
    async fn failed_authentication_consumes_challenge_and_returns_unauthorized() {
        let temp = tempfile::tempdir().unwrap();
        let store = SqliteWalletStore::try_open(temp.path().join("wallet.sqlite")).unwrap();
        store.run_migrations().unwrap();

        let webauthn = WebauthnBuilder::new("localhost", &Url::parse("http://localhost:5100").unwrap())
            .unwrap()
            .build()
            .unwrap();
        let service = WebauthnService::new(store, Duration::from_secs(60));
        let token = service.issue_setup_token();
        let (_, reg) = webauthn
            .start_passkey_registration(Uuid::new_v4(), "owner", "owner", None)
            .unwrap();
        let reg_session = service
            .start_registration("owner".to_string(), None, reg, false)
            .await
            .unwrap();
        service
            .finish_registration(reg_session, enrolled_passkey(), Some(token.as_str()))
            .await
            .unwrap();

        let auth = WebAuthnAuth::new(webauthn, service);

        // Missing WebAuthn credentials must fail with 401 Unauthorized rather than 500 GeneralError.
        let missing_err = auth.authenticate(&AuthCredentials::None).await.unwrap_err();
        assert_is_unauthorized(&missing_err);

        // Unknown session must also fail with 401 Unauthorized.
        let unknown_session_err = auth
            .authenticate(&AuthCredentials::WebAuthN(Box::new(WebauthnFinishAuthRequest {
                session_id: "unknown-session-id".to_string(),
                credential: forged_assertion(),
            })))
            .await
            .unwrap_err();
        assert_is_unauthorized(&unknown_session_err);

        // A failed assertion attempt must return 401 Unauthorized and consume the single-use challenge.
        let (_challenge, session_id) = auth
            .webauthn_service()
            .start_authentication(auth.webauthn())
            .await
            .unwrap();
        let bad_assertion_err = auth
            .authenticate(&AuthCredentials::WebAuthN(Box::new(WebauthnFinishAuthRequest {
                session_id: session_id.clone(),
                credential: forged_assertion(),
            })))
            .await
            .unwrap_err();
        assert_is_unauthorized(&bad_assertion_err);
        assert!(
            auth.webauthn_service().auth_passkey(&session_id).await.is_err(),
            "single-use WebAuthn authentication challenge must be consumed on first attempt"
        );
    }
}
