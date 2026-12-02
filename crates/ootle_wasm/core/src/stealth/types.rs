//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! JSON wrapper types for stealth witnesses.
//!
//! The internal `OutputWitness`, `StealthOutputWitness` and `StealthInputWitness` types in
//! `tari_ootle_wallet_crypto` are intentionally not `Serialize`/`Deserialize`. These mirror types provide a
//! stable JSON shape for the WASM ABI and convert into the internal types via [`Into`].
//!
//! All 32-byte values (masks, public keys) are hex-encoded strings; `encrypted_data` follows the standard
//! `EncryptedData` hex encoding; `auth` and `tag` are the same shapes used by the wallet daemon
//! RPC layer.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, de};
use tari_crypto::{
    ristretto::{RistrettoPublicKey, RistrettoSecretKey},
    tari_utilities::ByteArray,
};
use tari_ootle_wallet_crypto::{MaskAndValue, OutputWitness, StealthInputWitness, StealthOutputWitness};
use tari_template_lib_types::{
    EncryptedData,
    Hash32,
    crypto::UtxoTag,
    stealth::{SpendAuthorization, SpendWitness},
};

use crate::{
    error::OotleWasmError,
    keys::{public_key_from_bytes, secret_key_from_bytes},
};

/// Unblinded data for a single stealth output (sender side).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputWitnessJson {
    #[serde(deserialize_with = "deserialize_u64")]
    pub amount: u64,
    /// Hex-encoded 32-byte Ristretto scalar.
    pub mask: String,
    /// Hex-encoded 32-byte Ristretto public key.
    pub sender_public_nonce: String,
    #[serde(default, deserialize_with = "deserialize_u64")]
    pub minimum_value_promise: u64,
    pub encrypted_data: EncryptedData,
    /// Optional hex-encoded 32-byte Ristretto public key for the resource view-key holder.
    #[serde(default)]
    pub resource_view_key: Option<String>,
}

impl OutputWitnessJson {
    pub(crate) fn try_into_witness(self) -> Result<OutputWitness, OotleWasmError> {
        let mask = decode_secret_key(&self.mask, "mask")?;
        let sender_public_nonce = decode_public_key(&self.sender_public_nonce, "sender_public_nonce")?;
        let resource_view_key = self
            .resource_view_key
            .as_deref()
            .map(|h| decode_public_key(h, "resource_view_key"))
            .transpose()?;
        Ok(OutputWitness {
            amount: self.amount,
            mask,
            sender_public_nonce,
            minimum_value_promise: self.minimum_value_promise,
            encrypted_data: self.encrypted_data,
            resource_view_key,
        })
    }
}

impl From<&OutputWitness> for OutputWitnessJson {
    fn from(witness: &OutputWitness) -> Self {
        // Destructured so adding a field to `OutputWitness` is a compile error here, keeping this in
        // lock-step with the inverse `try_into_witness`.
        let OutputWitness {
            amount,
            mask,
            sender_public_nonce,
            minimum_value_promise,
            encrypted_data,
            resource_view_key,
        } = witness;
        Self {
            amount: *amount,
            mask: hex::encode(mask.as_bytes()),
            sender_public_nonce: hex::encode(sender_public_nonce.as_bytes()),
            minimum_value_promise: *minimum_value_promise,
            encrypted_data: encrypted_data.clone(),
            resource_view_key: resource_view_key.as_ref().map(|k| hex::encode(k.as_bytes())),
        }
    }
}

/// A full stealth output witness: the unblinded data plus the output's [`SpendAuthorization`] and UTXO tag.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StealthOutputWitnessJson {
    pub witness: OutputWitnessJson,
    pub auth: SpendAuthorization,
    pub tag: UtxoTag,
}

impl From<&StealthOutputWitness> for StealthOutputWitnessJson {
    fn from(witness: &StealthOutputWitness) -> Self {
        Self {
            witness: OutputWitnessJson::from(&witness.witness),
            auth: witness.auth.clone(),
            tag: witness.tag,
        }
    }
}

impl TryFrom<StealthOutputWitnessJson> for StealthOutputWitness {
    type Error = OotleWasmError;

    fn try_from(value: StealthOutputWitnessJson) -> Result<Self, Self::Error> {
        Ok(StealthOutputWitness {
            witness: value.witness.try_into_witness()?,
            auth: value.auth,
            tag: value.tag,
        })
    }
}

/// An input being spent: the plaintext value and the commitment mask used to bind it. Once decrypted, the
/// receiver has both halves and can construct this directly.
#[derive(Debug, Clone, Deserialize)]
pub struct InputWitness {
    #[serde(deserialize_with = "deserialize_u64")]
    pub value: u64,
    /// Hex-encoded 32-byte Ristretto scalar.
    pub mask: String,
}

/// A stealth input being spent: the unblinded commitment opening, plus (for a script-path spend
/// only) the `SpendWitness` revealing one condition-tree leaf and the committed `condition_root`
/// it was revealed against. `witness`/`condition_root` are the exact pair `buildScriptPathWitness`
/// returns -- merge that result's `witness`/`condition_root` fields straight in alongside
/// `mask_and_value` for a script-path input. For a plain key-path spend, either omit `witness`
/// entirely or set it to `"KeyPath"`; `condition_root` must then be absent.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StealthInputWitnessJson {
    pub mask_and_value: InputWitness,
    #[serde(default)]
    pub witness: Option<SpendWitness>,
    #[serde(default)]
    pub condition_root: Option<Hash32>,
}

impl TryFrom<StealthInputWitnessJson> for StealthInputWitness {
    type Error = OotleWasmError;

    fn try_from(value: StealthInputWitnessJson) -> Result<Self, Self::Error> {
        let mask = decode_secret_key(&value.mask_and_value.mask, "mask")?;
        let mask_and_value = MaskAndValue::new(value.mask_and_value.value, mask);
        match (value.witness, value.condition_root) {
            (None | Some(SpendWitness::KeyPath), None) => Ok(StealthInputWitness::new(mask_and_value)),
            (Some(witness @ SpendWitness::ScriptPath { .. }), Some(condition_root)) => Ok(
                StealthInputWitness::with_script_path(mask_and_value, witness, condition_root),
            ),
            _ => Err(OotleWasmError::Stealth(
                "a script-path input needs both witness (\"ScriptPath\") and condition_root; a key-path input needs \
                 neither, or witness \"KeyPath\" alone"
                    .to_string(),
            )),
        }
    }
}

pub(crate) fn decode_secret_key(hex_str: &str, field: &'static str) -> Result<RistrettoSecretKey, OotleWasmError> {
    let bytes = decode_fixed_hex::<32>(hex_str, field)?;
    secret_key_from_bytes(&bytes)
}

pub(crate) fn decode_public_key(hex_str: &str, field: &'static str) -> Result<RistrettoPublicKey, OotleWasmError> {
    let bytes = decode_fixed_hex::<32>(hex_str, field)?;
    public_key_from_bytes(&bytes)
}

fn decode_fixed_hex<const N: usize>(hex_str: &str, field: &'static str) -> Result<[u8; N], OotleWasmError> {
    if hex_str.len() != N * 2 {
        return Err(OotleWasmError::InvalidByteLength {
            field,
            expected: N,
            got: hex_str.len() / 2,
        });
    }
    let mut out = [0u8; N];
    hex::decode_to_slice(hex_str, &mut out)?;
    Ok(out)
}

fn deserialize_u64<'de, D>(deserializer: D) -> Result<u64, D::Error>
where D: Deserializer<'de> {
    struct U64OrStringVisitor;

    impl de::Visitor<'_> for U64OrStringVisitor {
        type Value = u64;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a u64 integer or a decimal string")
        }

        fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
            Ok(v)
        }

        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
        where E: de::Error {
            v.parse::<u64>().map_err(E::custom)
        }
    }

    deserializer.deserialize_any(U64OrStringVisitor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_witness_accepts_integer_and_decimal_string_u64() {
        let numeric: InputWitness = serde_json::from_str(r#"{"value":100,"mask":"00"}"#).unwrap();
        assert_eq!(numeric.value, 100);

        let big_str = format!(r#"{{"value":"{}","mask":"00"}}"#, u64::MAX);
        let parsed: InputWitness = serde_json::from_str(&big_str).unwrap();
        assert_eq!(parsed.value, u64::MAX);

        for invalid in [
            r#"{"value":"-1","mask":"00"}"#,
            r#"{"value":"18446744073709551616","mask":"00"}"#,
            r#"{"value":"abc","mask":"00"}"#,
        ] {
            assert!(serde_json::from_str::<InputWitness>(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn output_witness_accepts_integer_and_decimal_string_u64() {
        let encrypted_hex = hex::encode(vec![0u8; EncryptedData::min_size()]);

        let with_strings = format!(
            r#"{{"amount":"{}","mask":"00","sender_public_nonce":"00","minimum_value_promise":"{}","encrypted_data":"{}"}}"#,
            u64::MAX,
            u64::MAX - 1,
            encrypted_hex,
        );
        let parsed: OutputWitnessJson = serde_json::from_str(&with_strings).unwrap();
        assert_eq!(parsed.amount, u64::MAX);
        assert_eq!(parsed.minimum_value_promise, u64::MAX - 1);

        let with_defaults = format!(
            r#"{{"amount":42,"mask":"00","sender_public_nonce":"00","encrypted_data":"{}"}}"#,
            encrypted_hex,
        );
        let parsed: OutputWitnessJson = serde_json::from_str(&with_defaults).unwrap();
        assert_eq!(parsed.amount, 42);
        assert_eq!(parsed.minimum_value_promise, 0);
    }
}
