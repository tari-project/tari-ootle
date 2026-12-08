//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use bounded_vec::BoundedVec;
pub use bounded_vec::BoundedVecOutOfBounds;
use indexmap::IndexMap;
use tari_bor::{Deserialize, Serialize};

use crate::{NumPreshards, ShardGroup, StateVersion, shard::Shard};

/// Maximum number of shards is one more than the maximum number of presharding options to allow for the global shard
pub(crate) const MAX_SHARDS: usize = NumPreshards::MAX_SHARD.as_u32() as usize + 1;

type BoundedVersionVec = BoundedVec<StateVersion, 1, MAX_SHARDS>;

/// The state versions for each shard that maps each shard managed by the ShardGroup (including the
/// global shard) to a state version.
///
/// For example, if the ShardGroup is [1, 3], the state versions will contain 4
/// elements. The first element is always the global shard (shard 0) version. The second element is the state
/// version for shard 1, third is shard 2, and forth is shard 3.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(transparent)]
pub struct ShardStateVersions {
    #[cfg_attr(feature = "ts", ts(type = "number[]"))]
    inner: BoundedVersionVec,
}

impl<C> minicbor::Encode<C> for ShardStateVersions {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        let slice = self.inner.as_slice();
        e.array(slice.len() as u64)?;
        for v in slice {
            v.encode(e, ctx)?;
        }
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for ShardStateVersions {
    fn decode(d: &mut minicbor::Decoder<'b>, ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        let len = d.array()?;
        let vec: Vec<StateVersion> = match len {
            Some(n) => {
                if n == 0 || n > MAX_SHARDS as u64 {
                    return Err(minicbor::decode::Error::message(
                        "ShardStateVersions length out of bounds",
                    ));
                }
                let mut out = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    out.push(StateVersion::decode(d, ctx)?);
                }
                out
            },
            None => {
                let mut out = Vec::new();
                loop {
                    if matches!(d.datatype()?, minicbor::data::Type::Break) {
                        d.skip()?;
                        break;
                    }
                    if out.len() >= MAX_SHARDS {
                        return Err(minicbor::decode::Error::message(
                            "ShardStateVersions length out of bounds",
                        ));
                    }
                    out.push(StateVersion::decode(d, ctx)?);
                }
                out
            },
        };
        Self::from_vec(vec).map_err(|_| minicbor::decode::Error::message("ShardStateVersions length out of bounds"))
    }
}

impl<C> minicbor::CborLen<C> for ShardStateVersions {
    fn cbor_len(&self, ctx: &mut C) -> usize {
        let slice = self.inner.as_slice();
        let n = slice.len() as u64;
        let mut total = <u64 as minicbor::CborLen<C>>::cbor_len(&n, ctx);
        for v in slice {
            total += v.cbor_len(ctx);
        }
        total
    }
}

impl ShardStateVersions {
    pub const MAX_LEN: usize = MAX_SHARDS;

    pub fn genesis(shard_group: ShardGroup) -> Self {
        let start = shard_group.start().as_u32().max(1);
        let end = shard_group.end().as_u32().min(Shard::max().as_u32());
        let non_global = if end >= start { (end - start + 1) as usize } else { 0 };
        Self {
            inner: BoundedVersionVec::try_from(vec![StateVersion::zero(); non_global + 1])
                .expect("1..=MAX_SHARDS length is always within bounds"),
        }
    }

    pub fn from_vec(shard_versions: Vec<StateVersion>) -> Result<Self, BoundedVecOutOfBounds> {
        Ok(Self {
            inner: BoundedVersionVec::from_vec(shard_versions)?,
        })
    }

    pub fn into_vec(self) -> Vec<StateVersion> {
        self.inner.into()
    }

    pub fn get(&self, shard_index: usize) -> Option<StateVersion> {
        self.inner.get(shard_index).copied()
    }

    pub fn get_global(&self) -> StateVersion {
        *self.inner.first()
    }

    pub fn shard_to_index(shard_group: ShardGroup, shard: Shard) -> Option<usize> {
        if shard.is_global() {
            return Some(0);
        }

        if !shard_group.contains_or_global(&shard) {
            return None;
        }
        shard_group.checked_len()?;
        if shard_group.end() > Shard::max() {
            return None;
        }
        let start = shard_group.start().as_u32().max(1);
        let index = shard.as_u32().checked_sub(start)? as usize;
        // + 1 to account for the global shard at index 0
        Some(index + 1)
    }

    pub fn get_by_shard_checked(&self, shard_group: ShardGroup, shard: Shard) -> Option<StateVersion> {
        let index = Self::shard_to_index(shard_group, shard)?;
        self.inner.get(index).copied()
    }

    pub fn convert_to_map(&self, shard_group: ShardGroup) -> IndexMap<Shard, StateVersion> {
        let mut map = IndexMap::with_capacity(self.len());
        let start = shard_group.start().as_u32().max(1);
        for (i, version) in self.as_slice().iter().enumerate() {
            let shard = if i == 0 {
                Shard::global()
            } else {
                let Some(shard_num) = start.checked_add((i - 1) as u32) else {
                    break;
                };
                Shard::from(shard_num)
            };
            map.insert(shard, *version);
        }
        map
    }

    pub fn len(&self) -> usize {
        self.inner.as_slice().len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn as_slice(&self) -> &[StateVersion] {
        self.inner.as_slice()
    }

    pub fn apply_bitmap(mut self, bitmap: Vec<bool>) -> Self {
        if self.len() != bitmap.len() {
            panic!("Length mismatch: expected {} but got {}", self.len(), bitmap.len());
        }

        let inner_mut: &mut [StateVersion] = self.inner.as_mut();
        for (i, _) in bitmap.into_iter().enumerate().filter(|(_, v)| *v) {
            inner_mut[i] = StateVersion::new(inner_mut[i].as_u64().saturating_add(1));
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_gets_by_index() {
        let versions = ShardStateVersions::from_vec(vec![1.into(), 2.into(), 3.into()]).unwrap();
        assert_eq!(versions.get(0), Some(1u64.into()));
        assert_eq!(versions.get(1), Some(2u64.into()));
        assert_eq!(versions.get(2), Some(3u64.into()));
        assert_eq!(versions.get(3), None);
        assert_eq!(versions.len(), 3);
        assert!(!versions.is_empty());
    }

    #[test]
    fn it_gets_by_shard() {
        let v = vec![1u64, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];
        let num_non_global_shards = v.len() as u32 - 1;
        let versions = ShardStateVersions::from_vec(v.into_iter().map(Into::into).collect()).unwrap();
        let shard_group = ShardGroup::new(100, 100 + num_non_global_shards);
        assert_eq!(shard_group.len(), versions.len());
        let v = versions.get_by_shard_checked(shard_group, 0.into()).unwrap();
        assert_eq!(v.as_u64(), 1, "returned incorrect version {v} for global shard");

        for (i, shard) in (100..100 + num_non_global_shards).enumerate() {
            let v = versions
                .get_by_shard_checked(shard_group, shard.into())
                .unwrap_or_else(|| panic!("Shard {} not found", shard));
            assert_eq!(
                v.as_u64(),
                i as u64 + 2,
                "returned incorrect version {v} for shard {}",
                shard
            );
        }
        let v = versions.get_by_shard_checked(shard_group, Shard::from(13));
        assert!(v.is_none());
    }

    #[test]
    fn it_errors_if_more_then_max_shards() {
        let e = ShardStateVersions::from_vec(vec![StateVersion::zero(); MAX_SHARDS + 1]).unwrap_err();
        assert!(matches!(e, BoundedVecOutOfBounds::UpperBoundError { .. }));
    }

    #[test]
    fn it_deserializes_if_serialized_vec_is_within_bounds() {
        let v = vec![1u64, 2, 3];
        let serialized = tari_bor::encode(&v).unwrap();
        let deserialized: ShardStateVersions = tari_bor::decode(&serialized).unwrap();
        assert_eq!(
            deserialized.as_slice(),
            v.into_iter().map(Into::into).collect::<Vec<_>>().as_slice()
        );
    }

    #[test]
    fn it_errors_if_serialized_vec_is_empty() {
        let v = Vec::<u64>::new();
        let serialized = tari_bor::encode(&v).unwrap();
        tari_bor::decode::<ShardStateVersions>(&serialized).unwrap_err();
    }

    #[test]
    fn it_errors_if_serialized_vec_is_too_large() {
        let v = vec![1; MAX_SHARDS + 1];
        let serialized = tari_bor::encode(&v).unwrap();
        tari_bor::decode::<ShardStateVersions>(&serialized).unwrap_err();
    }

    #[test]
    fn minicbor_decode_rejects_oversized_or_empty_array_header_without_allocating() {
        // CBOR array header claiming u64::MAX elements (0x9b followed by 8-byte u64::MAX).
        let huge_header = [0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        minicbor::decode::<ShardStateVersions>(&huge_header).unwrap_err();

        // CBOR empty array (0x80).
        minicbor::decode::<ShardStateVersions>(&[0x80]).unwrap_err();
    }

    #[test]
    fn it_applies_a_bitmap_to_increment_versions() {
        let versions = ShardStateVersions::from_vec(vec![1.into(), 2.into(), 3.into()]).unwrap();
        let bitmap = vec![true, false, true];
        let updated_versions = versions.apply_bitmap(bitmap);

        assert_eq!(updated_versions.get(0), Some(2.into()));
        assert_eq!(updated_versions.get(1), Some(2.into()));
        assert_eq!(updated_versions.get(2), Some(4.into()));
        assert_eq!(updated_versions.len(), 3);
    }

    #[test]
    fn shard_to_index_rejects_shards_beyond_max_shard() {
        let out_of_range = ShardGroup::new_unchecked(1, Shard::max().as_u32() + 1);
        assert_eq!(
            ShardStateVersions::shard_to_index(out_of_range, Shard::from(Shard::max().as_u32() + 1)),
            None
        );
    }

    #[test]
    fn genesis_and_shard_to_index_handle_global_inclusive_shard_group() {
        let full = ShardGroup::new(0, Shard::max().as_u32());
        let genesis = ShardStateVersions::genesis(full);
        assert_eq!(genesis.len(), ShardStateVersions::MAX_LEN);
        assert_eq!(ShardStateVersions::shard_to_index(full, Shard::global()), Some(0));
        assert_eq!(ShardStateVersions::shard_to_index(full, Shard::from(1)), Some(1));
        assert_eq!(
            ShardStateVersions::shard_to_index(full, Shard::max()),
            Some(Shard::max().as_u32() as usize)
        );
    }

    #[test]
    fn convert_to_map_preserves_global_shard_for_zero_based_group() {
        let versions = ShardStateVersions::from_vec(vec![10.into(), 20.into(), 30.into()]).unwrap();
        let map = versions.convert_to_map(ShardGroup::new(0, 2));
        assert_eq!(map.len(), 3);
        assert_eq!(map.get(&Shard::global()), Some(&StateVersion::new(10)));
        assert_eq!(map.get(&Shard::from(1)), Some(&StateVersion::new(20)));
        assert_eq!(map.get(&Shard::from(2)), Some(&StateVersion::new(30)));
    }

    #[test]
    fn apply_bitmap_saturates_at_u64_max() {
        let versions = ShardStateVersions::from_vec(vec![StateVersion::new(u64::MAX)]).unwrap();
        let updated = versions.apply_bitmap(vec![true]);
        assert_eq!(updated.get(0), Some(StateVersion::new(u64::MAX)));
    }
}
