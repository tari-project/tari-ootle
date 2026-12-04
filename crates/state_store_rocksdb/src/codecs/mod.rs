//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

mod bytes;
mod column;
mod minicbor;
mod misc;
#[macro_use]
mod prefixed;
mod public_key;
mod serde_bridge_codec;
mod shard_group;
mod small_bytes;
mod state_tree;
mod substate_id;
mod tuple;
mod versioned;

use std::io;

pub use bytes::*;
pub use column::*;
pub use minicbor::*;
pub use misc::*;
pub use prefixed::*;
pub use public_key::*;
pub use serde_bridge_codec::*;
pub use shard_group::ShardGroupCodec;
pub use state_tree::*;
pub use substate_id::*;
pub use versioned::*;

use crate::error::RocksDbStorageError;

/// When the key is smaller than 100 bytes, it will be stack-allocated. Otherwise, it will be heap-allocated.
pub type EncodeVec = small_bytes::SmallBytes<100>;

pub trait DbCodec<T>: DbEncoder<T> + DbDecoder<T> {}

impl<T, C> DbCodec<T> for C where C: DbEncoder<T> + DbDecoder<T> {}

pub trait DbEncoder<T> {
    fn encode_len(&self, value: &T) -> Result<usize, RocksDbStorageError>;
    fn encode_into<W: io::Write>(&self, value: &T, writer: &mut W) -> Result<(), RocksDbStorageError>;
    fn encode(&self, value: &T) -> Result<EncodeVec, RocksDbStorageError> {
        let len = self.encode_len(value)?;
        if len <= EncodeVec::FIXED_SIZE {
            let mut buf = EncodeVec::make_stack_buf();
            let mut slice = &mut buf[..len];
            self.encode_into(value, &mut slice)?;
            if !slice.is_empty() {
                let written = len - slice.len();
                return Err(RocksDbStorageError::EncodeError {
                    source: anyhow::anyhow!(
                        "DbEncoder::encode_into for {} wrote {written} bytes, but encode_len reported {len}",
                        std::any::type_name::<T>(),
                    ),
                });
            }
            return Ok(EncodeVec::from_buf_and_len(buf, len));
        }

        let mut buf = Vec::with_capacity(len);
        self.encode_into(value, &mut buf)?;
        if buf.len() != len {
            return Err(RocksDbStorageError::EncodeError {
                source: anyhow::anyhow!(
                    "DbEncoder::encode_into for {} wrote {} bytes, but encode_len reported {len}",
                    std::any::type_name::<T>(),
                    buf.len(),
                ),
            });
        }
        Ok(EncodeVec::from_vec(buf))
    }
}

pub trait DbDecoder<T> {
    /// Decode a value from the front of `bytes`, returning the value together with
    /// the number of bytes consumed. Composable codecs (e.g. tuples) chain by
    /// advancing the slice past the returned length.
    fn decode(&self, bytes: &[u8]) -> Result<(T, usize), RocksDbStorageError>;

    /// Decode and assert that the entire slice was consumed.
    fn decode_exact(&self, bytes: &[u8]) -> Result<T, RocksDbStorageError> {
        let (value, consumed) = self.decode(bytes)?;
        if consumed != bytes.len() {
            return Err(RocksDbStorageError::MalformedData {
                operation: "decode_exact",
                details: format!(
                    "trailing {} bytes after decoding type {}",
                    bytes.len() - consumed,
                    std::any::type_name::<T>(),
                ),
            });
        }
        Ok(value)
    }
}

pub type DefaultCodec<T> = Minicbor<T>;
pub type DefaultVersionedCodec<T> = VersionedCodec<DefaultCodec<T>, T>;

#[cfg(test)]
mod tests {
    use super::*;

    struct MismatchedLenCodec {
        reported_len: usize,
        actual_len: usize,
    }

    impl DbEncoder<()> for MismatchedLenCodec {
        fn encode_len(&self, _value: &()) -> Result<usize, RocksDbStorageError> {
            Ok(self.reported_len)
        }

        fn encode_into<W: io::Write>(&self, _value: &(), writer: &mut W) -> Result<(), RocksDbStorageError> {
            writer
                .write_all(&vec![0xAB; self.actual_len])
                .map_err(|source| RocksDbStorageError::EncodeError { source: source.into() })
        }
    }

    #[test]
    fn encode_rejects_mismatched_encode_len_on_stack_and_heap_paths() {
        // Stack path: under-reported encode_len previously wrote past `len` into the 100-byte buffer and truncated.
        let under_stack = MismatchedLenCodec {
            reported_len: 4,
            actual_len: 8,
        };
        assert!(under_stack.encode(&()).is_err());

        // Stack path: over-reported encode_len previously zero-padded trailing bytes up to `len`.
        let over_stack = MismatchedLenCodec {
            reported_len: 8,
            actual_len: 4,
        };
        assert!(over_stack.encode(&()).is_err());

        // Heap path: under-reported encode_len (> FIXED_SIZE).
        let under_heap = MismatchedLenCodec {
            reported_len: EncodeVec::FIXED_SIZE + 10,
            actual_len: EncodeVec::FIXED_SIZE + 14,
        };
        assert!(under_heap.encode(&()).is_err());

        // Heap path: over-reported encode_len (> FIXED_SIZE).
        let over_heap = MismatchedLenCodec {
            reported_len: EncodeVec::FIXED_SIZE + 14,
            actual_len: EncodeVec::FIXED_SIZE + 10,
        };
        assert!(over_heap.encode(&()).is_err());
    }
}
