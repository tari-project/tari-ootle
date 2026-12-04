//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use log::*;
use tari_consensus_types::{HighTc, SignedMessage, TcSignatures, TimeoutCertificate, TimeoutVote, Vote};
use tari_ootle_common_types::{Epoch, NodeHeight, VotePower, committee::Committee};
use tari_ootle_storage::{StateStore, global::models::ValidatorNode};
use tari_ootle_transaction::Network;
use tari_sidechain::SignerBitmap;
use tari_template_lib_types::crypto::RistrettoPublicKeyBytes;

use super::collector::{DuplicateVoteDetected, VoteCollector};
use crate::{
    hotstuff::{epoch_state::EpochState, error::HotStuffError, vote_collector::helpers::check_eligibility},
    tracing::TraceTimer,
    traits::{CertificateStore, ConsensusSpec, ValidatorSignatureVerifierService},
    validations::signed_vote::SignedTimeoutVote,
};

const LOG_TARGET: &str = "tari::ootle::consensus::hotstuff::timeout_collector";

/// Maximum number of distinct timeout views buffered per committee signer at once.
///
/// While a committee lacks quorum, `current_height` stands still as each leader timeout advances
/// `next_timeout_height`, so a fixed lookahead window relative to `current_height` eventually drops every
/// peer's NEWVIEW and prevents recovery. Bounding by signer instead caps total buffered timeout votes at
/// `committee.len() * MAX_TIMEOUT_VOTES_PER_SENDER` while allowing recovery after arbitrarily long stalls.
pub const MAX_TIMEOUT_VOTES_PER_SENDER: usize = 128;

/// What one timeout vote completed in a [`TimeoutVoteCollector`].
#[derive(Debug, Default)]
pub struct CollectedTimeoutVote {
    /// The certificate for the vote's view, formed from votes whose `high_pc_height` claims were checked against
    /// the certificate they came with. Only this certificate may be proposed on.
    pub certificate: Option<(TimeoutCertificate, HighTc)>,
    pub pacing: PacingTimeoutVotes,
}

/// What the timeout votes counted for pacing show about the committee's view.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PacingTimeoutVotes {
    /// The vote's view, when this vote brought the signers that timed it out to a quorum.
    pub timed_out_view: Option<NodeHeight>,
    /// The highest view that more than the committee's tolerated faulty power has timed out, by each signer's highest
    /// held vote. At least one correct member has named this view or a higher one.
    pub joinable_view: Option<NodeHeight>,
    /// The vote is signed differently from the one already held from its signer for its view. A member re-sending
    /// its vote sends it identically, so a differently signed copy is a vote the member signed again.
    pub duplicates_held_vote: bool,
}

/// Counts leader timeout votes in two stores.
///
/// - Certified votes arrive in a NEWVIEW at the leader of the view they name, together with the certificate their
///   `high_pc_height` claims. They form the [`TimeoutCertificate`] that leader proposes on, and a block's justify must
///   reach the highest claim in it.
/// - Every timeout vote, certified or not, is counted for pacing: a quorum of them tells any member that the view timed
///   out. A vote outside a NEWVIEW carries no certificate, so its claim is unchecked and it never enters a certificate
///   that is proposed on.
#[derive(Clone)]
pub struct TimeoutVoteCollector<TConsensusSpec: ConsensusSpec> {
    network: Network,
    certified_votes: VoteCollector<TimeoutVote>,
    pacing_votes: VoteCollector<TimeoutVote>,
    store: TConsensusSpec::StateStore,
    epoch_manager: TConsensusSpec::EpochManager,
    vote_signer_service: TConsensusSpec::SignerService,
}

impl<TConsensusSpec> TimeoutVoteCollector<TConsensusSpec>
where TConsensusSpec: ConsensusSpec
{
    pub fn new(
        network: Network,
        store: TConsensusSpec::StateStore,
        epoch_manager: TConsensusSpec::EpochManager,
        vote_signer_service: TConsensusSpec::SignerService,
    ) -> Self {
        Self {
            network,
            store,
            certified_votes: VoteCollector::with_per_sender_limit(MAX_TIMEOUT_VOTES_PER_SENDER),
            pacing_votes: VoteCollector::with_per_sender_limit(MAX_TIMEOUT_VOTES_PER_SENDER),
            epoch_manager,
            vote_signer_service,
        }
    }

    /// Collects a vote whose `high_pc_height` claim the caller checked against the certificate it came with.
    pub async fn check_and_collect_vote(
        &self,
        from: TConsensusSpec::Addr,
        current_height: NodeHeight,
        epoch_state: &EpochState<TConsensusSpec::Addr>,
        vote: TimeoutVote,
    ) -> Result<CollectedTimeoutVote, HotStuffError> {
        let _timer = TraceTimer::debug(LOG_TARGET, "check_and_collect_vote (TimeoutVote)");
        let Some(sender_vn) = self.check_vote(from, current_height, epoch_state, &vote).await? else {
            return Ok(CollectedTimeoutVote::default());
        };

        // A member waiting on a stalled view re-signs its `to_leader` NEWVIEW vote when it learns a higher
        // certificate, while keeping `to_members` unchanged. Because the caller has verified the accompanying
        // `high_pc` certificate (and answers from `answer_member_behind` never arrive as NEWVIEWs), a higher
        // `high_pc_height` supersedes the held vote in both stores: any certificate formed from this view reflects
        // the higher claim, and subsequent re-sends of the upgraded NEWVIEW are not mistaken for answers.
        let pacing = self
            .count_pacing_vote(&sender_vn, current_height, epoch_state, vote.clone(), true)
            .await;

        let current_epoch = epoch_state.epoch();
        let height = vote.height;
        let result = self
            .certified_votes
            .collect_vote_replacing(
                &sender_vn,
                current_epoch,
                current_height,
                vote,
                epoch_state.local_committee(),
                has_higher_high_pc,
            )
            .await;

        let certificate = match result {
            Ok(Some(quorum_votes)) => {
                let new_tc =
                    create_timeout_certificate(epoch_state.local_committee(), current_epoch, height, &quorum_votes)?;
                let high_tc = self.store.with_write_tx(|tx| new_tc.update_highest(tx))?;
                if new_tc.calculate_id() == *high_tc.id() {
                    info!(target: LOG_TARGET, "🕒️ New HIGH {}", new_tc);
                } else {
                    info!(target: LOG_TARGET, "❓️ New TC from votes {} but it is not the highest TC {}", new_tc, high_tc);
                }
                Some((new_tc, high_tc))
            },
            Ok(None) => {
                debug!(target: LOG_TARGET, "🟡 No quorum reached yet for TimeoutVote at height {}", height);
                None
            },
            Err(duplicate) => {
                log_duplicate(&duplicate);
                None
            },
        };

        Ok(CollectedTimeoutVote { certificate, pacing })
    }

    /// Counts a vote that arrived without the certificate its `high_pc_height` claims.
    pub async fn check_and_count_vote(
        &self,
        from: TConsensusSpec::Addr,
        current_height: NodeHeight,
        epoch_state: &EpochState<TConsensusSpec::Addr>,
        vote: TimeoutVote,
    ) -> Result<PacingTimeoutVotes, HotStuffError> {
        let _timer = TraceTimer::debug(LOG_TARGET, "check_and_count_vote (TimeoutVote)");
        let Some(sender_vn) = self.check_vote(from, current_height, epoch_state, &vote).await? else {
            return Ok(PacingTimeoutVotes::default());
        };
        Ok(self
            .count_pacing_vote(&sender_vn, current_height, epoch_state, vote, false)
            .await)
    }

    /// The highest view `public_key` has timed out in `epoch`, among the timeout votes held from it.
    pub async fn highest_timed_out_view_of(
        &self,
        epoch: Epoch,
        public_key: &RistrettoPublicKeyBytes,
    ) -> Option<NodeHeight> {
        self.pacing_votes.highest_view_of(epoch, public_key).await
    }

    /// The registered validator that signed `vote`, once the vote is known to be from a local committee member,
    /// for the current epoch and correctly signed. `None` for a vote behind the current view.
    async fn check_vote(
        &self,
        from: TConsensusSpec::Addr,
        current_height: NodeHeight,
        epoch_state: &EpochState<TConsensusSpec::Addr>,
        vote: &TimeoutVote,
    ) -> Result<Option<ValidatorNode<TConsensusSpec::Addr>>, HotStuffError> {
        debug!(
            target: LOG_TARGET,
            "📬 Validating timeout vote message from {from}: {vote}"
        );

        let current_epoch = epoch_state.epoch();

        // Check epoch and lower view bound before querying epoch_manager or verifying the signature.
        // Upper buffering is bounded per signer by `MAX_TIMEOUT_VOTES_PER_SENDER` rather than a fixed lookahead
        // window around `current_height`, which stands still while a committee lacks quorum.
        check_timeout_vote_epoch(current_epoch, vote)?;
        if vote.height < current_height {
            debug!(
                target: LOG_TARGET,
                "🗑️ Discarding {} from {}: it is behind our current view {}/{}",
                vote,
                from,
                current_epoch,
                current_height
            );
            return Ok(None);
        }

        let sender_vn =
            check_eligibility::<TConsensusSpec, _>(&self.epoch_manager, from, vote, epoch_state.local_committee_info())
                .await?;
        self.validate_vote(current_epoch, vote)?;
        Ok(Some(sender_vn))
    }

    async fn count_pacing_vote(
        &self,
        sender_vn: &ValidatorNode<TConsensusSpec::Addr>,
        current_height: NodeHeight,
        epoch_state: &EpochState<TConsensusSpec::Addr>,
        vote: TimeoutVote,
        replace_higher_high_pc: bool,
    ) -> PacingTimeoutVotes {
        let epoch = epoch_state.epoch();
        let committee = epoch_state.local_committee();
        let height = vote.height;
        let supersedes = if replace_higher_high_pc {
            has_higher_high_pc
        } else {
            |_: &TimeoutVote, _: &TimeoutVote| false
        };
        let (timed_out_view, duplicates_held_vote) = match self
            .pacing_votes
            .collect_vote_replacing(sender_vn, epoch, current_height, vote, committee, supersedes)
            .await
        {
            Ok(Some(_)) => {
                info!(target: LOG_TARGET, "🕒️ A quorum of the committee timed out view {epoch}/{height}");
                (Some(height), false)
            },
            Ok(None) => (None, false),
            Err(duplicate) => {
                log_duplicate(&duplicate);
                (None, true)
            },
        };
        let joinable_view = self
            .pacing_votes
            .highest_view_held_by(
                epoch,
                committee,
                committee.max_failures().saturating_add(VotePower::of(1)),
            )
            .await;
        PacingTimeoutVotes {
            timed_out_view,
            joinable_view,
            duplicates_held_vote,
        }
    }

    fn validate_vote(&self, current_epoch: Epoch, vote: &TimeoutVote) -> Result<(), HotStuffError> {
        check_timeout_vote_epoch(current_epoch, vote)?;

        let signed_vote = SignedTimeoutVote {
            message: vote.to_message(self.network),
            signature: &vote.signature,
        };
        if !self.vote_signer_service.verify(&signed_vote) {
            return Err(HotStuffError::InvalidVoteSignature {
                signer_public_key: *vote.public_key(),
            });
        }

        Ok(())
    }
}

fn has_higher_high_pc(held: &TimeoutVote, incoming: &TimeoutVote) -> bool {
    incoming.high_pc_height > held.high_pc_height
}

/// Not equivocation, and no evidence can be built from it: a timeout vote signs its view and the height of the
/// certificate its signer holds, and the vote store buckets it under that view, so two votes from one signer differ
/// at most in that height or the signature's nonce. Re-signing one view is something an honest node does, for
/// instance after a restart loses the in-memory record of the NEWVIEW it last sent.
fn log_duplicate(duplicate: &DuplicateVoteDetected<TimeoutVote>) {
    warn!(target: LOG_TARGET, "❌ {}", duplicate);
}

fn check_timeout_vote_epoch(current_epoch: Epoch, vote: &TimeoutVote) -> Result<(), HotStuffError> {
    if current_epoch != vote.epoch() {
        return Err(HotStuffError::InvalidVote {
            signer_public_key: vote.signature.public_key,
            details: format!(
                "Our current view is at epoch {} but the vote was for epoch {}",
                current_epoch,
                vote.epoch()
            ),
        });
    }
    Ok(())
}

/// The certificate for `votes`, each a verified timeout vote by a member of `committee`.
fn create_timeout_certificate<TAddr: PartialEq>(
    committee: &Committee<TAddr>,
    epoch: Epoch,
    height: NodeHeight,
    votes: &[TimeoutVote],
) -> Result<TimeoutCertificate, HotStuffError> {
    let mut signers = votes
        .iter()
        .map(|vote| {
            let index = committee.index_of_public_key(vote.public_key()).ok_or_else(|| {
                HotStuffError::InvariantError(format!(
                    "Timeout vote signer {} is not a member of the committee",
                    vote.public_key()
                ))
            })?;
            Ok((index, vote.as_signed_timeout()))
        })
        .collect::<Result<Vec<_>, HotStuffError>>()?;
    signers.sort_by_key(|(index, _)| *index);
    let bitmap = SignerBitmap::from_indices(committee.len(), signers.iter().map(|(index, _)| *index))
        .map_err(|e| HotStuffError::InvariantError(format!("Timeout vote signers do not index the committee: {e}")))?;
    let signatures = TcSignatures::Schnorr {
        signers: bitmap,
        timeouts: signers.into_iter().map(|(_, timeout)| timeout).collect(),
    };
    Ok(TimeoutCertificate::new(epoch, height, signatures))
}

#[cfg(test)]
mod tests {
    use tari_consensus_types::{SignedTimeout, ValidatorSignatureBytes};
    use tari_ootle_common_types::{VotePower, committee::CommitteeMember};
    use tari_template_lib_types::crypto::{RistrettoPublicKeyBytes, SchnorrSignatureBytes};

    use super::*;

    fn public_key(byte: u8) -> RistrettoPublicKeyBytes {
        RistrettoPublicKeyBytes::from_bytes(&[byte; 32]).unwrap()
    }

    fn vote(byte: u8) -> TimeoutVote {
        TimeoutVote {
            epoch: Epoch(1),
            height: NodeHeight(5),
            high_pc_height: NodeHeight(u64::from(byte)),
            signature: ValidatorSignatureBytes::new(public_key(byte), SchnorrSignatureBytes::zero()),
        }
    }

    fn committee(bytes: &[u8]) -> Committee<RistrettoPublicKeyBytes> {
        bytes
            .iter()
            .map(|b| CommitteeMember {
                address: public_key(*b),
                public_key: public_key(*b),
                vote_power: VotePower::of(1),
            })
            .collect()
    }

    #[test]
    fn it_indexes_signers_by_committee_position() {
        let committee = committee(&[4, 2, 3, 1]);
        let orders = [[3, 1, 2], [1, 2, 3], [2, 3, 1]];
        let certificates = orders
            .iter()
            .map(|order| {
                let votes = order.iter().map(|b| vote(*b)).collect::<Vec<_>>();
                create_timeout_certificate(&committee, Epoch(1), NodeHeight(5), &votes).unwrap()
            })
            .collect::<Vec<_>>();

        let expected = TcSignatures::Schnorr {
            signers: SignerBitmap::from_indices(4, [0, 1, 2]).unwrap(),
            timeouts: [1, 2, 3]
                .iter()
                .map(|b| SignedTimeout {
                    high_pc_height: NodeHeight(*b),
                    signature: SchnorrSignatureBytes::zero(),
                })
                .collect(),
        };
        for certificate in &certificates {
            assert_eq!(*certificate.signatures(), expected);
            certificate.signatures().check_well_formed(committee.len()).unwrap();
            assert_eq!(certificate.calculate_id(), certificates[0].calculate_id());
        }
    }

    #[test]
    fn it_rejects_a_signer_outside_the_committee() {
        let err = create_timeout_certificate(&committee(&[1, 2, 3]), Epoch(1), NodeHeight(5), &[vote(1), vote(5)])
            .unwrap_err();
        assert!(matches!(err, HotStuffError::InvariantError(_)), "{err}");
    }

    #[test]
    fn it_rejects_a_vote_from_another_epoch() {
        let err = check_timeout_vote_epoch(Epoch(2), &vote(1)).unwrap_err();
        assert!(matches!(err, HotStuffError::InvalidVote { .. }), "{err}");
    }

    mod collector_behavior {
        use std::{collections::HashMap, sync::Arc};

        use ootle_byte_type::ToByteType;
        use tari_consensus_types::{TimeoutVoteMessage, ToSignatureMessage, ValidatorSchnorrSignature};
        use tari_crypto::{
            keys::PublicKey as _,
            ristretto::{RistrettoPublicKey, RistrettoSecretKey},
        };
        use tari_engine_types::{creation_check::CreationCheck, fees::ExhaustBurnRate, substate::Substate};
        use tari_epoch_manager::{EpochManagerError, EpochManagerEvent, EpochManagerReader, PendingActivation};
        use tari_ootle_common_types::{
            NumPreshards,
            ShardGroup,
            SubstateAddress,
            SubstateRequirement,
            ValidatorSetHash,
            committee::CommitteeInfo,
        };
        use tari_ootle_storage::consensus_models::{LockedEpoch, TransactionExecution};
        use tari_ootle_transaction::Transaction;
        use tari_sidechain::FixedHash;
        use tari_state_store_rocksdb::{DatabaseOptions, RocksDbStateStore};
        use tari_state_tree::ValidatorSetCommitteeProof;
        use tokio::sync::broadcast;

        use super::*;
        use crate::{
            hotstuff::ProposalValidationError,
            leader_selection::SmoothWeightedRoundRobin,
            messages::HotstuffMessage,
            traits::{
                BlockTransactionExecutor,
                BlockTransactionExecutorError,
                BlockTransactionValidator,
                InboundMessaging,
                InboundMessagingError,
                OutboundMessaging,
                OutboundMessagingError,
                PresyncStatus,
                SyncManager,
                SyncStatus,
                UncommittedChainTemplates,
                ValidatorSignerService,
                hooks::NoopHooks,
            },
        };

        type TestAddr = RistrettoPublicKeyBytes;
        type TestStore = RocksDbStateStore<TestAddr>;

        #[derive(Clone)]
        struct TestStub {
            validators: HashMap<RistrettoPublicKeyBytes, ValidatorNode<TestAddr>>,
        }

        impl ValidatorSignatureVerifierService for TestStub {}

        impl ValidatorSignerService for TestStub {
            fn sign<M: ToSignatureMessage>(&self, _message: &M) -> ValidatorSchnorrSignature {
                unimplemented!()
            }

            fn public_key(&self) -> &RistrettoPublicKey {
                unimplemented!()
            }
        }

        impl BlockTransactionValidator for TestStub {
            type Error = ProposalValidationError;

            fn validate_full(&self, _current_epoch: Epoch, _transaction: &Transaction) -> Result<(), Self::Error> {
                unimplemented!()
            }

            fn validate_epoch(&self, _current_epoch: Epoch, _transaction: &Transaction) -> Result<(), Self::Error> {
                unimplemented!()
            }
        }

        impl BlockTransactionExecutor<TestStore> for TestStub {
            fn execute(
                &self,
                _transaction: &Transaction,
                _locked_epoch: LockedEpoch,
                _input_fanout: u32,
                _resolved_inputs: &HashMap<SubstateRequirement, Substate>,
                _templates: &UncommittedChainTemplates,
                _creation_check: &dyn CreationCheck,
            ) -> Result<TransactionExecution, BlockTransactionExecutorError> {
                unimplemented!()
            }
        }

        impl SyncManager for TestStub {
            type Error = HotStuffError;

            async fn check_sync(&self) -> Result<SyncStatus, Self::Error> {
                unimplemented!()
            }

            async fn sync(&mut self, _target_epoch: Option<Epoch>) -> Result<(), Self::Error> {
                unimplemented!()
            }

            async fn presync(&mut self, _shard_group: ShardGroup, _epoch: Epoch) -> Result<PresyncStatus, Self::Error> {
                unimplemented!()
            }
        }

        impl InboundMessaging for TestStub {
            type Addr = TestAddr;

            async fn next_message(&mut self) -> Option<Result<(Self::Addr, HotstuffMessage), InboundMessagingError>> {
                unimplemented!()
            }
        }

        impl OutboundMessaging for TestStub {
            type Addr = TestAddr;

            fn encoded_len(&self, _message: &HotstuffMessage) -> usize {
                0
            }

            async fn send_self<T: Into<HotstuffMessage> + Send>(
                &mut self,
                _message: T,
            ) -> Result<(), OutboundMessagingError> {
                unimplemented!()
            }

            async fn send<T: Into<HotstuffMessage> + Send>(
                &mut self,
                _to: Self::Addr,
                _message: T,
            ) -> Result<(), OutboundMessagingError> {
                unimplemented!()
            }

            async fn multicast<T, I>(&mut self, _addresses: I, _message: T) -> Result<(), OutboundMessagingError>
            where
                I: IntoIterator<Item = Self::Addr> + Send,
                T: Into<HotstuffMessage> + Send,
            {
                unimplemented!()
            }

            async fn broadcast<T>(&mut self, _message: T) -> Result<(), OutboundMessagingError>
            where T: Into<HotstuffMessage> + Send {
                unimplemented!()
            }
        }

        impl EpochManagerReader for TestStub {
            type Addr = TestAddr;

            fn subscribe(&self) -> broadcast::Receiver<EpochManagerEvent> {
                unimplemented!()
            }

            async fn wait_for_initial_scanning_to_complete(&self) -> Result<(), EpochManagerError> {
                unimplemented!()
            }

            async fn get_all_validator_nodes(
                &self,
                _epoch: Epoch,
            ) -> Result<Vec<ValidatorNode<Self::Addr>>, EpochManagerError> {
                unimplemented!()
            }

            async fn get_committee_info_by_validator_address(
                &self,
                _epoch: Epoch,
                _address: &Self::Addr,
            ) -> Result<CommitteeInfo, EpochManagerError> {
                unimplemented!()
            }

            async fn get_committee_for_substate(
                &self,
                _epoch: Epoch,
                _substate_address: SubstateAddress,
            ) -> Result<Arc<Committee<Self::Addr>>, EpochManagerError> {
                unimplemented!()
            }

            async fn get_validator_node_by_public_key(
                &self,
                epoch: Epoch,
                public_key: RistrettoPublicKeyBytes,
            ) -> Result<ValidatorNode<Self::Addr>, EpochManagerError> {
                self.validators
                    .get(&public_key)
                    .cloned()
                    .ok_or_else(|| EpochManagerError::ValidatorNodeNotRegistered {
                        address: public_key.to_string(),
                        epoch,
                    })
            }

            async fn get_our_validator_node(
                &self,
                _epoch: Epoch,
            ) -> Result<ValidatorNode<Self::Addr>, EpochManagerError> {
                unimplemented!()
            }

            async fn get_local_committee_info(&self, _epoch: Epoch) -> Result<CommitteeInfo, EpochManagerError> {
                unimplemented!()
            }

            async fn get_committee_info(
                &self,
                _epoch: Epoch,
                _shard_group: ShardGroup,
            ) -> Result<CommitteeInfo, EpochManagerError> {
                unimplemented!()
            }

            async fn get_committee_info_for_substate(
                &self,
                _epoch: Epoch,
                _shard: SubstateAddress,
            ) -> Result<CommitteeInfo, EpochManagerError> {
                unimplemented!()
            }

            async fn current_epoch(&self) -> Result<Epoch, EpochManagerError> {
                unimplemented!()
            }

            async fn get_current_epoch_hash(&self) -> Result<FixedHash, EpochManagerError> {
                unimplemented!()
            }

            async fn get_epoch_hash(&self, _epoch: Epoch) -> Result<FixedHash, EpochManagerError> {
                unimplemented!()
            }

            async fn get_validator_set_hash(&self, _epoch: Epoch) -> Result<ValidatorSetHash, EpochManagerError> {
                unimplemented!()
            }

            async fn get_validator_set_committee_proof(
                &self,
                _epoch: Epoch,
                _shard_group: ShardGroup,
            ) -> Result<ValidatorSetCommitteeProof, EpochManagerError> {
                unimplemented!()
            }

            async fn get_num_committees(&self, _epoch: Epoch) -> Result<u32, EpochManagerError> {
                unimplemented!()
            }

            async fn get_committee_by_shard_group(
                &self,
                _epoch: Epoch,
                _shards: ShardGroup,
            ) -> Result<Arc<Committee<Self::Addr>>, EpochManagerError> {
                unimplemented!()
            }

            async fn get_committees_overlapping_shard_group(
                &self,
                _epoch: Epoch,
                _shard_group: ShardGroup,
            ) -> Result<HashMap<ShardGroup, Committee<Self::Addr>>, EpochManagerError> {
                unimplemented!()
            }

            async fn get_random_committee_member(
                &self,
                _epoch: Epoch,
                _shard_group: Option<ShardGroup>,
                _excluding: std::collections::HashSet<Self::Addr>,
            ) -> Result<ValidatorNode<Self::Addr>, EpochManagerError> {
                unimplemented!()
            }

            async fn lock_epoch(&self, _epoch: Epoch) -> Result<(), EpochManagerError> {
                unimplemented!()
            }

            async fn get_observed_epoch_hash(&self, _epoch: Epoch) -> Result<Option<FixedHash>, EpochManagerError> {
                unimplemented!()
            }

            async fn get_birthday_epoch(&self) -> Result<Option<Epoch>, EpochManagerError> {
                unimplemented!()
            }

            async fn get_pending_activation(&self) -> Result<Option<PendingActivation>, EpochManagerError> {
                unimplemented!()
            }
        }

        #[derive(Clone)]
        struct TestSpec;

        impl ConsensusSpec for TestSpec {
            type Addr = TestAddr;
            type EpochManager = TestStub;
            type Hooks = NoopHooks;
            type InboundMessaging = TestStub;
            type LeaderStrategy = SmoothWeightedRoundRobin;
            type OutboundMessaging = TestStub;
            type SignerService = TestStub;
            type StateStore = TestStore;
            type SyncManager = TestStub;
            type TransactionExecutor = TestStub;
            type TransactionValidator = TestStub;
        }

        const NETWORK: Network = Network::LocalNet;
        const EPOCH: Epoch = Epoch(1);

        struct Signer {
            secret: RistrettoSecretKey,
            public_key: RistrettoPublicKeyBytes,
        }

        impl Signer {
            fn new(seed: u64) -> Self {
                let secret = RistrettoSecretKey::from(seed);
                let public_key = RistrettoPublicKey::from_secret_key(&secret).to_byte_type();
                Self { secret, public_key }
            }

            fn sign_vote(&self, height: u64, high_pc_height: u64, nonce_seed: u64) -> TimeoutVote {
                let msg = TimeoutVoteMessage::new(NETWORK, EPOCH, NodeHeight(height), NodeHeight(high_pc_height));
                let nonce = RistrettoSecretKey::from(nonce_seed);
                let sig = ValidatorSchnorrSignature::sign_with_nonce_and_message(
                    &self.secret,
                    nonce,
                    msg.to_signature_message(),
                )
                .unwrap()
                .to_byte_type();
                TimeoutVote {
                    epoch: EPOCH,
                    height: NodeHeight(height),
                    high_pc_height: NodeHeight(high_pc_height),
                    signature: ValidatorSignatureBytes::new(self.public_key, sig),
                }
            }
        }

        fn setup(signers: &[Signer]) -> (tempfile::TempDir, TimeoutVoteCollector<TestSpec>, EpochState<TestAddr>) {
            let dir = tempfile::tempdir().unwrap();
            let store = TestStore::open(dir.path(), DatabaseOptions::default()).unwrap();
            let shard_group = ShardGroup::all_shards(NumPreshards::P256);
            let mut validators = HashMap::new();
            let mut members = Vec::new();
            for signer in signers {
                validators.insert(signer.public_key, ValidatorNode {
                    address: signer.public_key,
                    public_key: signer.public_key,
                    shard_key: SubstateAddress::zero(),
                    start_epoch: Epoch(0),
                    end_epoch: None,
                    fee_claim_public_key: signer.public_key,
                    vote_power: VotePower::of(1),
                });
                members.push(CommitteeMember {
                    address: signer.public_key,
                    public_key: signer.public_key,
                    vote_power: VotePower::of(1),
                });
            }
            let stub = TestStub { validators };
            let collector = TimeoutVoteCollector::<TestSpec>::new(NETWORK, store, stub.clone(), stub);
            let epoch_state = EpochState {
                epoch: EPOCH,
                epoch_hash: FixedHash::zero(),
                exhaust_burn_rate: ExhaustBurnRate::new(0),
                local_committee_info: CommitteeInfo::new(
                    NumPreshards::P256,
                    signers.len() as u32,
                    1,
                    shard_group,
                    EPOCH,
                    VotePower::of(signers.len() as u64),
                ),
                local_committee: Arc::new(Committee::new(members)),
            };
            (dir, collector, epoch_state)
        }

        #[tokio::test]
        async fn a_certified_vote_with_a_higher_high_pc_supersedes_the_held_vote_and_stays_answerable() {
            let signers = [Signer::new(1), Signer::new(2), Signer::new(3), Signer::new(4)];
            let (_dir, collector, epoch_state) = setup(&signers);
            let current_height = NodeHeight(5);

            // Voter 0 first times out view 10 at high_pc 4, then learns certificate 6 and re-sends NEWVIEW for view 10.
            let initial = signers[0].sign_vote(10, 4, 100);
            let first = collector
                .check_and_collect_vote(signers[0].public_key, current_height, &epoch_state, initial)
                .await
                .unwrap();
            assert!(!first.pacing.duplicates_held_vote);
            assert!(first.certificate.is_none());

            let upgraded = signers[0].sign_vote(10, 6, 101);
            let second = collector
                .check_and_collect_vote(signers[0].public_key, current_height, &epoch_state, upgraded.clone())
                .await
                .unwrap();
            assert!(
                !second.pacing.duplicates_held_vote,
                "a certified NEWVIEW advancing high_pc_height must not be flagged as a duplicate answer"
            );

            // Re-sending the persisted upgraded vote on a subsequent timeout is recognized as the held vote.
            let resend = collector
                .check_and_collect_vote(signers[0].public_key, current_height, &epoch_state, upgraded)
                .await
                .unwrap();
            assert!(!resend.pacing.duplicates_held_vote);

            // A re-signed certified vote that does not advance high_pc_height is still flagged as duplicate and does
            // not downgrade the stored claim.
            let lower = signers[0].sign_vote(10, 5, 102);
            let downgraded = collector
                .check_and_collect_vote(signers[0].public_key, current_height, &epoch_state, lower)
                .await
                .unwrap();
            assert!(downgraded.pacing.duplicates_held_vote);

            // Completing quorum incorporates voter 0's upgraded high_pc_height (6) into a valid TimeoutCertificate.
            let v1 = signers[1].sign_vote(10, 4, 200);
            assert!(
                collector
                    .check_and_collect_vote(signers[1].public_key, current_height, &epoch_state, v1)
                    .await
                    .unwrap()
                    .certificate
                    .is_none()
            );
            let v2 = signers[2].sign_vote(10, 4, 300);
            let (tc, _) = collector
                .check_and_collect_vote(signers[2].public_key, current_height, &epoch_state, v2)
                .await
                .unwrap()
                .certificate
                .expect("third signer completes quorum");
            assert_eq!(tc.max_high_pc_height(), NodeHeight(6));
            crate::validations::check_quorum_certificate_signatures::<TestSpec>(
                NETWORK,
                (&tc).into(),
                epoch_state.local_committee(),
                &collector.vote_signer_service,
            )
            .unwrap();
        }

        #[tokio::test]
        async fn a_waiting_member_whose_newview_advances_high_pc_after_pacing_quorum_stays_answerable() {
            let signers = [Signer::new(1), Signer::new(2), Signer::new(3), Signer::new(4)];
            let (_dir, collector, epoch_state) = setup(&signers);
            let current_height = NodeHeight(5);

            // This node first counts view 10 out through uncertified pacing votes at high_pc 4 (e.g. before a
            // leader-skip boundary redirects NEWVIEW(10) to this node), without forming a TC.
            for (idx, signer) in signers[..3].iter().enumerate() {
                let pacing = collector
                    .check_and_count_vote(
                        signer.public_key,
                        current_height,
                        &epoch_state,
                        signer.sign_vote(10, 4, 10 + idx as u64),
                    )
                    .await
                    .unwrap();
                assert_eq!(pacing.timed_out_view, (idx == 2).then_some(NodeHeight(10)));
            }

            // Voter 0 learns certificate 6 and sends NEWVIEW(10) with its newly signed `to_leader` vote, then re-sends
            // it on a subsequent timeout. Neither delivery may emit a second pacing quorum or be flagged as an answer.
            let upgraded = signers[0].sign_vote(10, 6, 99);
            for _ in 0..2 {
                let collected = collector
                    .check_and_collect_vote(signers[0].public_key, current_height, &epoch_state, upgraded.clone())
                    .await
                    .unwrap();
                assert_eq!(collected.pacing.timed_out_view, None);
                assert!(!collected.pacing.duplicates_held_vote);
                assert!(collected.certificate.is_none());
            }
        }

        #[tokio::test]
        async fn an_uncertified_timeout_vote_with_a_higher_high_pc_still_duplicates_the_held_vote() {
            let signers = [Signer::new(1), Signer::new(2), Signer::new(3), Signer::new(4)];
            let (_dir, collector, epoch_state) = setup(&signers);
            let current_height = NodeHeight(5);

            let initial = signers[0].sign_vote(10, 4, 100);
            let first = collector
                .check_and_count_vote(signers[0].public_key, current_height, &epoch_state, initial)
                .await
                .unwrap();
            assert!(!first.duplicates_held_vote);

            // An answer from `answer_member_behind` arrives as an uncertified `TimeoutVote` signed afresh at the
            // sender's current HighPc, which may exceed its initial vote's `high_pc_height`.
            let answer = signers[0].sign_vote(10, 7, 101);
            let second = collector
                .check_and_count_vote(signers[0].public_key, current_height, &epoch_state, answer)
                .await
                .unwrap();
            assert!(
                second.duplicates_held_vote,
                "an uncertified timeout vote must not replace the held vote or trigger an answer loop"
            );
        }
    }
}
