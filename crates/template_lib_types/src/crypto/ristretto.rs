//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use minicbor::{CborLen, Decode, Encode};
use tari_template_abi::rust::{
    fmt,
    fmt::{Display, Formatter},
    ops::Deref,
    str::FromStr,
};

use crate::{KeyParseError, crypto::InvalidByteLengthError, hex::fixed_bytes_from_hex};

/// A Ristretto public key byte contents
#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Hash, Default, Encode, Decode, CborLen)]
#[cbor(transparent)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RistrettoPublicKeyBytes(
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fixed_hex"))]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    #[cbor(with = "minicbor::bytes")]
    [u8; RistrettoPublicKeyBytes::length()],
);

impl RistrettoPublicKeyBytes {
    pub const fn length() -> usize {
        32
    }

    pub const fn zero() -> Self {
        Self([0u8; Self::length()])
    }

    pub const fn from_bytes(bytes: &[u8]) -> Result<Self, InvalidByteLengthError> {
        if bytes.len() != Self::length() {
            return Err(InvalidByteLengthError {
                size: bytes.len(),
                expected: Self::length(),
            });
        }

        let mut key = [0u8; Self::length()];
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    pub fn from_hex(hex: &str) -> Result<Self, KeyParseError> {
        let bytes = fixed_bytes_from_hex(hex)?;
        Ok(Self(bytes))
    }

    pub const fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn is_zero(&self) -> bool {
        self.0.iter().all(|&b| b == 0)
    }

    pub const fn into_array(self) -> [u8; Self::length()] {
        self.0
    }

    pub const fn as_hash(&self) -> crate::Hash32 {
        crate::Hash32::from_array(self.0)
    }
}

impl TryFrom<&[u8]> for RistrettoPublicKeyBytes {
    type Error = InvalidByteLengthError;

    fn try_from(value: &[u8]) -> Result<Self, Self::Error> {
        Self::from_bytes(value)
    }
}

impl AsRef<[u8]> for RistrettoPublicKeyBytes {
    fn as_ref(&self) -> &[u8] {
        self.deref().as_ref()
    }
}

impl From<[u8; 32]> for RistrettoPublicKeyBytes {
    fn from(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl Display for RistrettoPublicKeyBytes {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_hash())
    }
}

impl Deref for RistrettoPublicKeyBytes {
    type Target = [u8; 32];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl FromStr for RistrettoPublicKeyBytes {
    type Err = KeyParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = fixed_bytes_from_hex(s)?;
        Ok(Self(bytes))
    }
}

// NB: match the implementation used in tari_crypto (i.e. includes the length prefix for a fixed-length array)
#[cfg(feature = "borsh")]
impl borsh::BorshSerialize for RistrettoPublicKeyBytes {
    fn serialize<W: borsh::io::Write>(&self, writer: &mut W) -> borsh::io::Result<()> {
        borsh::BorshSerialize::serialize(&self.as_bytes(), writer)
    }
}

#[cfg(feature = "borsh")]
impl borsh::BorshDeserialize for RistrettoPublicKeyBytes {
    fn deserialize_reader<R>(reader: &mut R) -> Result<Self, borsh::io::Error>
    where R: borsh::io::Read {
        let len = <u32 as borsh::BorshDeserialize>::deserialize_reader(reader)?;
        if len as usize != Self::length() {
            return Err(borsh::io::Error::new(
                borsh::io::ErrorKind::InvalidData,
                "Invalid length for RistrettoPublicKeyBytes",
            ));
        }
        let mut bytes = [0u8; Self::length()];
        reader.read_exact(&mut bytes)?;
        Ok(Self(bytes))
    }
}

#[cfg(test)]
mod tests {

    use minicbor::{CborLen, Decode, Encode};

    use super::*;

    #[derive(Encode, Decode, CborLen)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    struct TestCase {
        #[n(0)]
        a: u32,
        #[n(1)]
        bytes: RistrettoPublicKeyBytes,
    }

    #[test]
    fn serialize_deserialize_bor() {
        let encode = tari_bor::encode(&TestCase {
            a: 123,
            bytes: RistrettoPublicKeyBytes::from([1u8; 32]),
        })
        .unwrap();
        let decode = tari_bor::decode::<TestCase>(&encode).unwrap();
        assert_eq!(
            RistrettoPublicKeyBytes::from([1u8; 32]),
            decode.bytes,
            "Failed to serialize/deserialize RistrettoPublicKeyBytes",
        );
        assert_eq!(123, decode.a, "Failed to serialize/deserialize RistrettoPublicKeyBytes",);
    }

    #[cfg(feature = "borsh")]
    mod borsh_tests {
        use borsh::BorshDeserialize;
        use tari_crypto::{
            keys::PublicKey,
            ristretto::{RistrettoPublicKey, RistrettoSecretKey},
            tari_utilities::ByteArray,
        };

        use super::*;

        #[test]
        fn matches_tari_crypto_impl() {
            let k = RistrettoSecretKey::from(u64::MAX);
            let expanded = RistrettoPublicKey::from_secret_key(&k);
            let bytes = RistrettoPublicKeyBytes::from_bytes(expanded.as_bytes()).unwrap();
            let encoded = borsh::to_vec(&bytes).unwrap();
            let encoded_expanded = borsh::to_vec(&expanded).unwrap();
            assert_eq!(
                encoded_expanded, encoded,
                "RistrettoPublicKeyBytes should match RistrettoPublicKey borsh encoding"
            );
        }

        #[test]
        fn borsh_round_trip_and_matches_tari_crypto() {
            let k = RistrettoSecretKey::from(u64::MAX);
            let expanded = RistrettoPublicKey::from_secret_key(&k);
            let bytes = RistrettoPublicKeyBytes::from_bytes(expanded.as_bytes()).unwrap();

            let encoded = borsh::to_vec(&bytes).unwrap();
            let decoded: RistrettoPublicKeyBytes = borsh::from_slice(&encoded).unwrap();
            assert_eq!(decoded, bytes);

            let encoded_expanded = borsh::to_vec(&expanded).unwrap();
            let decoded_from_expanded: RistrettoPublicKeyBytes = borsh::from_slice(&encoded_expanded).unwrap();
            assert_eq!(decoded_from_expanded, bytes);

            for bad_len in [31u32, 33] {
                let mut buf = borsh::to_vec(&bad_len).unwrap();
                buf.extend_from_slice(&[0u8; 32]);
                let mut slice = buf.as_slice();
                let err = RistrettoPublicKeyBytes::deserialize_reader(&mut slice).unwrap_err();
                assert_eq!(err.kind(), borsh::io::ErrorKind::InvalidData);
            }
        }
    }
}
