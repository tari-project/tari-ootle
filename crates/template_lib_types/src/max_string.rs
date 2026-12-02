//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause
use tari_template_abi::rust::{
    fmt,
    fmt::Display,
    format,
    ops::{Deref, DerefMut},
    prelude::*,
    vec,
};

#[derive(Debug, Clone, PartialEq, Eq, Ord, PartialOrd, Hash)]
#[cfg_attr(feature = "borsh", derive(borsh::BorshSerialize))]
pub struct MaxString<const N: usize>(Box<str>);

#[cfg(feature = "borsh")]
impl<const N: usize> borsh::BorshDeserialize for MaxString<N> {
    fn deserialize_reader<R: borsh::io::Read>(reader: &mut R) -> Result<Self, borsh::io::Error> {
        let len_u32 = u32::deserialize_reader(reader)?;
        let len = usize::try_from(len_u32).map_err(|_| {
            borsh::io::Error::new(
                borsh::io::ErrorKind::InvalidData,
                format!("string length exceeds maximum of {}: got {}", N, len_u32),
            )
        })?;
        if len > N {
            return Err(borsh::io::Error::new(
                borsh::io::ErrorKind::InvalidData,
                format!("string length exceeds maximum of {}: got {}", N, len),
            ));
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf)?;
        let s = String::from_utf8(buf)
            .map_err(|e| borsh::io::Error::new(borsh::io::ErrorKind::InvalidData, e))?;
        Ok(Self(s.into_boxed_str()))
    }
}

impl<const N: usize> Deref for MaxString<N> {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<const N: usize> MaxString<N> {
    pub fn new_checked(s: impl Into<Box<str>>) -> Option<Self> {
        let s = s.into();
        if s.len() <= N { Some(Self(s)) } else { None }
    }

    /// Creates a new `MaxString` without checking the length.
    ///
    /// # Safety
    /// The caller must ensure that the length of the string does not exceed `N`.
    pub unsafe fn new_unchecked(s: impl Into<Box<str>>) -> Self {
        let s = s.into();
        debug_assert!(s.len() <= N, "string length exceeds maximum of {}: got {}", N, s.len());
        Self(s)
    }

    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl<const N: usize> AsRef<str> for MaxString<N> {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl<const N: usize> DerefMut for MaxString<N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // Mutable but not resizeable
        &mut self.0
    }
}

impl<const N: usize> Default for MaxString<N> {
    fn default() -> Self {
        Self("".into())
    }
}

#[cfg(feature = "serde")]
impl<const N: usize> serde::Serialize for MaxString<N> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where S: serde::Serializer {
        serializer.serialize_str(&self.0)
    }
}

#[cfg(feature = "serde")]
impl<'de, const N: usize> serde::Deserialize<'de> for MaxString<N> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where D: serde::Deserializer<'de> {
        struct MaxStringVisitor<const N: usize>;

        impl<const N: usize> serde::de::Visitor<'_> for MaxStringVisitor<N> {
            type Value = MaxString<N>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                write!(formatter, "a string of at most {N} bytes")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                let len = v.len();
                if len > N {
                    return Err(E::custom(format!("string length exceeds maximum of {N}: got {len}")));
                }
                Ok(MaxString(Box::from(v)))
            }

            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                let len = v.len();
                MaxString::new_checked(v)
                    .ok_or_else(|| E::custom(format!("string length exceeds maximum of {N}: got {len}")))
            }
        }

        deserializer.deserialize_str(MaxStringVisitor::<N>)
    }
}

impl<C, const N: usize> minicbor::Encode<C> for MaxString<N> {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.str(&self.0)?;
        Ok(())
    }
}

impl<'b, C, const N: usize> minicbor::Decode<'b, C> for MaxString<N> {
    fn decode(d: &mut minicbor::Decoder<'b>, _ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        let s = d.str()?;
        if s.len() > N {
            return Err(minicbor::decode::Error::message(format!(
                "string length exceeds maximum of {}: got {}",
                N,
                s.len()
            )));
        }
        Ok(MaxString::new_checked(Box::<str>::from(s)).expect("length checked above"))
    }
}

impl<C, const N: usize> minicbor::CborLen<C> for MaxString<N> {
    fn cbor_len(&self, ctx: &mut C) -> usize {
        <str as minicbor::CborLen<C>>::cbor_len(&self.0, ctx)
    }
}

impl<const N: usize> TryFrom<String> for MaxString<N> {
    type Error = MaxStringError<N>;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new_checked(value).ok_or(MaxStringError)
    }
}

impl<const N: usize> TryFrom<&String> for MaxString<N> {
    type Error = MaxStringError<N>;

    fn try_from(value: &String) -> Result<Self, Self::Error> {
        Self::new_checked(value.as_str()).ok_or(MaxStringError)
    }
}

impl<const N: usize> TryFrom<&str> for MaxString<N> {
    type Error = MaxStringError<N>;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new_checked(value).ok_or(MaxStringError)
    }
}

impl<const N: usize> TryFrom<Box<str>> for MaxString<N> {
    type Error = MaxStringError<N>;

    fn try_from(value: Box<str>) -> Result<Self, Self::Error> {
        Self::new_checked(value).ok_or(MaxStringError)
    }
}

impl<const N: usize> Display for MaxString<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.as_ref().fmt(f)
    }
}

pub struct MaxStringError<const N: usize>;

impl<const N: usize> Display for MaxStringError<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "string length exceeds maximum of {}", N)
    }
}

#[cfg(feature = "std")]
mod std_impl {
    use std::fmt;

    use super::*;

    impl<const N: usize> fmt::Debug for MaxStringError<N> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "MaxStringError<{}>", N)
        }
    }
    impl<const N: usize> std::error::Error for MaxStringError<N> {}
}

#[cfg(test)]
mod tests {
    use super::*;

    mod new_checked {
        use super::*;

        #[test]
        fn it_returns_some_if_data_le_size() {
            let b = "123";
            let mb = MaxString::<5>::new_checked(b).unwrap();
            assert_eq!(mb.len(), 3);
            assert_eq!(&mb[..], "123");
        }

        #[test]
        fn it_returns_none_if_data_gt_size() {
            let b = "123456";
            let mb = MaxString::<5>::new_checked(b);
            assert!(mb.is_none());
        }
    }

    #[cfg(feature = "serde")]
    mod serde_impl {
        use super::*;

        #[test]
        fn it_serializes_and_deserializes_as_string() {
            let original = MaxString::<5>::new_checked("12345").unwrap();
            let serialized = tari_bor::encode(&original).unwrap();
            // Now decode it back
            let deserialized: MaxString<5> = tari_bor::decode(&serialized).unwrap();
            assert_eq!(original, deserialized);
        }

        #[test]
        fn it_fails_to_deserialize_if_length_is_too_large() {
            let json = "\"123456\""; // 6 chars, max is 5
            let err: serde_json::Error = serde_json::from_str::<MaxString<5>>(json).unwrap_err();
            assert!(err.to_string().contains("string length exceeds maximum"));

            let bytes = MaxString::<5>(Box::from("123456"));
            let serialized = tari_bor::encode(&bytes).unwrap();
            let err = tari_bor::decode::<MaxString<5>>(&serialized).unwrap_err();
            assert!(err.to_string().contains("string length exceeds maximum"));
        }
    }

    #[cfg(feature = "borsh")]
    mod borsh_impl {
        use borsh::{BorshDeserialize, BorshSerialize};

        use super::*;

        #[test]
        fn it_enforces_max_length_on_borsh_deserialize() {
            let valid = MaxString::<5>::new_checked("12345").unwrap();
            let mut encoded = Vec::new();
            valid.serialize(&mut encoded).unwrap();
            let decoded = MaxString::<5>::try_from_slice(&encoded).unwrap();
            assert_eq!(decoded, valid);

            let mut oversized = Vec::new();
            "123456".serialize(&mut oversized).unwrap();
            let err = MaxString::<5>::try_from_slice(&oversized).unwrap_err();
            assert!(err.to_string().contains("string length exceeds maximum"));

            // A huge length prefix with no payload fails on the bound check before allocating or reading.
            let huge_header = u32::MAX.to_le_bytes();
            let err = MaxString::<5>::try_from_slice(&huge_header).unwrap_err();
            assert_eq!(err.kind(), borsh::io::ErrorKind::InvalidData);
            assert!(err.to_string().contains("string length exceeds maximum"));
        }
    }
}
