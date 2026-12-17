//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use diesel::dsl;
use tari_engine_types::SubstateVersion;
use tari_ootle_common_types::Epoch;
use tari_ootle_wallet_sdk::{
    models::{ProvenUp, StealthOutputInfo, StealthOutputModel},
    storage::WalletStorageError,
};
use tari_template_lib_types::{
    ComponentAddress,
    EncryptedData,
    Hash32,
    crypto::{RistrettoPublicKeyBytes, UtxoTag},
    stealth::SpendAuthorization,
};
use time::PrimitiveDateTime;

use crate::{
    schema::stealth_outputs,
    serialization::{deserialize_hex_try_from, deserialize_json, deserialize_stored_memo},
};

/// Reconstructs a [`SpendAuthorization`] from the two persisted (nullable) columns. A row with neither column set is
/// corrupt — the enum makes `{no key, no conditions}` unrepresentable, so it can only arise from external tampering.
fn reconstruct_spend_authorization(
    spend_key: Option<&str>,
    condition_root: Option<&str>,
) -> Result<SpendAuthorization, WalletStorageError> {
    let spend_key = spend_key
        .map(deserialize_hex_try_from::<RistrettoPublicKeyBytes, _>)
        .transpose()?;
    let condition_root = condition_root.map(deserialize_hex_try_from::<Hash32, _>).transpose()?;
    match (spend_key, condition_root) {
        (Some(spend_key), Some(condition_root)) => Ok(SpendAuthorization::KeyAndScript {
            spend_key,
            condition_root,
        }),
        (Some(spend_key), None) => Ok(SpendAuthorization::Key(spend_key)),
        (None, Some(condition_root)) => Ok(SpendAuthorization::Script(condition_root)),
        (None, None) => Err(WalletStorageError::DecodingError {
            operation: "try_into_output",
            item: "output spend authorization",
            details: "Corrupt db: stealth output has neither spend_key nor condition_root".to_string(),
        }),
    }
}

#[derive(Debug, Clone, Identifiable, Queryable)]
#[diesel(table_name = stealth_outputs)]
#[allow(clippy::struct_excessive_bools)]
pub struct StealthOutput {
    pub id: i32,
    pub owner_account_id: i32,
    pub resource_address: String,
    pub commitment: String,
    pub value: i64,
    pub sender_public_nonce: String,
    pub status: String,
    pub locked_at: Option<PrimitiveDateTime>,
    pub locked_by_proof: Option<i32>,
    pub view_only_key_id: String,
    pub owner_key_id: Option<String>,
    pub encrypted_data: Vec<u8>,
    pub tag_byte: i32,
    pub memo_json: Option<String>,
    pub spend_key: Option<String>,
    pub condition_root: Option<String>,
    pub minimum_value_promise: i64,
    pub is_burnt: bool,
    pub is_frozen: bool,
    pub is_on_chain: bool,
    pub is_condition_spendable: bool,
    pub proven_version: Option<i64>,
    pub proven_up_epoch: Option<i64>,
    pub spent_version: Option<i64>,
    pub created_at: PrimitiveDateTime,
    pub updated_at: PrimitiveDateTime,
}

impl StealthOutput {
    pub(crate) fn try_convert(self, owner_account: ComponentAddress) -> Result<StealthOutputModel, WalletStorageError> {
        Ok(StealthOutputModel {
            owner_account,
            resource_address: self
                .resource_address
                .parse()
                .map_err(|_| WalletStorageError::DecodingError {
                    operation: "try_into_output",
                    item: "output",
                    details: format!("Corrupt db: invalid resource address '{}'", self.resource_address),
                })?,
            commitment: deserialize_hex_try_from(&self.commitment).map_err(|_| WalletStorageError::DecodingError {
                operation: "try_into_output",
                item: "output commitment",
                details: "Corrupt db: invalid hex representation".to_string(),
            })?,
            value: self.value as u64,
            sender_public_nonce: RistrettoPublicKeyBytes::from_hex(&self.sender_public_nonce).map_err(|_| {
                WalletStorageError::DecodingError {
                    operation: "try_into_output",
                    item: "output",
                    details: format!(
                        "Corrupt db: invalid sender public nonce hex '{}'",
                        self.sender_public_nonce
                    ),
                }
            })?,
            view_only_key_id: deserialize_json(&self.view_only_key_id)?,
            owner_key_id: self.owner_key_id.as_ref().map(deserialize_json).transpose()?,
            encrypted_data: EncryptedData::try_from(self.encrypted_data).map_err(|len| {
                WalletStorageError::DecodingError {
                    operation: "try_into_output",
                    item: "output",
                    details: format!("Corrupt db: invalid encrypted data length {len}"),
                }
            })?,
            tag_byte: UtxoTag::new(self.tag_byte as u32),
            memo: deserialize_stored_memo(self.memo_json.as_deref()),
            auth: reconstruct_spend_authorization(self.spend_key.as_deref(), self.condition_root.as_deref())?,
            minimum_value_promise: self.minimum_value_promise as u64,
            status: self.status.parse().map_err(|_| WalletStorageError::DecodingError {
                operation: "try_into_output",
                item: "output",
                details: format!("Corrupt db: invalid output status '{}'", self.status),
            })?,
            is_burnt: self.is_burnt,
            is_frozen: self.is_frozen,
            is_on_chain: self.is_on_chain,
            is_condition_spendable: self.is_condition_spendable,
            lock_id: self.locked_by_proof,
            proven_up: self
                .proven_version
                .zip(self.proven_up_epoch)
                .map(|(version, epoch)| ProvenUp {
                    version: SubstateVersion::new(version as u64),
                    epoch: Epoch(epoch as u64),
                }),
            spent_version: self.spent_version.map(|version| SubstateVersion::new(version as u64)),
        })
    }
}

impl TryFrom<StealthOutput> for StealthOutputInfo {
    type Error = WalletStorageError;

    fn try_from(value: StealthOutput) -> Result<Self, Self::Error> {
        Ok(StealthOutputInfo {
            resource_address: value
                .resource_address
                .parse()
                .map_err(|_| WalletStorageError::DecodingError {
                    operation: "try_into_output_info",
                    item: "output info",
                    details: format!("Corrupt db: invalid resource address '{}'", value.resource_address),
                })?,
            public_nonce: RistrettoPublicKeyBytes::from_hex(&value.sender_public_nonce).map_err(|_| {
                WalletStorageError::DecodingError {
                    operation: "try_into_output_info",
                    item: "output info public nonce",
                    details: "Corrupt db: invalid hex representation".to_string(),
                }
            })?,
            encrypted_data: EncryptedData::try_from(value.encrypted_data).map_err(|len| {
                WalletStorageError::DecodingError {
                    operation: "try_into_output_info",
                    item: "output info encrypted data",
                    details: format!("Corrupt db: invalid encrypted data length {len}"),
                }
            })?,
            commitment: deserialize_hex_try_from(&value.commitment).map_err(|_| WalletStorageError::DecodingError {
                operation: "try_into_output_info",
                item: "output info commitment",
                details: "Corrupt db: invalid hex representation".to_string(),
            })?,
            value: value.value as u64,
            memo: deserialize_stored_memo(value.memo_json.as_deref()),
            is_on_chain: value.is_on_chain,
        })
    }
}

#[derive(AsChangeset)]
#[diesel(table_name = stealth_outputs)]
pub(crate) struct StealthOutputUpdate<'a> {
    pub status: Option<&'a str>,
    pub is_burnt: Option<bool>,
    pub is_frozen: Option<bool>,
    pub updated_at: dsl::now,
}

#[cfg(test)]
mod tests {
    use tari_ootle_wallet_sdk::models::KeyId;
    use tari_template_lib_types::{ObjectKey, ResourceAddress};
    use time::macros::datetime;

    use super::*;
    use crate::serialization::{serialize_hex, serialize_json};

    fn sample_stealth_output() -> (StealthOutput, ComponentAddress) {
        let owner = ComponentAddress::from_array([0x11; ObjectKey::LENGTH]);
        let resource = ResourceAddress::new(ObjectKey::from_array([0x22; ObjectKey::LENGTH]));
        let key_id = KeyId::imported(1);
        let output = StealthOutput {
            id: 1,
            owner_account_id: 1,
            resource_address: resource.to_string(),
            commitment: serialize_hex([0x33; 32]),
            value: 1000,
            sender_public_nonce: serialize_hex([0x44; 32]),
            status: "Unspent".to_string(),
            locked_at: None,
            locked_by_proof: None,
            view_only_key_id: serialize_json(&key_id).unwrap(),
            owner_key_id: None,
            encrypted_data: vec![0u8; EncryptedData::min_size()],
            tag_byte: 7,
            memo_json: None,
            spend_key: Some(serialize_hex([0x55; 32])),
            condition_root: None,
            minimum_value_promise: 100,
            is_burnt: false,
            is_frozen: false,
            is_on_chain: true,
            is_condition_spendable: true,
            proven_version: Some(2),
            proven_up_epoch: Some(10),
            spent_version: Some(3),
            created_at: datetime!(2026-01-01 00:00:00),
            updated_at: datetime!(2026-01-01 00:00:00),
        };
        (output, owner)
    }

    #[test]
    fn stealth_output_conversions_round_trip_unsigned_max_values() {
        let (valid, owner) = sample_stealth_output();
        let converted = valid.clone().try_convert(owner).unwrap();
        assert_eq!(converted.value, 1000);
        assert_eq!(converted.tag_byte, UtxoTag::new(7));
        assert_eq!(converted.minimum_value_promise, 100);
        assert_eq!(
            converted.proven_up,
            Some(ProvenUp {
                version: SubstateVersion::new(2),
                epoch: Epoch(10),
            })
        );
        assert_eq!(converted.spent_version, Some(SubstateVersion::new(3)));

        let info = StealthOutputInfo::try_from(valid.clone()).unwrap();
        assert_eq!(info.value, 1000);

        // The writer stores u32 as i32 and u64 as i64 by bit reinterpretation, so maxima are stored negative.
        let mut max_values = valid;
        max_values.value = u64::MAX as i64;
        max_values.minimum_value_promise = u64::MAX as i64;
        max_values.tag_byte = u32::MAX as i32;
        max_values.proven_version = Some(u64::MAX as i64);
        max_values.proven_up_epoch = Some(u64::MAX as i64);
        max_values.spent_version = Some(u64::MAX as i64);
        let converted_max = max_values.clone().try_convert(owner).unwrap();
        assert_eq!(converted_max.value, u64::MAX);
        assert_eq!(converted_max.minimum_value_promise, u64::MAX);
        assert_eq!(converted_max.tag_byte, UtxoTag::new(u32::MAX));
        assert_eq!(
            converted_max.proven_up,
            Some(ProvenUp {
                version: SubstateVersion::new(u64::MAX),
                epoch: Epoch(u64::MAX),
            })
        );
        assert_eq!(converted_max.spent_version, Some(SubstateVersion::new(u64::MAX)));
        let info_max = StealthOutputInfo::try_from(max_values).unwrap();
        assert_eq!(info_max.value, u64::MAX);
    }

    #[test]
    fn malformed_stored_memo_json_falls_back_to_none() {
        use tari_ootle_wallet_sdk::crypto::memo::Memo;

        let (mut output, owner) = sample_stealth_output();
        output.memo_json = Some(r#"{"U256":"deadbeef"}"#.to_string());

        let converted = output.clone().try_convert(owner).unwrap();
        assert_eq!(converted.memo, None);

        let info = StealthOutputInfo::try_from(output.clone()).unwrap();
        assert_eq!(info.memo, None);

        let valid_memo = Memo::new_message("gm").unwrap();
        output.memo_json = Some(serialize_json(&valid_memo).unwrap());
        assert_eq!(
            output.clone().try_convert(owner).unwrap().memo,
            Some(valid_memo.clone())
        );
        assert_eq!(StealthOutputInfo::try_from(output).unwrap().memo, Some(valid_memo));
    }
}
