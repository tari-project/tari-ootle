//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use ootle_network::Network;
use serde::{Deserialize, Serialize};
use tari_engine_types::ProtocolVersion;
use tari_epoch_manager::{EpochManagerError, EpochManagerReader};
use tari_ootle_common_types::{Epoch, NumPreshards, ValidatorSetHash, committee::Committee, optional::Optional};
use tari_state_tree::ValidatorSetTree;

use crate::network_state_sync::error::NetworkStateSyncError;

/// The latest validator set a quorum-signed checkpoint committed to: `hash`, for `epoch`, named by the checkpoint of
/// the epoch before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RatifiedValidatorSet {
    pub epoch: Epoch,
    pub hash: ValidatorSetHash,
}

/// Decides which epochs' validator sets, as this indexer assigned them, the network's own checkpoints vouch for.
///
/// The epoch oracle alone decides the set this indexer assigns to an epoch. A checkpoint is signed by the set of the
/// epoch it ends and names the set of the next, so each ratified set vouches for the one after it. A set that differs
/// from the last ratified one stays unratified, along with everything it signs, until the checkpoint that names it is
/// verified.
#[derive(Debug, Clone)]
pub struct ValidatorSetRatifier<TEpochManager> {
    network: Network,
    num_preshards: NumPreshards,
    epoch_manager: TEpochManager,
}

impl<TEpochManager: EpochManagerReader> ValidatorSetRatifier<TEpochManager> {
    pub fn new(network: Network, num_preshards: NumPreshards, epoch_manager: TEpochManager) -> Self {
        Self {
            network,
            num_preshards,
            epoch_manager,
        }
    }

    /// Whether `epoch`'s validator set is ratified, given the `last` one that is. Epochs before `last` are. A later one
    /// is only if its committees are the same as those of `last`, so an epoch that ends without a checkpoint changes
    /// nothing while the set stays the same. Every set is while there is no `last` to compare with.
    pub async fn is_ratified(
        &self,
        last: Option<RatifiedValidatorSet>,
        epoch: Epoch,
    ) -> Result<bool, EpochManagerError> {
        let Some(last) = last else {
            return Ok(true);
        };
        if epoch < last.epoch {
            return Ok(true);
        }
        Ok(self.hash_committees_as_of(epoch, last.epoch).await? == last.hash)
    }

    /// The last ratified validator set after a quorum-signed checkpoint of `checkpoint_epoch` that commits to
    /// `next_set` for the epoch after it, given the `last` one before. Fails if the set that signed the checkpoint is
    /// not ratified itself.
    pub async fn ratify(
        &self,
        last: Option<RatifiedValidatorSet>,
        checkpoint_epoch: Epoch,
        next_set: Option<ValidatorSetHash>,
    ) -> Result<Option<RatifiedValidatorSet>, NetworkStateSyncError> {
        if let Some(ratified) = last &&
            !self.is_ratified(last, checkpoint_epoch).await?
        {
            return Err(NetworkStateSyncError::UnratifiedCheckpointSigners {
                epoch: checkpoint_epoch,
                ratified_epoch: ratified.epoch,
            });
        }
        let next_epoch = checkpoint_epoch + Epoch(1);
        match next_set {
            Some(hash) if last.is_none_or(|last| last.epoch < next_epoch) => Ok(Some(RatifiedValidatorSet {
                epoch: next_epoch,
                hash,
            })),
            _ => Ok(last),
        }
    }

    /// The [`ValidatorSetHash`] that `epoch`'s committees would have if they were those of `as_of`.
    ///
    /// The hash commits to its epoch and that epoch's protocol version, so the hashes of two epochs differ even when
    /// their committees are the same. Hashing both as of one epoch makes them comparable.
    async fn hash_committees_as_of(&self, epoch: Epoch, as_of: Epoch) -> Result<ValidatorSetHash, EpochManagerError> {
        let version = ProtocolVersion::at(self.network, as_of);
        let num_committees = self.epoch_manager.get_num_committees(epoch).await?;
        let mut leaves = Vec::new();
        for shard_group in self.num_preshards.all_shard_groups_iter(num_committees) {
            let committee = self
                .epoch_manager
                .get_committee_by_shard_group(epoch, shard_group)
                .await
                .optional()?;
            // The epoch manager reports a shard group that no validator is assigned to as not found, and the set
            // commits to its empty committee.
            let leaf = match committee {
                Some(committee) => committee.calculate_validator_set_leaf_hash(version, &shard_group),
                None => {
                    Committee::<TEpochManager::Addr>::empty().calculate_validator_set_leaf_hash(version, &shard_group)
                },
            }
            .map_err(|source| EpochManagerError::InvalidValidatorSetCommittee {
                epoch,
                shard_group,
                source,
            })?;
            leaves.push((shard_group, leaf));
        }
        let tree = ValidatorSetTree::build(self.network, as_of, self.num_preshards, leaves)
            .map_err(|source| EpochManagerError::ValidatorSetTree { epoch, source })?;
        Ok(tree.hash())
    }
}

#[cfg(test)]
mod tests {
    use ootle_byte_type::ToByteType;
    use tari_crypto::{
        keys::PublicKey,
        ristretto::{RistrettoPublicKey, RistrettoSecretKey},
    };
    use tari_epoch_manager::service::EpochManagerHandle;
    use tari_ootle_p2p::PeerAddress;
    use tari_template_lib_types::crypto::RistrettoPublicKeyBytes;

    use super::*;
    use crate::network_state_sync::scripted_epochs::{ScriptedEpochs, ScriptedValidator};

    const NETWORK: Network = Network::LocalNet;
    const NUM_PRESHARDS: NumPreshards = NumPreshards::P256;

    /// Scripted epochs of two validators to a committee, with a ratifier of their sets.
    struct Epochs {
        scripted: ScriptedEpochs,
        ratifier: ValidatorSetRatifier<EpochManagerHandle<PeerAddress>>,
    }

    impl Epochs {
        fn new() -> Self {
            let scripted = ScriptedEpochs::new(NETWORK, NUM_PRESHARDS, 2);
            Self {
                ratifier: ValidatorSetRatifier::new(NETWORK, NUM_PRESHARDS, scripted.epoch_manager.clone()),
                scripted,
            }
        }

        /// Moves to the next epoch with `validators` as its set, each named by its shard key.
        async fn next(&mut self, validators: &[u8]) -> Epoch {
            let validators = validators
                .iter()
                .map(|&n| ScriptedValidator {
                    public_key: public_key(n),
                    shard_key: n,
                })
                .collect::<Vec<_>>();
            self.scripted.next(&validators).await
        }

        async fn set_hash(&self, epoch: Epoch) -> ValidatorSetHash {
            self.scripted.set_hash(epoch).await
        }

        /// Applies the checkpoint that ends `epoch`, naming the set this indexer assigned to the next one.
        async fn checkpoint(
            &self,
            last: Option<RatifiedValidatorSet>,
            epoch: Epoch,
        ) -> Result<Option<RatifiedValidatorSet>, NetworkStateSyncError> {
            let next_set = self.set_hash(epoch + Epoch(1)).await;
            self.ratifier.ratify(last, epoch, Some(next_set)).await
        }

        async fn is_ratified(&self, last: Option<RatifiedValidatorSet>, epoch: Epoch) -> bool {
            self.ratifier.is_ratified(last, epoch).await.unwrap()
        }
    }

    fn public_key(n: u8) -> RistrettoPublicKeyBytes {
        RistrettoPublicKey::from_secret_key(&RistrettoSecretKey::from(u64::from(n) + 1)).to_byte_type()
    }

    const SET: &[u8] = &[10, 20, 200, 210];
    const JOINED: &[u8] = &[10, 20, 200, 210, 220];
    const REPLACED: &[u8] = &[30, 40, 230, 240];

    /// Epochs 1 and 2 of [`SET`], with the checkpoint of epoch 1 applied.
    async fn ratified_epochs() -> (Epochs, Option<RatifiedValidatorSet>) {
        let mut epochs = Epochs::new();
        let first = epochs.next(SET).await;
        epochs.next(SET).await;
        let last = epochs.checkpoint(None, first).await.unwrap();
        assert_eq!(last.unwrap().epoch, Epoch(2));
        (epochs, last)
    }

    fn is_unratified(result: &Result<Option<RatifiedValidatorSet>, NetworkStateSyncError>) -> bool {
        matches!(result, Err(NetworkStateSyncError::UnratifiedCheckpointSigners { .. }))
    }

    #[tokio::test]
    async fn an_epochs_committees_hash_as_of_it_to_the_hash_the_epoch_manager_committed_them_to() {
        let mut epochs = Epochs::new();
        // The second set leaves the upper shard group without a validator
        for (validators, num_committees) in [(SET, 2), (&[10, 20, 30, 40], 2), (&[10], 1)] {
            let epoch = epochs.next(validators).await;
            assert_eq!(
                epochs.scripted.epoch_manager.get_num_committees(epoch).await.unwrap(),
                num_committees
            );
            let hash = epochs.ratifier.hash_committees_as_of(epoch, epoch).await.unwrap();
            assert_eq!(hash, epochs.set_hash(epoch).await, "{validators:?}");
        }
    }

    #[tokio::test]
    async fn every_set_is_ratified_until_a_checkpoint_commits_to_one() {
        let mut epochs = Epochs::new();
        for validators in [SET, REPLACED] {
            let epoch = epochs.next(validators).await;
            assert!(epochs.is_ratified(None, epoch).await);
        }
    }

    #[tokio::test]
    async fn a_changed_set_stays_unratified_in_later_epochs_while_its_checkpoint_is_withheld() {
        let (mut epochs, last) = ratified_epochs().await;

        let changed = epochs.next(REPLACED).await;
        assert!(!epochs.is_ratified(last, changed).await);

        let later = epochs.next(REPLACED).await;
        assert!(!epochs.is_ratified(last, later).await);
        // The checkpoint the changed set signs for itself commits to the set this indexer assigned
        let result = epochs.checkpoint(last, changed).await;
        assert!(is_unratified(&result), "{result:?}");
    }

    #[tokio::test]
    async fn a_changed_set_is_ratified_by_the_checkpoint_that_commits_to_it() {
        for changed_set in [JOINED, &SET[1..], REPLACED] {
            let (mut epochs, last) = ratified_epochs().await;
            let changed = epochs.next(changed_set).await;
            let later = epochs.next(changed_set).await;
            assert!(!epochs.is_ratified(last, changed).await);

            let last = epochs.checkpoint(last, Epoch(2)).await.unwrap();

            assert!(epochs.is_ratified(last, changed).await);
            assert!(epochs.is_ratified(last, later).await);
            let last = epochs.checkpoint(last, changed).await.unwrap();
            assert_eq!(last.unwrap().epoch, later);
        }
    }

    #[tokio::test]
    async fn an_unchanged_set_stays_ratified_through_epochs_without_a_checkpoint() {
        let (mut epochs, last) = ratified_epochs().await;
        let without_checkpoint = epochs.next(SET).await;
        let next = epochs.next(SET).await;
        assert_ne!(epochs.set_hash(without_checkpoint).await, epochs.set_hash(next).await);

        assert!(epochs.is_ratified(last, without_checkpoint).await);
        assert!(epochs.is_ratified(last, next).await);
        let last = epochs.checkpoint(last, without_checkpoint).await.unwrap();
        assert_eq!(last.unwrap().epoch, next);
    }

    /// Shard groups sync their checkpoints independently, so one can be behind the epoch another ratified.
    #[tokio::test]
    async fn an_earlier_checkpoint_leaves_the_last_ratified_set_in_place() {
        let (mut epochs, last) = ratified_epochs().await;
        epochs.next(JOINED).await;
        let last = epochs.checkpoint(last, Epoch(2)).await.unwrap();

        assert_eq!(epochs.checkpoint(last, Epoch(1)).await.unwrap(), last);
        assert_eq!(epochs.checkpoint(last, Epoch(2)).await.unwrap(), last);
    }
}
