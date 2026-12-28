//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use log::*;
use tari_consensus_types::{BlockId, ProposalVote};
use tari_ootle_common_types::{Epoch, NodeHeight, optional::Optional};
use tari_ootle_storage::{StateStore, consensus_models::Block};

use super::vote_collector::{ProposalVoteCollector, exceeds_vote_lookahead, is_before_vote_window};
use crate::{
    hotstuff::{
        HotstuffConfig,
        LeaderSkipSet,
        epoch_state::EpochState,
        error::HotStuffError,
        pacemaker_action::PacemakerActions,
    },
    messages::VoteMessage,
    tracing::TraceTimer,
    traits::ConsensusSpec,
};

const LOG_TARGET: &str = "tari::ootle::consensus::hotstuff::on_receive_vote";

pub struct OnReceiveVoteHandler<TConsensusSpec: ConsensusSpec> {
    config: HotstuffConfig,
    store: TConsensusSpec::StateStore,
    vote_collector: ProposalVoteCollector<TConsensusSpec>,
    leader_strategy: TConsensusSpec::LeaderStrategy,
    local_addr: TConsensusSpec::Addr,
    /// The skip set anchored on the block the last vote was for. Every vote for one block asks the
    /// same question of the same anchor, and answering it from the store costs a lookup per committee
    /// member, so the answer for a block is loaded once. The anchor depends on the block alone and
    /// this node has committed it, so the answer never changes.
    cached_skip_set: Option<CachedSkipSet>,
}

impl<TConsensusSpec> OnReceiveVoteHandler<TConsensusSpec>
where TConsensusSpec: ConsensusSpec
{
    pub fn new(
        config: HotstuffConfig,
        store: TConsensusSpec::StateStore,
        vote_collector: ProposalVoteCollector<TConsensusSpec>,
        local_addr: TConsensusSpec::Addr,
        leader_strategy: TConsensusSpec::LeaderStrategy,
    ) -> Self {
        Self {
            config,
            store,
            vote_collector,
            local_addr,
            leader_strategy,
            cached_skip_set: None,
        }
    }

    pub async fn handle(
        &mut self,
        pacemaker_actions: &mut PacemakerActions,
        from: TConsensusSpec::Addr,
        current_height: NodeHeight,
        epoch_state: &EpochState<TConsensusSpec::Addr>,
        message: VoteMessage,
    ) -> Result<(), HotStuffError> {
        let _timer = TraceTimer::info(LOG_TARGET, "OnReceiveVote");
        if !is_collectible_proposal_vote(epoch_state.epoch(), current_height, &message.vote) {
            debug!(
                target: LOG_TARGET,
                "🗑️ Ignoring {} from {}: outside collectible view window around {}/{}",
                message.vote,
                from,
                epoch_state.epoch(),
                current_height
            );
            return Ok(());
        }
        if !self.is_leader_for_vote(epoch_state, &message.vote)? {
            return Ok(());
        }
        match self
            .vote_collector
            .check_and_collect_vote(from, current_height, epoch_state, message.vote)
            .await
        {
            Ok(Some((_, high_pc))) => {
                // Reset the leader timeout (not the block timer) - this mitigates the chance of our node sending a
                // NEWVIEW just before we are ready to propose
                pacemaker_actions.reset_leader_timeout(high_pc.height());
                // We've reached quorum, trigger a check to see if we should propose immediately
                pacemaker_actions.beat();
            },
            Ok(None) => {
                // No quorum yet, do nothing
            },
            Err(err) => {
                // We don't want bad vote messages to kick us out of running mode
                warn!(target: LOG_TARGET, "❌ Error handling vote: {}", err);
            },
        }
        Ok(())
    }

    /// A vote is addressed to the validator that proposes the block certifying the voted block, so
    /// the voted block anchors the liveness state that decides who that is - the same anchor the
    /// voter used.
    ///
    /// A vote can arrive before the block it is for - the proposer broadcasts to the whole committee
    /// at once - and a block this node does not hold anchors nothing yet. Such a vote is collected
    /// unchecked: a quorum on a block this node does not hold returns its votes to the collector,
    /// and this node's own vote, cast once it has processed the block, is checked here.
    fn is_leader_for_vote(
        &mut self,
        epoch_state: &EpochState<TConsensusSpec::Addr>,
        vote: &ProposalVote,
    ) -> Result<bool, HotStuffError> {
        let committee = epoch_state.local_committee();
        if !self.load_skip_set_for_block(epoch_state, &vote.block_id)? {
            return Ok(true);
        }
        let cached = self.cached_skip_set.as_ref().expect("loaded above");
        let (addr, _) = cached
            .skip_set
            .effective_leader(&self.leader_strategy, committee, vote.block_height);
        if *addr != self.local_addr {
            warn!(target: LOG_TARGET, "❌ Discarding {vote}: We are not the leader for this vote (expected leader {addr})");
            return Ok(false);
        }

        Ok(true)
    }

    /// Loads the skip set anchored on the voted block into the cache, and returns whether this node
    /// holds that block.
    fn load_skip_set_for_block(
        &mut self,
        epoch_state: &EpochState<TConsensusSpec::Addr>,
        block_id: &BlockId,
    ) -> Result<bool, HotStuffError> {
        let epoch = epoch_state.epoch();
        if self
            .cached_skip_set
            .as_ref()
            .is_some_and(|cached| cached.epoch == epoch && cached.block_id == *block_id)
        {
            return Ok(true);
        }

        let skip_set = self.store.with_read_tx(|tx| {
            let Some(block) = Block::get(tx, block_id).optional()? else {
                return Ok::<_, HotStuffError>(None);
            };
            let skip_set = LeaderSkipSet::load_for_justify(
                tx,
                &block,
                epoch_state.local_committee(),
                &self.config.consensus_constants.liveness_thresholds(),
            )?;
            Ok(Some(skip_set))
        })?;
        let Some(skip_set) = skip_set else {
            return Ok(false);
        };
        self.cached_skip_set = Some(CachedSkipSet {
            epoch,
            block_id: *block_id,
            skip_set,
        });

        Ok(true)
    }
}

struct CachedSkipSet {
    epoch: Epoch,
    block_id: BlockId,
    skip_set: LeaderSkipSet,
}

fn is_collectible_proposal_vote(current_epoch: Epoch, current_height: NodeHeight, vote: &ProposalVote) -> bool {
    vote.epoch == current_epoch &&
        !is_before_vote_window(current_height, vote.block_height) &&
        !exceeds_vote_lookahead(current_height, vote.block_height)
}

#[cfg(test)]
mod tests {
    use tari_consensus_types::{BlockId, ValidatorSignatureBytes};
    use tari_sidechain::QuorumDecision;
    use tari_template_lib_types::crypto::{RistrettoPublicKeyBytes, SchnorrSignatureBytes};

    use super::*;

    fn proposal_vote(epoch: Epoch, block_height: NodeHeight) -> ProposalVote {
        ProposalVote {
            epoch,
            block_id: BlockId::zero(),
            block_height,
            decision: QuorumDecision::Accept,
            signature: ValidatorSignatureBytes::new(RistrettoPublicKeyBytes::zero(), SchnorrSignatureBytes::zero()),
        }
    }

    #[test]
    fn is_collectible_proposal_vote_rejects_wrong_epoch_and_out_of_window_votes() {
        let epoch = Epoch(3);
        let current_height = NodeHeight(10);

        assert!(!is_collectible_proposal_vote(
            epoch,
            current_height,
            &proposal_vote(Epoch(2), current_height)
        ));
        assert!(!is_collectible_proposal_vote(
            epoch,
            current_height,
            &proposal_vote(epoch, NodeHeight(8))
        ));
        assert!(is_collectible_proposal_vote(
            epoch,
            current_height,
            &proposal_vote(epoch, NodeHeight(9))
        ));
        assert!(is_collectible_proposal_vote(
            epoch,
            current_height,
            &proposal_vote(epoch, NodeHeight(30))
        ));
        assert!(!is_collectible_proposal_vote(
            epoch,
            current_height,
            &proposal_vote(epoch, NodeHeight(31))
        ));
    }
}
