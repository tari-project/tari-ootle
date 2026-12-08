//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Create / approve / reject for signing requests.
//!
//! A requester asks this wallet to co-sign a transaction that another party
//! seals, for example a council member's signature on a governance
//! transaction. A person approves the request in an interactive wallet
//! session, walletd signs, and the requester fetches the
//! [`TransactionSignature`](tari_ootle_transaction::TransactionSignature) to
//! assemble and submit itself.
//!
//! Approval and rejection require an interactive session: an API key is
//! refused even when it holds `signing_requests:approve`. A credential handed
//! to a tool can request signatures; only a person releases one.
//!
//! That guarantee rests on the daemon's authentication: with
//! `authentication = None`, any caller can open an admin session.

use std::time::Duration;

use axum_extra::headers::authorization::Bearer;
use log::*;
use ootle_byte_type::ToByteType;
use tari_ootle_common_types::optional::IsNotFoundError;
use tari_ootle_transaction::{AuthorizationContext, TransactionSignature};
use tari_ootle_wallet_sdk::{
    models::{
        KeyBranch,
        KeyId,
        NewSigningRequest,
        SigningRequestEffectiveStatus,
        SigningRequestId,
        SigningRequestModel,
        SigningRequester,
    },
    storage::{
        ReadableWalletStore,
        WalletStorageError,
        WalletStoreReader,
        WalletStoreWriter,
        WriteableWalletStore,
    },
};
use tari_ootle_walletd_client::{
    permissions::{Permission, TxRequestAction},
    types::{
        SigningRequestCreateRequest,
        SigningRequestCreateResponse,
        SigningRequestDecisionRequest,
        SigningRequestDecisionResponse,
        SigningRequestGetRequest,
        SigningRequestGetResponse,
        SigningRequestInfo,
        SigningRequestListRequest,
        SigningRequestListResponse,
    },
};

use super::context::{AuthIdentity, HandlerContext};
use crate::handlers::{
    component_rules_changes::component_rules_changes,
    component_upgrades::component_upgrades,
    helpers,
    helpers::{OrJrpcNotFound, invalid_params, invalid_request, not_found, validate_transaction_for_approval},
    transaction::validate_epoch_bounds,
};

const LOG_TARGET: &str = "tari::ootle::wallet_daemon::handlers::signing_requests";

/// Upper bound on a caller-supplied approval window. Co-signers of a council
/// transaction may take days to respond, and a transaction is valid for at
/// most ~30 days of epochs, so a longer window could only outlive the
/// transaction it signs.
const MAX_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Upper bound on the requester's memo, in characters.
const MAX_MEMO_CHARS: usize = 280;

/// Upper bound on requests awaiting a decision. Expired requests are deleted
/// when a new one is created, so this bounds the table along with the decided
/// requests, which only a person creates.
const MAX_PENDING: u64 = 256;

pub async fn handle_create(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: SigningRequestCreateRequest,
) -> Result<SigningRequestCreateResponse, anyhow::Error> {
    let auth = context.authorize_with_identity(token, &[Permission::SigningRequests(TxRequestAction::Create)])?;
    let sdk = context.wallet_sdk();

    let ttl = validate_create_request(context, &req)?;
    let transaction = req.transaction;

    let signer_public_key = match sdk.key_manager_api().get_public_key(req.key_id) {
        Ok(key) => key.public_key.to_byte_type(),
        Err(e) if e.is_not_found_error() => {
            return Err(invalid_params(
                "key_id",
                Some(format!("this wallet has no key {}", req.key_id)),
            ));
        },
        Err(e) => return Err(e.into()),
    };
    if !req.authorizers.contains(&signer_public_key) {
        return Err(invalid_params(
            "authorizers",
            Some(format!(
                "must include {signer_public_key}, the public key of key {}: the signature commits to the set it is \
                 one of",
                req.key_id
            )),
        ));
    }

    let current_epoch = context.current_epoch().await?;
    if transaction.max_epoch() < current_epoch {
        return Err(invalid_params(
            "transaction.max_epoch",
            Some(format!(
                "the transaction expired at epoch {}; the current epoch is {current_epoch}",
                transaction.max_epoch()
            )),
        ));
    }

    let message_hash = TransactionSignature::create_message(
        AuthorizationContext::new(&req.seal_public_key, &req.authorizers),
        transaction.body(),
    );
    let requester = requester_of(auth);

    let model = sdk.store().with_write_tx(|tx| {
        tx.signing_requests_delete_expired()?;
        if tx.signing_requests_count_pending()? >= MAX_PENDING {
            return Err(invalid_request(format!(
                "{MAX_PENDING} signing requests are already awaiting a decision; approve or reject some first"
            )));
        }
        let model = tx.signing_request_insert(NewSigningRequest {
            unsigned_transaction: &transaction,
            seal_public_key: &req.seal_public_key,
            authorizers: &req.authorizers,
            key_id: req.key_id,
            signer_public_key: &signer_public_key,
            message_hash: message_hash.as_bytes(),
            memo: &req.memo,
            requester: &requester,
            ttl,
        })?;
        Ok::<_, anyhow::Error>(model)
    })?;

    info!(
        target: LOG_TARGET,
        "Signing request {} created by {} for key {} (message {}, expires {})",
        model.id,
        model.requester,
        model.key_id,
        fingerprint(&model.message_hash),
        model.expires_at,
    );

    Ok(SigningRequestCreateResponse {
        request_id: model.id,
        message_hash: model.message_hash,
        expires_at: model.expires_at.assume_utc().unix_timestamp(),
    })
}

/// Checks a create request needs no I/O for, returning its approval window.
fn validate_create_request(
    context: &HandlerContext,
    req: &SigningRequestCreateRequest,
) -> Result<Duration, anyhow::Error> {
    validate_transaction_for_approval(context.config().network, &req.transaction)?;
    validate_epoch_bounds(&req.transaction)?;

    if req.memo.chars().count() > MAX_MEMO_CHARS {
        return Err(invalid_params(
            "memo",
            Some(format!("must be at most {MAX_MEMO_CHARS} characters")),
        ));
    }

    let ttl = req
        .ttl_secs
        .map(Duration::from_secs)
        .unwrap_or(context.config().signing_request_ttl);
    if ttl > MAX_TTL {
        return Err(invalid_params(
            "ttl_secs",
            Some(format!("must be at most {} seconds", MAX_TTL.as_secs())),
        ));
    }

    if !is_signing_key(context, &req.key_id)? {
        return Err(invalid_params(
            "key_id",
            Some(format!(
                "{} is not a signing key: only account, transaction and imported keys sign transactions",
                req.key_id
            )),
        ));
    }

    Ok(ttl)
}

pub async fn handle_get(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: SigningRequestGetRequest,
) -> Result<SigningRequestGetResponse, anyhow::Error> {
    context.authorize(token, &[Permission::SigningRequests(TxRequestAction::Read)])?;

    let model = context
        .wallet_sdk()
        .store()
        .with_read_tx(|tx| tx.signing_request_get(req.request_id))
        .or_jrpc_not_found()?;

    Ok(SigningRequestGetResponse {
        request: to_info(model),
    })
}

pub async fn handle_list(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: SigningRequestListRequest,
) -> Result<SigningRequestListResponse, anyhow::Error> {
    context.authorize(token, &[Permission::SigningRequests(TxRequestAction::Read)])?;

    let models = context
        .wallet_sdk()
        .store()
        .with_read_tx(|tx| tx.signing_requests_list())?;

    let requests = models
        .into_iter()
        .map(to_info)
        // Expiry is derived, so it cannot be filtered in SQL.
        .filter(|info| req.status.is_none_or(|s| s == info.status))
        .collect();

    Ok(SigningRequestListResponse { requests })
}

pub async fn handle_approve(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: SigningRequestDecisionRequest,
) -> Result<SigningRequestDecisionResponse, anyhow::Error> {
    context.authorize_user_only(token, &[Permission::SigningRequests(TxRequestAction::Approve)])?;
    let sdk = context.wallet_sdk();

    let request = get_pending(context, req.request_id)?;

    if let Err(e) = request.unsigned_transaction.schema().ensure_current() {
        return Err(invalid_request(format!(
            "Signing request {} cannot be approved: {e}; reject it and ask for a new one",
            req.request_id
        )));
    }

    // The approver was shown `message_hash`; sign only if the stored request
    // still produces exactly that message.
    let context = AuthorizationContext::new(&request.seal_public_key, &request.authorizers);
    let message = TransactionSignature::create_message(context, request.unsigned_transaction.body());
    if *message.as_bytes() != request.message_hash {
        return Err(invalid_request(format!(
            "Signing request {} no longer produces the message it was created with; reject it and ask for a new one",
            req.request_id
        )));
    }

    let signature = sdk
        .signer_api()
        .with_context(context)
        .generate_signature(request.key_id, &request.unsigned_transaction)?;
    if *signature.public_key() != request.signer_public_key {
        return Err(invalid_request(format!(
            "Key {} now resolves to a different public key than signing request {} was created for",
            request.key_id, req.request_id
        )));
    }

    let model = sdk
        .store()
        .with_write_tx(|tx| tx.signing_request_mark_signed(req.request_id, &signature))
        .map_err(map_decision_storage_error)?;

    info!(
        target: LOG_TARGET,
        "Signing request {} approved: signed message {} with key {}",
        req.request_id,
        fingerprint(&model.message_hash),
        model.key_id,
    );

    Ok(SigningRequestDecisionResponse {
        request_id: model.id,
        status: model.effective_status_now(),
        signature: model.signature,
    })
}

pub async fn handle_reject(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: SigningRequestDecisionRequest,
) -> Result<SigningRequestDecisionResponse, anyhow::Error> {
    context.authorize_user_only(token, &[Permission::SigningRequests(TxRequestAction::Approve)])?;

    let model = context
        .wallet_sdk()
        .store()
        .with_write_tx(|tx| tx.signing_request_reject(req.request_id))
        .map_err(map_decision_storage_error)?;

    info!(target: LOG_TARGET, "Signing request {} rejected", req.request_id);

    Ok(SigningRequestDecisionResponse {
        request_id: model.id,
        status: model.effective_status_now(),
        signature: None,
    })
}

fn map_decision_storage_error(err: WalletStorageError) -> anyhow::Error {
    match err {
        WalletStorageError::NotFound { .. } => not_found(err),
        WalletStorageError::UnexpectedState { .. } => invalid_request(err),
        other => other.into(),
    }
}

/// Loads a request that is still awaiting a decision, or explains why it is
/// not. The storage write re-checks the same conditions atomically.
fn get_pending(context: &HandlerContext, request_id: SigningRequestId) -> Result<SigningRequestModel, anyhow::Error> {
    let model = context
        .wallet_sdk()
        .store()
        .with_read_tx(|tx| tx.signing_request_get(request_id))
        .or_jrpc_not_found()?;

    match model.effective_status_now() {
        SigningRequestEffectiveStatus::Pending => Ok(model),
        SigningRequestEffectiveStatus::Expired => Err(invalid_request(format!(
            "Signing request {request_id} expired at {} without a decision",
            model.expires_at
        ))),
        status => Err(invalid_request(format!(
            "Signing request {request_id} was already decided: {status:?}"
        ))),
    }
}

fn requester_of(auth: AuthIdentity) -> SigningRequester {
    auth.signing_requester()
}

/// Keys a signing request may name. A nonce key signs only as the throw-away
/// authorizer of a stealth statement's revealed funds, in a transaction walletd
/// seals itself, so a co-signature for another party never needs one.
fn is_signing_key(context: &HandlerContext, key_id: &KeyId) -> Result<bool, anyhow::Error> {
    let is_signing_key = helpers::is_signing_key(context.wallet_sdk(), "key_id", key_id)?;
    Ok(is_signing_key && key_id.derived_branch() != Some(KeyBranch::Nonce))
}

/// The first 8 bytes of the authorization message, as shown to the approver.
fn fingerprint(message_hash: &[u8; 64]) -> String {
    hex::encode(&message_hash[..8])
}

fn to_info(model: SigningRequestModel) -> SigningRequestInfo {
    let component_upgrades = component_upgrades(
        model.unsigned_transaction.fee_instructions(),
        model.unsigned_transaction.instructions(),
    );
    let component_rules_changes = component_rules_changes(
        model.unsigned_transaction.fee_instructions(),
        model.unsigned_transaction.instructions(),
    );
    SigningRequestInfo {
        request_id: model.id,
        status: model.effective_status_now(),
        transaction: model.unsigned_transaction,
        component_upgrades,
        component_rules_changes,
        seal_public_key: model.seal_public_key,
        authorizers: model.authorizers,
        key_id: model.key_id,
        signer_public_key: model.signer_public_key,
        message_hash: model.message_hash,
        memo: model.memo,
        requester: model.requester,
        signature: model.signature,
        expires_at: model.expires_at.assume_utc().unix_timestamp(),
        decided_at: model.decided_at.map(|t| t.assume_utc().unix_timestamp()),
        created_at: model.created_at.assume_utc().unix_timestamp(),
    }
}

#[cfg(test)]
mod tests {
    use axum_jrpc::error::{JsonRpcError, JsonRpcErrorReason};
    use tari_ootle_address::Network;
    use tari_ootle_common_types::Epoch;
    use tari_ootle_transaction::{AuthorizerSet, Transaction, UnsignedTransaction};
    use tari_ootle_wallet_sdk::models::{KeyBranch, KeyId, SigningRequestStatus};
    use tari_template_lib_types::crypto::RistrettoPublicKeyBytes;

    use super::*;
    use crate::{handlers::test_support::TestDaemon, server::ApplicationErrorCode};

    struct SigningTest {
        daemon: TestDaemon,
        context: HandlerContext,
        /// An interactive session holding `admin`.
        session: Bearer,
        /// An API key holding every signing-request permission.
        api_key: Bearer,
    }

    fn signer_key() -> KeyId {
        KeyId::derived(KeyBranch::Account, 0)
    }

    fn seal_public_key() -> RistrettoPublicKeyBytes {
        RistrettoPublicKeyBytes::from_bytes(&[0x5e; 32]).unwrap()
    }

    fn transaction() -> UnsignedTransaction {
        UnsignedTransaction::new(Network::LocalNet.as_byte(), Epoch(100))
    }

    /// A co-signer other than this wallet.
    fn other_authorizer() -> RistrettoPublicKeyBytes {
        RistrettoPublicKeyBytes::from_bytes(&[0x77; 32]).unwrap()
    }

    fn authorizers(test: &SigningTest) -> AuthorizerSet {
        let signer_public_key = test
            .context
            .wallet_sdk()
            .key_manager_api()
            .get_public_key(signer_key())
            .unwrap()
            .public_key
            .to_byte_type();
        [signer_public_key, other_authorizer()].into_iter().collect()
    }

    async fn setup() -> SigningTest {
        let daemon = TestDaemon::start().await;
        let api_key = daemon.api_key("governance-signer", "signing_requests:create,signing_requests:approve");
        SigningTest {
            context: daemon.context.clone(),
            session: daemon.session.clone(),
            api_key,
            daemon,
        }
    }

    /// Stores a pending request the way `handle_create` would, skipping its
    /// network-dependent epoch check.
    fn insert_request(test: &SigningTest) -> SigningRequestId {
        insert_request_for(test, transaction())
    }

    fn insert_request_for(test: &SigningTest, transaction: UnsignedTransaction) -> SigningRequestId {
        let sdk = test.context.wallet_sdk();
        let signer_public_key = sdk
            .key_manager_api()
            .get_public_key(signer_key())
            .unwrap()
            .public_key
            .to_byte_type();
        let authorizers = authorizers(test);
        let message_hash = TransactionSignature::create_message(
            AuthorizationContext::new(&seal_public_key(), &authorizers),
            transaction.body(),
        );
        sdk.store()
            .with_write_tx(|tx| {
                tx.signing_request_insert(NewSigningRequest {
                    unsigned_transaction: &transaction,
                    seal_public_key: &seal_public_key(),
                    authorizers: &authorizers,
                    key_id: signer_key(),
                    signer_public_key: &signer_public_key,
                    message_hash: message_hash.as_bytes(),
                    memo: "",
                    requester: &SigningRequester::ApiKey {
                        name: "governance-signer".to_string(),
                    },
                    ttl: Duration::from_secs(600),
                })
            })
            .unwrap()
            .id
    }

    fn create_request(transaction: UnsignedTransaction, key_id: KeyId) -> SigningRequestCreateRequest {
        SigningRequestCreateRequest {
            transaction,
            seal_public_key: seal_public_key(),
            authorizers: [other_authorizer()].into_iter().collect(),
            key_id,
            memo: String::new(),
            ttl_secs: None,
        }
    }

    fn status_of(test: &SigningTest, request_id: SigningRequestId) -> SigningRequestStatus {
        test.context
            .wallet_sdk()
            .store()
            .with_read_tx(|tx| tx.signing_request_get(request_id))
            .unwrap()
            .status
    }

    #[tokio::test]
    async fn an_approved_request_yields_a_signature_over_the_stored_transaction() {
        let test = setup().await;
        let request_id = insert_request(&test);

        let response = handle_approve(&test.context, Some(&test.session), SigningRequestDecisionRequest {
            request_id,
        })
        .await
        .unwrap();
        assert_eq!(response.status, SigningRequestEffectiveStatus::Signed);

        let info = handle_get(&test.context, Some(&test.api_key), SigningRequestGetRequest {
            request_id,
        })
        .await
        .unwrap()
        .request;
        let signature = info.signature.expect("a signed request carries its signature");
        assert_eq!(Some(&signature), response.signature.as_ref());
        assert_eq!(*signature.public_key(), info.signer_public_key);
        assert_eq!(info.authorizers, authorizers(&test));
        let message = TransactionSignature::create_message(
            AuthorizationContext::new(&seal_public_key(), &authorizers(&test)),
            transaction().body(),
        );
        assert_eq!(info.message_hash, *message.as_bytes());
        assert!(
            signature.verify_message(message),
            "the signature must verify against the message the approver was shown"
        );
    }

    #[tokio::test]
    async fn a_stored_request_under_an_older_schema_is_not_approved() {
        let test = setup().await;
        let request_id = insert_request_for(&test, UnsignedTransaction::V1(transaction().into_body()));

        let err = handle_approve(&test.context, Some(&test.session), SigningRequestDecisionRequest {
            request_id,
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("V1"), "{err}");
        assert_eq!(status_of(&test, request_id), SigningRequestStatus::Pending);
    }

    #[tokio::test]
    async fn an_api_key_cannot_approve_or_reject() {
        let test = setup().await;
        let request_id = insert_request(&test);

        let err = handle_approve(&test.context, Some(&test.api_key), SigningRequestDecisionRequest {
            request_id,
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("user"), "unexpected error: {err}");

        handle_reject(&test.context, Some(&test.api_key), SigningRequestDecisionRequest {
            request_id,
        })
        .await
        .unwrap_err();

        assert_eq!(status_of(&test, request_id), SigningRequestStatus::Pending);
    }

    #[tokio::test]
    async fn a_delegated_token_cannot_approve() {
        // `webrtc.start` mints a delegated token carrying its caller's grants,
        // which an API key holding `webrtc` can call.
        let test = setup().await;
        let request_id = insert_request(&test);

        let delegated = test.daemon.delegated_session("admin");

        let err = handle_approve(&test.context, Some(&delegated), SigningRequestDecisionRequest {
            request_id,
        })
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("interactive user session"),
            "unexpected error: {err}"
        );
        assert_eq!(status_of(&test, request_id), SigningRequestStatus::Pending);
    }

    #[tokio::test]
    async fn a_connected_app_is_recorded_as_one() {
        let test = setup().await;
        let required = [Permission::SigningRequests(TxRequestAction::Create)];
        let requester =
            |bearer: &Bearer| requester_of(test.context.authorize_with_identity(Some(bearer), &required).unwrap());

        let delegated = test.daemon.delegated_session("admin");

        assert_eq!(requester(&delegated), SigningRequester::ConnectedApp);
        assert_eq!(requester(&test.session), SigningRequester::WalletSession);
        assert_eq!(requester(&test.daemon.cookie), SigningRequester::LocalClient);
        assert_eq!(requester(&test.api_key), SigningRequester::ApiKey {
            name: "governance-signer".to_string()
        });
    }

    #[tokio::test]
    async fn a_decided_request_cannot_be_decided_again() {
        let test = setup().await;
        let signed = insert_request(&test);
        let rejected = insert_request(&test);
        let decide = |request_id| SigningRequestDecisionRequest { request_id };

        handle_approve(&test.context, Some(&test.session), decide(signed))
            .await
            .unwrap();
        handle_approve(&test.context, Some(&test.session), decide(signed))
            .await
            .unwrap_err();
        handle_reject(&test.context, Some(&test.session), decide(signed))
            .await
            .unwrap_err();

        handle_reject(&test.context, Some(&test.session), decide(rejected))
            .await
            .unwrap();
        handle_approve(&test.context, Some(&test.session), decide(rejected))
            .await
            .unwrap_err();

        assert_eq!(status_of(&test, signed), SigningRequestStatus::Signed);
        assert_eq!(status_of(&test, rejected), SigningRequestStatus::Rejected);
    }

    #[tokio::test]
    async fn create_refuses_a_transaction_this_wallet_must_not_sign() {
        let test = setup().await;
        let create = |req| handle_create(&test.context, Some(&test.api_key), req);

        let mut other_network = transaction();
        other_network.set_network(Network::Esmeralda.as_byte());
        let err = create(create_request(other_network, signer_key())).await.unwrap_err();
        assert!(err.to_string().contains("transaction.network"), "{err}");

        let dry_run = Transaction::builder(Network::LocalNet.as_byte(), Epoch(100))
            .with_dry_run(true)
            .build_unsigned();
        let err = create(create_request(dry_run, signer_key())).await.unwrap_err();
        assert!(err.to_string().contains("transaction.dry_run"), "{err}");

        let unknown_key = KeyId::Imported { local_key_id: 999 };
        let err = create(create_request(transaction(), unknown_key)).await.unwrap_err();
        assert!(err.to_string().contains("key_id"), "{err}");

        for key_branch in [
            KeyBranch::ConfidentialMask,
            KeyBranch::StealthMask,
            KeyBranch::ElgamalEncryptionViewKey,
            KeyBranch::Nonce,
            KeyBranch::ViewOnlyKey,
        ] {
            let err = create(create_request(transaction(), KeyId::derived(key_branch, 0)))
                .await
                .unwrap_err();
            assert!(err.to_string().contains("not a signing key"), "{key_branch:?}: {err}");
        }

        let older_schema = UnsignedTransaction::V1(transaction().into_body());
        let err = create(create_request(older_schema, signer_key())).await.unwrap_err();
        assert!(err.to_string().contains("V1"), "{err}");

        let mut long_memo = create_request(transaction(), signer_key());
        long_memo.memo = "x".repeat(MAX_MEMO_CHARS + 1);
        let err = create(long_memo).await.unwrap_err();
        assert!(err.to_string().contains("memo"), "{err}");

        // The signer's own key is missing from the set its signature would commit to.
        let err = create(create_request(transaction(), signer_key())).await.unwrap_err();
        assert!(err.to_string().contains("authorizers"), "{err}");

        let none_created = test
            .context
            .wallet_sdk()
            .store()
            .with_read_tx(|tx| tx.signing_requests_list())
            .unwrap();
        assert!(none_created.is_empty());
    }

    #[tokio::test]
    async fn missing_signing_request_maps_to_not_found_for_get_approve_and_reject() {
        let test = setup().await;
        let missing_id = 999_999;

        for err in [
            handle_get(&test.context, Some(&test.session), SigningRequestGetRequest {
                request_id: missing_id,
            })
            .await
            .unwrap_err(),
            handle_approve(&test.context, Some(&test.session), SigningRequestDecisionRequest {
                request_id: missing_id,
            })
            .await
            .unwrap_err(),
            handle_reject(&test.context, Some(&test.session), SigningRequestDecisionRequest {
                request_id: missing_id,
            })
            .await
            .unwrap_err(),
        ] {
            let jrpc = err.downcast_ref::<JsonRpcError>().expect("JsonRpcError");
            assert!(matches!(
                jrpc.error_reason(),
                JsonRpcErrorReason::ApplicationError(code) if code == ApplicationErrorCode::NotFound as i32
            ));
        }
    }

    #[test]
    fn decision_storage_errors_map_to_expected_jrpc_error_codes() {
        let not_found_err = map_decision_storage_error(WalletStorageError::NotFound {
            operation: "signing_request_mark_signed",
            entity: "signing_requests".to_string(),
            key: "1".to_string(),
        });
        let jrpc = not_found_err.downcast_ref::<JsonRpcError>().expect("JsonRpcError");
        assert!(matches!(
            jrpc.error_reason(),
            JsonRpcErrorReason::ApplicationError(code) if code == ApplicationErrorCode::NotFound as i32
        ));

        let state_err = map_decision_storage_error(WalletStorageError::UnexpectedState {
            operation: "signing_request_mark_signed",
            entity: "signing_request",
            key: "1".to_string(),
            expected: "unexpired Pending".to_string(),
            actual: "Signed".to_string(),
        });
        let jrpc = state_err.downcast_ref::<JsonRpcError>().expect("JsonRpcError");
        assert!(matches!(
            jrpc.error_reason(),
            JsonRpcErrorReason::ApplicationError(code) if code == ApplicationErrorCode::InvalidRequest as i32
        ));

        let op_err = map_decision_storage_error(WalletStorageError::OperationError {
            operation: "signing_request_mark_signed",
            details: "io".to_string(),
        });
        assert!(op_err.downcast_ref::<JsonRpcError>().is_none());
    }

    #[tokio::test]
    async fn rejecting_already_decided_request_returns_invalid_request_jrpc_error() {
        let test = setup().await;
        let request_id = insert_request(&test);

        handle_approve(&test.context, Some(&test.session), SigningRequestDecisionRequest {
            request_id,
        })
        .await
        .unwrap();

        let err = handle_reject(&test.context, Some(&test.session), SigningRequestDecisionRequest {
            request_id,
        })
        .await
        .unwrap_err();
        let jrpc = err.downcast_ref::<JsonRpcError>().expect("JsonRpcError");
        assert!(matches!(
            jrpc.error_reason(),
            JsonRpcErrorReason::ApplicationError(code) if code == ApplicationErrorCode::InvalidRequest as i32
        ));
    }
}
