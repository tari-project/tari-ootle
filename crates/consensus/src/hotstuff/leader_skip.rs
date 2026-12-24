//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::fmt::{Display, Formatter};

use tari_consensus_types::ProposalCertificate;
use tari_ootle_common_types::{NodeHeight, committee::Committee, optional::Optional};
use tari_ootle_storage::{
    StateStoreReadTransaction,
    StorageError,
    consensus_models::{Block, LivenessThresholds, ValidatorConsensusStats},
};
use tari_template_lib_types::crypto::RistrettoPublicKeyBytes;

use crate::traits::{LeaderStrategy, ThreeChain};

/// The committed height whose liveness state decides the leaders of the views that a block justified
/// by `justify_block` covers.
///
/// It is the height that the most recent 3-chain in `justify_block`'s justify chain commits - the
/// first block of that chain, walking down from `justify_block`, whose [`ThreeChain`] commits, as
/// [`BlockStore::update_nodes`](crate::traits::BlockStore::update_nodes) commits it. A node that has
/// processed `justify_block` has processed every block of its justify chain, so it has committed this
/// height and knows every liveness log entry up to it, and the height depends on the chain alone. A
/// node that has committed further answers the same query from the log. Reading anything a node has
/// committed beyond it would let two holders of the same block pick different leaders.
///
/// A proposal is stored in one write transaction and processed in a later one, so this holds for a
/// stored block only once its processing has completed. A block left stored but unprocessed by a
/// failure between the two answers from below its anchor.
///
/// On a chain without dummy blocks the anchor is `justify_block.height() - 3`. No 3-chain spans a
/// dummy block, so for the three blocks above one the anchor stays at the height committed below it.
///
/// The walk takes one block read per step and ends at the first committing 3-chain, which is
/// `justify_block` itself while the committee is committing.
pub fn liveness_anchor<TTx: StateStoreReadTransaction>(
    tx: &TTx,
    justify_block: &Block,
) -> Result<NodeHeight, StorageError> {
    let mut chain = ThreeChain::evaluated_by(tx, justify_block)?;
    while let Some(three_chain) = chain {
        if let Some(commit) = three_chain.commit() {
            return Ok(commit.height());
        }
        chain = three_chain.below(tx)?;
    }
    Ok(NodeHeight::zero())
}

/// The validators whose slot in the leader rotation is skipped for views anchored on one committed
/// height.
///
/// One anchor decides the proposer of a block, the attribution of every dummy block below it and the
/// leader that collects the votes for it, so a set is loaded per anchor and then answers for all of
/// them. Loading it costs one lookup per committee member, so a caller that answers the same
/// question for many messages of one view - the leader collecting its votes - keeps the set it
/// loaded rather than rebuilding it per message.
#[derive(Debug, Clone, Default)]
pub struct LeaderSkipSet {
    skipped: Vec<RistrettoPublicKeyBytes>,
}

impl LeaderSkipSet {
    /// A set that skips nobody: every view goes to the leader strategy's leader.
    pub fn none() -> Self {
        Self { skipped: Vec::new() }
    }

    /// Loads the set that decides the leaders of the views a block justified by `justify_block`
    /// covers, as of its [`liveness_anchor`].
    pub fn load_for_justify<TTx: StateStoreReadTransaction, TAddr: PartialEq>(
        tx: &TTx,
        justify_block: &Block,
        committee: &Committee<TAddr>,
        thresholds: &LivenessThresholds,
    ) -> Result<Self, StorageError> {
        let epoch = justify_block.epoch();
        let anchor = liveness_anchor(tx, justify_block)?;
        let mut skipped = Vec::new();
        for public_key in committee.public_keys() {
            let counters = ValidatorConsensusStats::liveness_counters_as_of(tx, epoch, public_key, anchor)?;
            if counters.is_skipped(thresholds, anchor) {
                skipped.push(*public_key);
            }
        }

        Ok(Self { skipped })
    }

    /// Loads the set for the views a block carrying `justify` covers, or `None` if this node does not
    /// hold the block `justify` certifies.
    pub fn load_for_certificate<TTx: StateStoreReadTransaction, TAddr: PartialEq>(
        tx: &TTx,
        justify: &ProposalCertificate,
        committee: &Committee<TAddr>,
        thresholds: &LivenessThresholds,
    ) -> Result<Option<Self>, StorageError> {
        let Some(justify_block) = Block::get_justified_block(tx, justify, justify.epoch()).optional()? else {
            return Ok(None);
        };
        Self::load_for_justify(tx, &justify_block, committee, thresholds).map(Some)
    }

    pub fn is_empty(&self) -> bool {
        self.skipped.is_empty()
    }

    pub fn is_skipped(&self, public_key: &RistrettoPublicKeyBytes) -> bool {
        self.skipped.contains(public_key)
    }

    /// The validator that proposes for `view_height`: the first of `leader(view_height)`,
    /// `leader(view_height + 1)`, … that is not skipped.
    ///
    /// Views are remapped rather than skipped: the effective leader collects the votes for the block
    /// at `view_height` and proposes the next one, so a skipped validator costs no dummy block, no
    /// timeout certificate and no NEWVIEW.
    ///
    /// The walk is bounded by the committee's total power, which covers every member with power
    /// because [`LeaderStrategy::calculate_leader`] gives each member `vote_power` of any
    /// `total_power` consecutive heights - a strategy that does not would need a different bound.
    /// It falls back to the strategy's leader when every candidate it visits is skipped, which
    /// cannot happen while less than a third of the committee's power is faulty but keeps the
    /// function total.
    ///
    /// `view_height` may come from a peer message, so the walk wraps past the top of the height
    /// range to height zero. Its slots are then two consecutive runs, one either side of the wrap,
    /// and the longer covers at least half of the schedule's slots. Skipped members hold fewer than
    /// a third of them, so the fallback stays unreachable while less than a third of the committee's
    /// power is faulty.
    pub fn effective_leader<'a, TAddr: PartialEq, TLeaderStrategy: LeaderStrategy<TAddr>>(
        &self,
        leader_strategy: &TLeaderStrategy,
        committee: &'a Committee<TAddr>,
        view_height: NodeHeight,
    ) -> (&'a TAddr, &'a RistrettoPublicKeyBytes) {
        let raw = leader_strategy.get_leader(committee, view_height);
        if self.skipped.is_empty() {
            return raw;
        }

        let period = usize::try_from(committee.total_power().value()).unwrap_or(usize::MAX);
        for index in leader_strategy.leaders_from(committee, view_height).take(period) {
            let member = committee
                .get(index as usize)
                .expect("the leader strategy picks an index into the committee");
            if !self.is_skipped(&member.public_key) {
                return (&member.address, &member.public_key);
            }
        }

        raw
    }

    pub fn is_effective_leader<TAddr: PartialEq, TLeaderStrategy: LeaderStrategy<TAddr>>(
        &self,
        leader_strategy: &TLeaderStrategy,
        committee: &Committee<TAddr>,
        view_height: NodeHeight,
        addr: &TAddr,
    ) -> bool {
        self.effective_leader(leader_strategy, committee, view_height).0 == addr
    }
}

impl Display for LeaderSkipSet {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if self.skipped.is_empty() {
            return write!(f, "no skipped leaders");
        }
        write!(f, "skipped leaders: ")?;
        for (i, pk) in self.skipped.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{pk}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tari_ootle_common_types::committee::CommitteeMember;

    use super::*;
    use crate::leader_selection::SmoothWeightedRoundRobin;

    fn pk(n: u8) -> RistrettoPublicKeyBytes {
        let mut bytes = [0u8; 32];
        bytes[0] = n;
        RistrettoPublicKeyBytes::from_bytes(&bytes).unwrap()
    }

    fn committee(n: u8) -> Committee<u8> {
        weighted_committee(&vec![1; n as usize])
    }

    fn weighted_committee(powers: &[u64]) -> Committee<u8> {
        Committee::new(
            powers
                .iter()
                .enumerate()
                .map(|(i, power)| CommitteeMember {
                    address: i as u8,
                    public_key: pk(i as u8),
                    vote_power: (*power).into(),
                })
                .collect(),
        )
    }

    fn skip_set(members: &[u8]) -> LeaderSkipSet {
        LeaderSkipSet {
            skipped: members.iter().map(|i| pk(*i)).collect(),
        }
    }

    #[test]
    fn an_empty_set_is_plain_round_robin() {
        let committee = committee(4);
        let set = LeaderSkipSet::none();
        for height in 0..8u64 {
            let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(height));
            assert_eq!(*addr, (height % 4) as u8);
        }
    }

    #[test]
    fn a_skipped_leader_hands_the_view_to_the_next_one() {
        let committee = committee(4);
        let set = skip_set(&[1]);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(1));
        assert_eq!(*addr, 2);
        // The views around it are untouched.
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(2));
        assert_eq!(*addr, 2);
    }

    #[test]
    fn the_walk_passes_over_adjacent_skipped_leaders() {
        let committee = committee(4);
        let set = skip_set(&[1, 2]);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(1));
        assert_eq!(*addr, 3);
    }

    #[test]
    fn the_walk_wraps_around_the_committee() {
        let committee = committee(4);
        let set = skip_set(&[3, 0]);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(3));
        assert_eq!(*addr, 1);
    }

    #[test]
    fn everyone_skipped_falls_back_to_the_round_robin_leader() {
        let committee = committee(4);
        let set = skip_set(&[0, 1, 2, 3]);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(2));
        assert_eq!(*addr, 2);
    }

    #[test]
    fn the_walk_wraps_past_the_top_of_the_height_range() {
        // u64::MAX % 4 == 3
        let four = committee(4);
        let set = skip_set(&[3]);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &four, NodeHeight::max());
        assert_eq!(*addr, 0);

        // u64::MAX % 3 == 0, and height zero after the wrap lands on the same skipped member.
        let three = committee(3);
        let set = skip_set(&[0]);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &three, NodeHeight::max());
        assert_eq!(*addr, 1);
    }

    #[test]
    fn the_walk_reaches_past_a_skipped_heavy_leader() {
        // Schedule: [0, 0, 0, 1, 0, 0, 2, 0, 0, 0]. Member 0 holds the first three slots, so a walk
        // bounded by the committee size would never leave it.
        let committee = weighted_committee(&[8, 1, 1]);
        let set = skip_set(&[0]);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(0));
        assert_eq!(*addr, 1);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(4));
        assert_eq!(*addr, 2);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(7));
        assert_eq!(*addr, 1);
    }

    #[test]
    fn a_skipped_light_leader_hands_the_view_to_the_next_slot() {
        let committee = weighted_committee(&[8, 1, 1]);
        let set = skip_set(&[1]);
        let (addr, _) = set.effective_leader(&SmoothWeightedRoundRobin, &committee, NodeHeight(3));
        assert_eq!(*addr, 0);
    }

    mod anchor {
        use tari_consensus_types::{LastExecuted, ProposalCertificate, ShardGroupAccumulatedData};
        use tari_crypto::tari_utilities::epoch_time::EpochTime;
        use tari_ootle_common_types::{Epoch, ExtraData, NumPreshards, ProtocolVersion, ShardGroup};
        use tari_ootle_storage::{
            StateStore,
            StateStoreWriteTransaction,
            consensus_models::{Block, BlockCommands, BlockHeader, BookkeepingModel, ValidatorStatsUpdate},
        };
        use tari_ootle_transaction::Network;
        use tari_sidechain::{FixedHash, QuorumDecision};
        use tari_state_store_rocksdb::{DatabaseOptions, RocksDbStateStore};
        use tari_template_lib_types::crypto::SchnorrSignatureBytes;

        use super::*;
        use crate::traits::{BlockStore, CertificateStore};

        const THRESHOLDS: LivenessThresholds = LivenessThresholds {
            suspend_after_missed: 1,
            probation_base_votes: 1,
            probation_base_blocks: 100,
            probation_max_backoff_exp: 4,
        };

        /// The validator whose liveness changes inside the dummy gap.
        fn absent() -> RistrettoPublicKeyBytes {
            pk(3)
        }

        fn make_block(parent: &Block, justify_block: &Block, height: u64, is_dummy: bool) -> Block {
            let shard_group = ShardGroup::all_shards(NumPreshards::P256);
            let commands = BlockCommands::empty();
            let justify = if justify_block.id().is_zero() {
                justify_block.justify().clone()
            } else {
                ProposalCertificate::new(
                    justify_block.header().calculate_hash(),
                    *justify_block.parent(),
                    justify_block.height(),
                    justify_block.epoch(),
                    shard_group,
                    ProposalCertificate::genesis_signatures(),
                    QuorumDecision::Accept,
                )
            };
            let mut header = BlockHeader::create_unsigned(
                Network::LocalNet,
                ProtocolVersion::V0,
                *parent.id(),
                justify.calculate_id(),
                None,
                NodeHeight(height),
                Epoch::zero(),
                shard_group,
                RistrettoPublicKeyBytes::default(),
                FixedHash::zero(),
                &commands,
                0,
                EpochTime::now().as_u64(),
                FixedHash::zero(),
                ShardGroupAccumulatedData::default(),
                ExtraData::new(),
            )
            .unwrap();
            // A dummy block is one without a signature.
            if !is_dummy {
                header.set_signature(SchnorrSignatureBytes::zero());
            }
            Block::new(header, justify, commands, None)
        }

        /// `B1 <- B2 <- B3 <- B4 <- D5 <- B6 <- B7 <- B8 <- B9`, where D5 is the dummy block for a
        /// missed view and B6 is justified by B4. No 3-chain spans D5, so B7 and B8 commit nothing
        /// and only B9 commits B3 through B6.
        struct GapChain {
            zero: Block,
            blocks: Vec<Block>,
        }

        impl GapChain {
            fn new() -> Self {
                Self::with_dummies(9, &[5])
            }

            /// Blocks at heights 1 to `tip` on the zero block, with a dummy block at each height in
            /// `dummies`. Every block is justified by the highest block below it that is not a dummy, so
            /// B1 carries the certificate naming the zero block.
            fn with_dummies(tip: u64, dummies: &[u64]) -> Self {
                let zero = Block::zero_block(Network::LocalNet, NumPreshards::P256);
                let mut blocks: Vec<Block> = Vec::new();
                let mut justify_index = None;
                for height in 1..=tip {
                    let parent = blocks.last().unwrap_or(&zero);
                    let justify_block = justify_index.map_or(&zero, |index: usize| &blocks[index]);
                    let is_dummy = dummies.contains(&height);
                    let block = make_block(parent, justify_block, height, is_dummy);
                    if !is_dummy {
                        justify_index = Some(blocks.len());
                    }
                    blocks.push(block);
                }
                Self { zero, blocks }
            }

            fn at(&self, height: u64) -> &Block {
                &self.blocks[height as usize - 1]
            }

            /// A node that has processed the chain up to and including `tip`, where committing a block
            /// applies the change `script` names for its height to the absent validator.
            fn node(&self, tip: u64, script: Script) -> (tempfile::TempDir, RocksDbStateStore<String>) {
                let absent = absent();
                let tmp = tempfile::tempdir().unwrap();
                let store = RocksDbStateStore::open(tmp.path(), DatabaseOptions::default()).unwrap();
                store
                    .with_write_tx(|tx| {
                        self.zero.justify().save(tx)?;
                        self.zero.insert(tx)?;
                        self.zero.as_locked().set(tx)?;
                        self.zero.as_last_executed().set(tx)?;
                        for block in self.blocks.iter().take_while(|b| b.height().as_u64() <= tip) {
                            block.justify().save(tx)?;
                            block.insert(tx)?;
                            // A dummy block is stored with its child and never processed itself.
                            if block.is_dummy() {
                                continue;
                            }
                            block.update_nodes(
                                tx,
                                |_, _, _, _| Ok::<_, StorageError>(()),
                                |tx, committed| {
                                    let update = ValidatorStatsUpdate::new(&absent, THRESHOLDS);
                                    let update = match script(committed.height().as_u64()) {
                                        Some(Change::MissedProposal) => update.add_missed_proposal(),
                                        Some(Change::VoteCommitted) => update.record_vote(),
                                        None => return Ok(()),
                                    };
                                    tx.validator_epoch_stats_updates(Epoch::zero(), committed.height(), [update])
                                },
                            )?;
                        }
                        Ok::<_, StorageError>(())
                    })
                    .unwrap();
                (tmp, store)
            }
        }

        /// What committing the block at a height does to the absent validator's liveness counters.
        #[derive(Clone, Copy)]
        enum Change {
            MissedProposal,
            VoteCommitted,
        }

        type Script = fn(u64) -> Option<Change>;

        /// The absent validator misses the view D5 fills, which suspends it.
        fn suspended_in_the_gap(height: u64) -> Option<Change> {
            (height == 5).then_some(Change::MissedProposal)
        }

        /// The commit of B1 suspends the absent validator, and its vote landing in B4's commit earns it
        /// a probation slot.
        fn probation_in_the_gap(height: u64) -> Option<Change> {
            match height {
                1 => Some(Change::MissedProposal),
                4 => Some(Change::VoteCommitted),
                _ => None,
            }
        }

        fn last_executed(store: &RocksDbStateStore<String>) -> NodeHeight {
            store
                .with_read_tx(|tx| LastExecuted::get(tx, Epoch::zero()))
                .unwrap()
                .height
        }

        fn skip_set_for(store: &RocksDbStateStore<String>, justify_block: &Block) -> LeaderSkipSet {
            store
                .with_read_tx(|tx| LeaderSkipSet::load_for_justify(tx, justify_block, &committee(4), &THRESHOLDS))
                .unwrap()
        }

        fn anchor_of(store: &RocksDbStateStore<String>, justify_block: &Block) -> NodeHeight {
            store.with_read_tx(|tx| liveness_anchor(tx, justify_block)).unwrap()
        }

        #[test]
        fn the_anchor_trails_a_contiguous_chain_by_three() {
            let chain = GapChain::new();
            let (_tmp, node) = chain.node(9, suspended_in_the_gap);
            for justify_height in [1, 2, 3] {
                assert_eq!(anchor_of(&node, chain.at(justify_height)), NodeHeight::zero());
            }
            assert_eq!(anchor_of(&node, chain.at(4)), NodeHeight(1));
            assert_eq!(anchor_of(&node, chain.at(9)), NodeHeight(6));
        }

        #[test]
        fn the_anchor_stays_below_a_dummy_gap_until_a_3_chain_spans_it() {
            let chain = GapChain::new();
            let (_tmp, node) = chain.node(8, suspended_in_the_gap);
            for justify_height in [6, 7, 8] {
                let anchor = anchor_of(&node, chain.at(justify_height));
                assert_eq!(anchor, NodeHeight(2), "justify height {justify_height}");
                assert!(anchor <= last_executed(&node));
            }
        }

        /// The anchor of every block is exactly what a node has committed once that block is the last
        /// it processed: the walk finds the same 3-chain that committing does, from the epoch's first
        /// blocks through single and consecutive dummy blocks.
        #[test]
        fn the_anchor_is_what_processing_the_block_committed() {
            let chain = GapChain::with_dummies(24, &[5, 9, 10, 13, 15, 17]);
            let tmp = tempfile::tempdir().unwrap();
            let store: RocksDbStateStore<String> =
                RocksDbStateStore::open(tmp.path(), DatabaseOptions::default()).unwrap();
            store
                .with_write_tx(|tx| {
                    chain.zero.justify().save(tx)?;
                    chain.zero.insert(tx)?;
                    chain.zero.as_locked().set(tx)?;
                    chain.zero.as_last_executed().set(tx)
                })
                .unwrap();
            assert_eq!(anchor_of(&store, &chain.zero), NodeHeight::zero());

            for block in &chain.blocks {
                store
                    .with_write_tx(|tx| {
                        block.justify().save(tx)?;
                        block.insert(tx)?;
                        if block.is_dummy() {
                            return Ok(());
                        }
                        block
                            .update_nodes(tx, |_, _, _, _| Ok::<_, StorageError>(()), |_, _| Ok(()))
                            .map(|_| ())
                    })
                    .unwrap();
                if block.is_dummy() {
                    continue;
                }
                assert_eq!(
                    anchor_of(&store, block),
                    last_executed(&store),
                    "anchor of the block at {}",
                    block.height()
                );
            }
        }

        /// Two nodes that hold the same justify block pick the same skip set from it, however far
        /// past it either has committed.
        fn assert_holders_agree(script: Script) {
            let chain = GapChain::new();
            let (_tmp_behind, behind) = chain.node(8, script);
            let (_tmp_ahead, ahead) = chain.node(9, script);
            assert_eq!(last_executed(&behind), NodeHeight(2));
            assert_eq!(last_executed(&ahead), NodeHeight(6));

            for justify_height in [6, 7, 8] {
                let justify_block = chain.at(justify_height);
                let behind_set = skip_set_for(&behind, justify_block);
                let ahead_set = skip_set_for(&ahead, justify_block);
                assert_eq!(
                    behind_set.is_skipped(&absent()),
                    ahead_set.is_skipped(&absent()),
                    "justify height {justify_height}: a node at {} has {behind_set}, a node at {} has {ahead_set}",
                    last_executed(&behind),
                    last_executed(&ahead),
                );
            }
        }

        #[test]
        fn holders_of_a_justify_block_agree_on_a_suspension_in_a_dummy_gap() {
            assert_holders_agree(suspended_in_the_gap);
        }

        #[test]
        fn holders_of_a_justify_block_agree_on_a_probation_in_a_dummy_gap() {
            assert_holders_agree(probation_in_the_gap);
        }
    }
}
