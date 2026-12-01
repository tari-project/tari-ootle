//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::str::FromStr;

use axum_extra::headers::authorization::Bearer;
use tari_ootle_address::{Network, OotleAddress};
use tari_ootle_common_types::optional::IsNotFoundError;
use tari_ootle_wallet_sdk::{apis::address_book::AddressBookApiError, storage::WalletStorageError};
use tari_ootle_walletd_client::{
    permissions::{Crud, Permission},
    types::{
        AddressBookAddRequest,
        AddressBookAddResponse,
        AddressBookDeleteRequest,
        AddressBookDeleteResponse,
        AddressBookGetRequest,
        AddressBookGetResponse,
        AddressBookListRequest,
        AddressBookListResponse,
        AddressBookUpdateRequest,
        AddressBookUpdateResponse,
    },
};

use crate::handlers::{
    HandlerContext,
    helpers::{OrJrpcNotFound, invalid_params, invalid_request, not_found},
};

fn validate_address(address: &str, network: Network) -> Result<(), anyhow::Error> {
    let parsed = OotleAddress::from_str(address)
        .map_err(|e| invalid_params("address", Some(format!("Invalid Ootle address '{address}': {e}"))))?;
    if parsed.network() != network {
        return Err(invalid_params(
            "address",
            Some(format!(
                "Address network mismatch: address is for {:?} but wallet is configured for {:?}",
                parsed.network(),
                network,
            )),
        ));
    }
    Ok(())
}

fn map_address_book_error(e: AddressBookApiError) -> anyhow::Error {
    if e.is_not_found_error() {
        return not_found(e);
    }
    if matches!(
        e,
        AddressBookApiError::StoreError(WalletStorageError::DuplicateName { .. })
    ) {
        return invalid_request(e);
    }
    e.into()
}

pub async fn handle_add(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: AddressBookAddRequest,
) -> Result<AddressBookAddResponse, anyhow::Error> {
    let sdk = context.wallet_sdk();
    context.authorize(token, &[Permission::AddressBook(Crud::Create)])?;

    validate_address(&req.address, sdk.network())?;

    let entry = sdk
        .address_book_api()
        .add(&req.name, &req.address, req.note.as_deref())
        .map_err(map_address_book_error)?;

    Ok(AddressBookAddResponse { entry })
}

pub async fn handle_list(
    context: &HandlerContext,
    token: Option<&Bearer>,
    _req: AddressBookListRequest,
) -> Result<AddressBookListResponse, anyhow::Error> {
    let sdk = context.wallet_sdk();
    context.authorize(token, &[Permission::AddressBook(Crud::Read)])?;

    let entries = sdk.address_book_api().list()?;

    Ok(AddressBookListResponse { entries })
}

pub async fn handle_get(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: AddressBookGetRequest,
) -> Result<AddressBookGetResponse, anyhow::Error> {
    let sdk = context.wallet_sdk();
    context.authorize(token, &[Permission::AddressBook(Crud::Read)])?;

    let entry = sdk.address_book_api().get(&req.name).or_jrpc_not_found()?;

    Ok(AddressBookGetResponse { entry })
}

pub async fn handle_update(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: AddressBookUpdateRequest,
) -> Result<AddressBookUpdateResponse, anyhow::Error> {
    let sdk = context.wallet_sdk();
    context.authorize(token, &[Permission::AddressBook(Crud::Update)])?;

    if let Some(ref address) = req.address {
        validate_address(address, sdk.network())?;
    }

    let entry = sdk
        .address_book_api()
        .update(
            &req.name,
            req.new_name.as_deref(),
            req.address.as_deref(),
            req.note.as_deref(),
        )
        .map_err(map_address_book_error)?;

    Ok(AddressBookUpdateResponse { entry })
}

pub async fn handle_delete(
    context: &HandlerContext,
    token: Option<&Bearer>,
    req: AddressBookDeleteRequest,
) -> Result<AddressBookDeleteResponse, anyhow::Error> {
    let sdk = context.wallet_sdk();
    context.authorize(token, &[Permission::AddressBook(Crud::Delete)])?;

    sdk.address_book_api().delete(&req.name).or_jrpc_not_found()?;

    Ok(AddressBookDeleteResponse {})
}

#[cfg(test)]
mod tests {
    use axum_jrpc::error::{JsonRpcError, JsonRpcErrorReason};

    use super::*;
    use crate::{handlers::test_support::TestDaemon, server::ApplicationErrorCode};

    fn assert_jrpc_reason(err: anyhow::Error, expected: JsonRpcErrorReason) {
        let jrpc = err
            .downcast_ref::<JsonRpcError>()
            .unwrap_or_else(|| panic!("expected JsonRpcError, got: {err:#}"));
        assert_eq!(jrpc.error_reason(), expected);
    }

    #[tokio::test]
    async fn address_book_maps_not_found_invalid_params_and_duplicate_name() {
        let daemon = TestDaemon::start().await;
        let tok = Some(&daemon.session);

        let not_found_reason = JsonRpcErrorReason::ApplicationError(ApplicationErrorCode::NotFound as i32);
        let invalid_request_reason = JsonRpcErrorReason::ApplicationError(ApplicationErrorCode::InvalidRequest as i32);

        let err = handle_get(&daemon.context, tok, AddressBookGetRequest { name: "missing".into() })
            .await
            .unwrap_err();
        assert_jrpc_reason(err, not_found_reason);

        let err = handle_update(&daemon.context, tok, AddressBookUpdateRequest {
            name: "missing".into(),
            new_name: None,
            address: None,
            note: Some("x".into()),
        })
        .await
        .unwrap_err();
        assert_jrpc_reason(err, not_found_reason);

        let err = handle_delete(&daemon.context, tok, AddressBookDeleteRequest { name: "missing".into() })
            .await
            .unwrap_err();
        assert_jrpc_reason(err, not_found_reason);

        let err = handle_add(&daemon.context, tok, AddressBookAddRequest {
            name: "bad".into(),
            address: "not_an_address".into(),
            note: None,
        })
        .await
        .unwrap_err();
        assert_jrpc_reason(err, JsonRpcErrorReason::InvalidParams);

        let valid_addr =
            OotleAddress::new(Network::LocalNet, Default::default(), Default::default()).to_bech32_string();
        handle_add(&daemon.context, tok, AddressBookAddRequest {
            name: "alice".into(),
            address: valid_addr.clone(),
            note: None,
        })
        .await
        .unwrap();

        let err = handle_add(&daemon.context, tok, AddressBookAddRequest {
            name: "alice".into(),
            address: valid_addr,
            note: None,
        })
        .await
        .unwrap_err();
        assert_jrpc_reason(err, invalid_request_reason);
    }
}
