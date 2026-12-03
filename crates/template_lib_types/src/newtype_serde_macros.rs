//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

/// Low-level macro used for generating serde serializers/deserializers for newtype structs that should be represented
/// as string in human-readable contexts. Not intended for general usage
#[macro_export]
macro_rules! newtype_struct_serde_impl {
    ($ty:ident, $inner_ty:ty) => {
        mod __serde_impl {
            use serde::de::Error;
            use tari_template_abi::rust::{fmt, marker::PhantomData, str::FromStr};

            use super::*;

            impl serde::Serialize for $ty {
                fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
                where S: serde::Serializer {
                    if serializer.is_human_readable() {
                        serializer.serialize_str(&self.to_string())
                    } else {
                        serializer.serialize_newtype_struct(stringify!($ty), &self.0)
                    }
                }
            }

            impl<'de> serde::Deserialize<'de> for $ty {
                fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
                where D: serde::Deserializer<'de> {
                    #[doc(hidden)]
                    struct Visitor<'de> {
                        marker: PhantomData<$ty>,
                        lifetime: PhantomData<&'de ()>,
                    }
                    impl<'de> serde::de::Visitor<'de> for Visitor<'de> {
                        type Value = $ty;

                        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                            fmt::Formatter::write_str(formatter, concat!("tuple struct ", stringify!($ty)))
                        }

                        fn visit_newtype_struct<E>(self, __e: E) -> Result<Self::Value, E::Error>
                        where E: serde::Deserializer<'de> {
                            let __field0: $inner_ty = match (<$inner_ty as serde::Deserialize>::deserialize(__e)) {
                                Ok(__val) => __val,
                                Err(__err) => {
                                    return Err(__err);
                                },
                            };
                            Ok($ty(__field0))
                        }

                        fn visit_seq<A>(self, mut __seq: A) -> Result<Self::Value, A::Error>
                        where A: serde::de::SeqAccess<'de> {
                            let __field0 = match match (serde::de::SeqAccess::next_element::<$inner_ty>(&mut __seq)) {
                                Ok(__val) => __val,
                                Err(__err) => {
                                    return Err(__err);
                                },
                            } {
                                Some(__value) => __value,
                                None => {
                                    return Err(serde::de::Error::invalid_length(
                                        0usize,
                                        &concat!("tuple struct ", stringify!($ty), " with 1 element"),
                                    ));
                                },
                            };
                            if serde::de::SeqAccess::next_element::<serde::de::IgnoredAny>(&mut __seq)?.is_some() {
                                return Err(serde::de::Error::invalid_length(
                                    2usize,
                                    &concat!("tuple struct ", stringify!($ty), " with 1 element"),
                                ));
                            }
                            Ok($ty(__field0))
                        }

                        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
                        where E: Error {
                            <$ty>::from_str(v).map_err(|_| Error::custom(concat!("Invalid ", stringify!($ty))))
                        }
                    }
                    if deserializer.is_human_readable() {
                        deserializer.deserialize_str(Visitor {
                            marker: PhantomData::<$ty>,
                            lifetime: PhantomData,
                        })
                    } else {
                        deserializer.deserialize_newtype_struct(stringify!($ty), Visitor {
                            marker: PhantomData::<$ty>,
                            lifetime: PhantomData,
                        })
                    }
                }
            }
        }
    };
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::SeqAccess, forward_to_deserialize_any};
    use tari_template_abi::rust::fmt;

    use crate::{ComponentAddress, ObjectKey, ResourceAddress, VaultId};

    #[derive(Debug, PartialEq, Eq)]
    struct TestError;

    impl fmt::Display for TestError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("test serde error")
        }
    }

    impl core::error::Error for TestError {}

    impl serde::ser::Error for TestError {
        fn custom<T: fmt::Display>(_msg: T) -> Self {
            Self
        }
    }

    impl serde::de::Error for TestError {
        fn custom<T: fmt::Display>(_msg: T) -> Self {
            Self
        }
    }

    struct CaptureNewtypeName;

    impl Serializer for CaptureNewtypeName {
        type Error = TestError;
        type Ok = &'static str;
        type SerializeMap = serde::ser::Impossible<Self::Ok, Self::Error>;
        type SerializeSeq = serde::ser::Impossible<Self::Ok, Self::Error>;
        type SerializeStruct = serde::ser::Impossible<Self::Ok, Self::Error>;
        type SerializeStructVariant = serde::ser::Impossible<Self::Ok, Self::Error>;
        type SerializeTuple = serde::ser::Impossible<Self::Ok, Self::Error>;
        type SerializeTupleStruct = serde::ser::Impossible<Self::Ok, Self::Error>;
        type SerializeTupleVariant = serde::ser::Impossible<Self::Ok, Self::Error>;

        fn is_human_readable(&self) -> bool {
            false
        }

        fn serialize_newtype_struct<T: ?Sized + Serialize>(
            self,
            name: &'static str,
            _value: &T,
        ) -> Result<Self::Ok, Self::Error> {
            Ok(name)
        }

        fn serialize_bool(self, _: bool) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_i8(self, _: i8) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_i16(self, _: i16) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_i32(self, _: i32) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_i64(self, _: i64) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_u8(self, _: u8) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_u16(self, _: u16) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_u32(self, _: u32) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_u64(self, _: u64) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_f32(self, _: f32) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_f64(self, _: f64) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_char(self, _: char) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_str(self, _: &str) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_unit_variant(self, _: &'static str, _: u32, _: &'static str) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_newtype_variant<T: ?Sized + Serialize>(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: &T,
        ) -> Result<Self::Ok, Self::Error> {
            Err(TestError)
        }

        fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
            Err(TestError)
        }

        fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
            Err(TestError)
        }

        fn serialize_tuple_struct(
            self,
            _: &'static str,
            _: usize,
        ) -> Result<Self::SerializeTupleStruct, Self::Error> {
            Err(TestError)
        }

        fn serialize_tuple_variant(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: usize,
        ) -> Result<Self::SerializeTupleVariant, Self::Error> {
            Err(TestError)
        }

        fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
            Err(TestError)
        }

        fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct, Self::Error> {
            Err(TestError)
        }

        fn serialize_struct_variant(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: usize,
        ) -> Result<Self::SerializeStructVariant, Self::Error> {
            Err(TestError)
        }
    }

    struct BytesDeserializer<'a>(&'a [u8]);

    impl<'de> Deserializer<'de> for BytesDeserializer<'de> {
        type Error = TestError;

        fn is_human_readable(&self) -> bool {
            false
        }

        fn deserialize_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            visitor.visit_borrowed_bytes(self.0)
        }

        fn deserialize_newtype_struct<V: serde::de::Visitor<'de>>(
            self,
            _name: &'static str,
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            visitor.visit_newtype_struct(self)
        }

        forward_to_deserialize_any! {
            bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf
            option unit unit_struct seq tuple tuple_struct map struct enum identifier ignored_any
        }
    }

    struct SeqOfBytes<'a> {
        items: &'a [&'a [u8]],
        idx: usize,
    }

    impl<'de> SeqAccess<'de> for SeqOfBytes<'de> {
        type Error = TestError;

        fn next_element_seed<T: serde::de::DeserializeSeed<'de>>(
            &mut self,
            seed: T,
        ) -> Result<Option<T::Value>, Self::Error> {
            let Some(&item) = self.items.get(self.idx) else {
                return Ok(None);
            };
            self.idx += 1;
            seed.deserialize(BytesDeserializer(item)).map(Some)
        }
    }

    impl<'de> Deserializer<'de> for SeqOfBytes<'de> {
        type Error = TestError;

        fn is_human_readable(&self) -> bool {
            false
        }

        fn deserialize_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            visitor.visit_seq(self)
        }

        forward_to_deserialize_any! {
            bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf
            option unit unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier ignored_any
        }
    }

    #[test]
    fn non_human_readable_serialize_uses_actual_type_name() {
        let key = ObjectKey::from_array([0x42; ObjectKey::LENGTH]);
        assert_eq!(
            ComponentAddress::new(key).serialize(CaptureNewtypeName).unwrap(),
            "ComponentAddress"
        );
        assert_eq!(
            ResourceAddress::new(key).serialize(CaptureNewtypeName).unwrap(),
            "ResourceAddress"
        );
        assert_eq!(VaultId::new(key).serialize(CaptureNewtypeName).unwrap(), "VaultId");
    }

    #[test]
    fn visit_seq_rejects_trailing_elements() {
        let key_bytes = [0x42u8; ObjectKey::LENGTH];
        let expected = ComponentAddress::new(ObjectKey::from_array(key_bytes));

        let one = [&key_bytes[..]];
        let decoded = ComponentAddress::deserialize(SeqOfBytes { items: &one, idx: 0 }).unwrap();
        assert_eq!(decoded, expected);

        let two = [&key_bytes[..], &key_bytes[..]];
        assert!(ComponentAddress::deserialize(SeqOfBytes { items: &two, idx: 0 }).is_err());
    }
}
