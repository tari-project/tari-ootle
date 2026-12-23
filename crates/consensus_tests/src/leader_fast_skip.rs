//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Tests for the liveness state machine that decides whether leader selection skips a validator's
//! slot.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use ootle_byte_type::ToByteType;
use tari_consensus::messages::HotstuffMessage;
use tari_consensus_types::{BlockId, Decision, LastExecuted};
use tari_ootle_common_types::{Epoch, NodeHeight, optional::Optional};
use tari_ootle_storage::{
    StateStore,
    consensus_models::{Block, BookkeepingModel, LivenessState, LivenessThresholds, ValidatorConsensusStats},
};

use crate::support::{MessageFilter, Test, TestAddress, TestVnDestination, helpers, logging::setup_logger};

const SUSPEND_AFTER_MISSED: u64 = 2;

/// Thresholds for the tests about being skipped: the wait for a probation slot is longer than the
/// test chain, so a validator that is skipped stays skipped for the whole run.
const STAYS_SUSPENDED: LivenessThresholds = LivenessThresholds {
    suspend_after_missed: SUSPEND_AFTER_MISSED,
    probation_base_votes: 1_000,
    probation_base_blocks: 1_000,
    probation_max_backoff_exp: 6,
};

/// Thresholds for the tests about coming back: a probation slot is within reach of the test chain.
const SHORT_PROBATION: LivenessThresholds = LivenessThresholds {
    suspend_after_missed: SUSPEND_AFTER_MISSED,
    probation_base_votes: 2,
    probation_base_blocks: 5,
    probation_max_backoff_exp: 6,
};

/// What `observer` has committed about `subject`. Leader selection reads this state, so what matters
/// is what another validator's store says, not what the subject thinks of itself.
fn stats_for(test: &Test, observer: &str, subject: &TestAddress) -> ValidatorConsensusStats {
    let (_, public_key) = helpers::derive_keypair_from_address(subject);
    test.validators()[&TestAddress::new(observer)]
        .state_store()
        .with_read_tx(|tx| ValidatorConsensusStats::get_by_public_key(tx, Epoch(1), &public_key.to_byte_type()))
        .optional()
        .unwrap()
        .unwrap_or_default()
}

/// The state as of what `observer` has committed, which is what leader selection reads (at least three
/// views further back, so the test reads it slightly ahead of the views it decides).
fn liveness_state_of(
    test: &Test,
    observer: &str,
    subject: &TestAddress,
    thresholds: &LivenessThresholds,
) -> LivenessState {
    let committed = test.validators()[&TestAddress::new(observer)]
        .state_store()
        .with_read_tx(|tx| LastExecuted::get(tx, Epoch(1)))
        .optional()
        .unwrap()
        .map(|last| last.height)
        .unwrap_or_default();
    stats_for(test, observer, subject).liveness_state(thresholds, committed)
}

fn start_test(committee: Vec<&'static str>, thresholds: LivenessThresholds) -> impl Future<Output = Test> {
    start_test_with_filter(committee, thresholds, None)
}

fn start_test_with_filter(
    committee: Vec<&'static str>,
    thresholds: LivenessThresholds,
    message_filter: Option<MessageFilter>,
) -> impl Future<Output = Test> {
    let mut builder = Test::builder()
        .with_test_timeout(Duration::from_secs(120))
        .modify_consensus_constants(move |constants| {
            constants.missed_proposal_suspend_threshold = thresholds.suspend_after_missed;
            constants.probation_base_votes = thresholds.probation_base_votes;
            constants.probation_base_blocks = thresholds.probation_base_blocks;
            constants.probation_max_backoff_exp = thresholds.probation_max_backoff_exp;
            constants.pacemaker_block_time = Duration::from_secs(2);
        })
        .add_committee(0, committee);
    if let Some(message_filter) = message_filter {
        builder = builder.with_message_filter(message_filter);
    }
    builder.start()
}

/// A validator whose proposals the committee never sees while the returned switch is on. It
/// receives, votes and follows the chain throughout, so it is charged for every view it fails to
/// fill while its own view stays level with the committee's.
///
/// Staying level is what the harness requires: it has no block sync, so a validator more than
/// `MAX_VIEW_LOOKAHEAD` views behind the tip has every proposal it would catch up on discarded.
fn mute_proposals_of(subject: &TestAddress) -> (MessageFilter, Arc<AtomicBool>) {
    let is_muted = Arc::new(AtomicBool::new(false));
    let switch = is_muted.clone();
    let subject = subject.clone();
    let filter: MessageFilter = Box::new(move |from, _to, msg| {
        if *from != subject || !is_muted.load(Ordering::SeqCst) {
            return true;
        }
        !matches!(msg, HotstuffMessage::Proposal(_))
    });
    (filter, switch)
}

/// Keeps transactions flowing so that the leaders that do propose have something to propose, and
/// returns the height committed by each round.
async fn commit_a_block(test: &mut Test) -> NodeHeight {
    let (tx, _, _) = test.send_transaction_to_all(Decision::Commit, 1, 2, 1).await;
    test.wait_for_transaction_seen(TestVnDestination::All, tx.id()).await;
    let (_, _, _, height) = test.on_block_committed().await;
    height
}

/// A validator that stops proposing is charged a missed proposal for each of its views that the
/// committee had to fill with a dummy block, and is suspended once it has missed enough of them.
/// Until its next probation slot comes due it stays suspended, whatever the rest of the committee
/// does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_absent_validator_is_suspended_and_stays_suspended() {
    setup_logger();
    let mut test = start_test(vec!["1", "2", "3", "4", "5"], STAYS_SUSPENDED).await;

    let absent = TestAddress::new("4");
    test.network().go_offline(absent.clone()).await;
    test.start_epoch(Epoch(1)).await;

    while liveness_state_of(&test, "1", &absent, &STAYS_SUSPENDED) != LivenessState::Suspended {
        let height = commit_a_block(&mut test).await;
        assert!(
            height < NodeHeight(40),
            "{absent} was not suspended after {height} committed blocks"
        );
    }

    let suspended_at = stats_for(&test, "1", &absent);
    assert!(suspended_at.missed_proposals >= SUSPEND_AFTER_MISSED);
    assert_eq!(suspended_at.votes_since_suspended, 0);

    // Nothing the committee does lifts it: only its own participation or the wait does.
    for _ in 0..5 {
        commit_a_block(&mut test).await;
        assert_eq!(
            liveness_state_of(&test, "1", &absent, &STAYS_SUSPENDED),
            LivenessState::Suspended
        );
    }

    test.stop();
    test.assert_clean_shutdown_except(&[absent]).await;
}

/// Once a validator is suspended its slot is remapped to the next validator that is not, so the
/// committee stops filling views for it: no dummy block, and no further missed proposal charged to
/// it. Views are remapped rather than skipped, so no timeout certificate is needed either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_suspended_validators_slot_is_skipped() {
    setup_logger();
    let mut test = start_test(vec!["1", "2", "3", "4", "5"], STAYS_SUSPENDED).await;

    let absent = TestAddress::new("4");
    test.network().go_offline(absent.clone()).await;
    test.start_epoch(Epoch(1)).await;

    while liveness_state_of(&test, "1", &absent, &STAYS_SUSPENDED) != LivenessState::Suspended {
        let height = commit_a_block(&mut test).await;
        assert!(
            height < NodeHeight(40),
            "{absent} was not suspended after {height} committed blocks"
        );
    }

    let charged_when_suspended = stats_for(&test, "1", &absent).missed_proposals;

    // Long enough for the round robin to come back around to the suspended validator several times.
    // Getting through this loop at all is half the assertion: a skipped view is remapped rather than
    // left to time out, so the committee keeps committing without it.
    for _ in 0..10 {
        commit_a_block(&mut test).await;
    }

    let stats = stats_for(&test, "1", &absent);
    assert_eq!(
        stats.missed_proposals, charged_when_suspended,
        "{absent} was charged for views it was skipped for"
    );
    assert_eq!(
        liveness_state_of(&test, "1", &absent, &STAYS_SUSPENDED),
        LivenessState::Suspended
    );

    test.stop();
    test.assert_clean_shutdown_except(&[absent]).await;
}

/// A validator that comes back votes, earns a probation slot, proposes in it and is back to normal:
/// suspension is a liveness accelerator, not a punishment, and nothing outside consensus is needed
/// to lift it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_returning_validator_is_restored() {
    setup_logger();
    let returning = TestAddress::new("4");
    let (message_filter, is_muted) = mute_proposals_of(&returning);
    let mut test = start_test_with_filter(vec!["1", "2", "3", "4", "5"], SHORT_PROBATION, Some(message_filter)).await;

    test.start_epoch(Epoch(1)).await;
    commit_a_block(&mut test).await;
    is_muted.store(true, Ordering::SeqCst);

    // Suspended is short-lived here: two counted votes earn the probation slot, so polling for the
    // state can miss it and leave the validator muted through that slot. The missed-proposal count
    // only rises while it is muted, so it is a condition the loop cannot step past.
    while stats_for(&test, "1", &returning).missed_proposals < SUSPEND_AFTER_MISSED {
        let height = commit_a_block(&mut test).await;
        assert!(
            height < NodeHeight(40),
            "{returning} was not suspended after {height} committed blocks"
        );
    }

    is_muted.store(false, Ordering::SeqCst);

    let mut saw_probation = false;
    loop {
        let height = commit_a_block(&mut test).await;
        match liveness_state_of(&test, "1", &returning, &SHORT_PROBATION) {
            LivenessState::Probation => saw_probation = true,
            LivenessState::Normal => break,
            LivenessState::Suspended => {},
        }
        assert!(
            height < NodeHeight(60),
            "{returning} was not restored after {height} committed blocks: {:?}",
            stats_for(&test, "1", &returning)
        );
    }

    assert!(
        saw_probation,
        "{returning} went straight back to normal without a probation slot"
    );
    let stats = stats_for(&test, "1", &returning);
    assert_eq!(stats.missed_proposals, 0);
    assert_eq!(stats.probation_failures, 0);
    assert_eq!(stats.votes_since_suspended, 0);

    test.stop();
    test.assert_clean_shutdown().await;
}

/// Two validators next to each other in the rotation are both skipped: the walk that picks the
/// effective leader passes over each one it finds suspended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adjacent_suspended_validators_are_both_skipped() {
    setup_logger();
    // f = 2 needs seven nodes.
    let mut test = start_test(vec!["1", "2", "3", "4", "5", "6", "7"], STAYS_SUSPENDED).await;

    let (first, second) = (TestAddress::new("4"), TestAddress::new("5"));
    test.network().go_offline(first.clone()).await;
    test.network().go_offline(second.clone()).await;
    test.start_epoch(Epoch(1)).await;

    while liveness_state_of(&test, "1", &first, &STAYS_SUSPENDED) != LivenessState::Suspended ||
        liveness_state_of(&test, "1", &second, &STAYS_SUSPENDED) != LivenessState::Suspended
    {
        let height = commit_a_block(&mut test).await;
        assert!(
            height < NodeHeight(60),
            "{first} and {second} were not both suspended after {height} committed blocks"
        );
    }

    let charged = (
        stats_for(&test, "1", &first).missed_proposals,
        stats_for(&test, "1", &second).missed_proposals,
    );
    for _ in 0..10 {
        commit_a_block(&mut test).await;
    }

    assert_eq!(
        (
            stats_for(&test, "1", &first).missed_proposals,
            stats_for(&test, "1", &second).missed_proposals
        ),
        charged,
        "a skipped validator was charged for a view it never had"
    );

    test.stop();
    test.assert_clean_shutdown_except(&[first, second]).await;
}

/// Which messages reach whom in
/// [`a_proposal_seen_by_part_of_the_committee_after_a_dummy_gap_does_not_split_it`].
#[derive(Default)]
struct PartialDelivery {
    is_armed: bool,
    /// The height of the absent validator's proposal that nobody sees, which leaves a dummy block that
    /// suspends it.
    missed: Option<NodeHeight>,
    /// Its next proposal, which only part of the committee sees and which never gets a certificate.
    partial: Option<BlockId>,
    partial_height: Option<NodeHeight>,
}

impl PartialDelivery {
    /// Whether a proposal of `block` from the absent validator reaches `to`.
    fn delivers_proposal(&mut self, block: &Block, to: &TestAddress, starved: &TestAddress) -> bool {
        let missed = *self.missed.get_or_insert(block.height());
        if block.height() == missed {
            return false;
        }
        let partial = *self.partial.get_or_insert(*block.id());
        self.partial_height.get_or_insert(block.height());
        *block.id() != partial || to != starved
    }

    fn is_partial(&self, block_id: &BlockId) -> bool {
        self.partial.as_ref() == Some(block_id)
    }
}

/// A validator that misses the view that suspends it and then shows its next proposal to only part
/// of the committee, voting for it nowhere, leaves the nodes that saw the proposal having committed
/// through the dummy block and the rest not. Every node still holds the blocks the next proposal is
/// justified by, so all of them pick its leader from the same liveness state and keep committing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_proposal_seen_by_part_of_the_committee_after_a_dummy_gap_does_not_split_it() {
    setup_logger();
    let thresholds = LivenessThresholds {
        suspend_after_missed: 1,
        ..STAYS_SUSPENDED
    };
    let absent = TestAddress::new("4");
    // Validator 3 leads the view two after each of the absent validator's, so it proposes the block that
    // follows the timeout. A starved proposer commits through the dummy block by processing its own
    // proposal, so the starved validator is one that does not.
    let starved = TestAddress::new("2");
    let state = Arc::new(std::sync::Mutex::new(PartialDelivery::default()));

    let filter: MessageFilter = {
        let (absent, starved, state) = (absent.clone(), starved.clone(), state.clone());
        Box::new(move |from, to, msg| {
            let mut state = state.lock().unwrap();
            if !state.is_armed {
                return true;
            }
            // The partially delivered block never reaches the starved validator by catch-up either, as
            // when it has been pruned as an orphan by the time that validator asks for it.
            if let HotstuffMessage::CatchUpPage(page) = msg {
                return *to != starved ||
                    page.blocks
                        .iter()
                        .chain(&page.leaf)
                        .all(|proposal| !state.is_partial(proposal.block.id()));
            }
            if *from != absent {
                return true;
            }
            // The absent validator withholds every vote for its partially delivered block, including the
            // one a NEWVIEW carries, so that block never reaches a quorum.
            match msg {
                HotstuffMessage::Proposal(proposal) => state.delivers_proposal(&proposal.block, to, &starved),
                HotstuffMessage::Vote(vote) => !state.is_partial(&vote.vote.block_id),
                HotstuffMessage::NewView(new_view) => new_view
                    .last_vote
                    .as_ref()
                    .is_none_or(|vote| !state.is_partial(&vote.block_id)),
                _ => true,
            }
        })
    };
    let mut test = start_test_with_filter(vec!["1", "2", "3", "4"], thresholds, Some(filter)).await;

    test.start_epoch(Epoch(1)).await;
    commit_a_block(&mut test).await;
    state.lock().unwrap().is_armed = true;

    while state.lock().unwrap().partial.is_none() {
        let height = commit_a_block(&mut test).await;
        assert!(
            height < NodeHeight(40),
            "{absent} did not propose twice after {height} committed blocks"
        );
    }

    let partial = state
        .lock()
        .unwrap()
        .partial_height
        .expect("set with the partial block");
    while committed_by(&test, "1") < partial + NodeHeight(10) {
        commit_a_block(&mut test).await;
    }
    for observer in ["1", "2", "3"] {
        let committed = committed_by(&test, observer);
        assert!(
            committed > partial,
            "validator {observer} stopped committing at {committed}, below the partially delivered block at {partial}",
        );
    }

    test.stop();
    test.assert_clean_shutdown().await;
}

fn committed_by(test: &Test, observer: &str) -> NodeHeight {
    test.validators()[&TestAddress::new(observer)]
        .state_store()
        .with_read_tx(|tx| LastExecuted::get(tx, Epoch(1)))
        .unwrap()
        .height
}
