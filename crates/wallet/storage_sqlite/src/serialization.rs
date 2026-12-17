//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::any::type_name;

use log::warn;
use serde::Serialize;
use tari_ootle_wallet_sdk::{crypto::memo::Memo, storage::WalletStorageError};

const LOG_TARGET: &str = "tari::ootle::wallet::storage_sqlite::serialization";

pub fn serialize_json<T: Serialize + ?Sized>(t: &T) -> Result<String, WalletStorageError> {
    serde_json::to_string(t).map_err(|e| WalletStorageError::EncodingError {
        operation: "serialize_json",
        item: type_name::<T>(),
        details: e.to_string(),
    })
}

pub fn deserialize_json<T: serde::de::DeserializeOwned, S: AsRef<str>>(s: S) -> Result<T, WalletStorageError> {
    serde_json::from_str(s.as_ref()).map_err(|e| WalletStorageError::DecodingError {
        operation: "deserialize_json",
        item: type_name::<T>(),
        details: e.to_string(),
    })
}

/// Deserializes a persisted `memo_json` column, returning `None` and logging a warning if the stored
/// value is invalid so that an unreadable memo does not block listing or locking the output.
pub fn deserialize_stored_memo(memo_json: Option<&str>) -> Option<Memo> {
    let json = memo_json?;
    match deserialize_json::<Memo, _>(json) {
        Ok(memo) => Some(memo),
        Err(err) => {
            warn!(target: LOG_TARGET, "Ignoring invalid persisted memo_json: {}", err);
            None
        },
    }
}

pub fn serialize_hex<T: AsRef<[u8]>>(bytes: T) -> String {
    hex::encode(bytes.as_ref())
}

fn deserialize_hex(s: &str) -> Result<Vec<u8>, WalletStorageError> {
    hex::decode(s).map_err(|e| WalletStorageError::DecodingError {
        operation: "deserialize_hex",
        item: "Vec<u8>",
        details: e.to_string(),
    })
}

pub fn deserialize_hex_try_from<T, U: AsRef<str>>(s: U) -> Result<T, WalletStorageError>
where
    for<'a> T: TryFrom<&'a [u8]>,
    for<'a> <T as TryFrom<&'a [u8]>>::Error: std::fmt::Display,
{
    let bytes = deserialize_hex(s.as_ref())?;
    T::try_from(&bytes).map_err(|e| WalletStorageError::DecodingError {
        operation: "deserialize_hex_try_from",
        item: type_name::<T>(),
        details: e.to_string(),
    })
}
