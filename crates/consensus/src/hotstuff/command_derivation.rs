//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Builds the transaction commands of a local block from this node's own pool record and execution. The proposer
//! emits what it derives. A replica derives the same from its own record and execution and votes only if the result
//! equals what was proposed, so the two disagree only where their inputs do.

use std::{fmt, fmt::Display, num::NonZeroU64};

use tari_consensus_types::Decision;
use tari_engine_types::substate::SubstateDiff;
use tari_ootle_common_types::{Epoch, ShardGroup, committee::CommitteeInfo};
use tari_ootle_storage::consensus_models::{
    Command,
    InvalidEvidenceReason,
    LeaderFee,
    LocalOnlyAtom,
    LockedEpoch,
    MultiShardAtom,
    NoVoteReason,
    TransactionExecution,
    TransactionPoolRecord,
};
use tari_ootle_transaction::TransactionId;

use crate::hotstuff::{
    error::HotStuffError,
    transaction_manager::{EvidenceOrExecution, LocalPreparedTransaction, MultiShardPreparedTransaction},
};

/// A transaction command derived for a block, with what including it changes.
#[derive(Debug)]
pub(super) struct DerivedCommand {
    pub command: Command,
    /// The pool record as the command leaves it, before it moves to its next stage.
    pub pool_record: TransactionPoolRecord,
    /// The execution the command is derived from. A transaction that pledges its local inputs to foreign shard
    /// groups has none until it has every input.
    pub execution: Option<TransactionExecution>,
    /// The leader fee the block pays for this command.
    pub leader_fee: u64,
    /// This shard group's portion of the exhaust burn the block accumulates for this command.
    pub exhaust_burn: u64,
}

impl DerivedCommand {
    /// The diff the block applies for this command: a committing LocalOnly command's execution diff. Every other
    /// command's diff is applied when the transaction finalizes.
    pub fn committed_diff(&self) -> Option<&SubstateDiff> {
        self.command
            .local_only()
            .filter(|atom| atom.decision.is_commit())
            .and(self.execution.as_ref())
            .and_then(|execution| execution.result().finalize.any_accept())
    }
}

/// The two commands a transaction at the New stage that involves foreign shard groups can be sequenced with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MultiShardCommandKind {
    LocalPrepare,
    LocalAccept,
}

impl MultiShardCommandKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalPrepare => "LocalPrepare",
            Self::LocalAccept => "LocalAccept",
        }
    }
}

impl Display for MultiShardCommandKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a transaction prepared as local-only cannot be sequenced as a LocalOnly command. A local-only execution's
/// evidence names exactly the local shard group, so a proposer's own preparation never produces either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum LocalOnlyRefusal {
    #[error("local-only evidence names {num_shard_groups} shard groups")]
    EvidenceSpansShardGroups { num_shard_groups: usize },
    #[error("local shard group {shard_group} is not in the local-only evidence")]
    LocalShardGroupNotInEvidence { shard_group: ShardGroup },
}

impl From<LocalOnlyRefusal> for NoVoteReason {
    fn from(refusal: LocalOnlyRefusal) -> Self {
        match refusal {
            LocalOnlyRefusal::EvidenceSpansShardGroups { .. } => NoVoteReason::LocalOnlyProposedForMultiShard,
            LocalOnlyRefusal::LocalShardGroupNotInEvidence { shard_group } => NoVoteReason::InvalidEvidence {
                reason: InvalidEvidenceReason::MissingInvolvedShardGroup { shard_group },
            },
        }
    }
}

/// Derives the LocalOnly command for a transaction at the New stage that prepared as local-only.
pub(super) fn derive_local_only_command(
    mut pool_record: TransactionPoolRecord,
    prepared: LocalPreparedTransaction,
    local_committee_info: &CommitteeInfo,
) -> Result<DerivedCommand, LocalOnlyRefusal> {
    let (LocalPreparedTransaction::Accept { execution, .. } | LocalPreparedTransaction::EarlyAbort { execution }) =
        prepared;
    pool_record
        .set_local_decision(execution.decision())
        .set_transaction_fee(execution.transaction_fee())
        .set_exhaust_burn(execution.exhaust_burn())
        .set_evidence(execution.to_evidence(
            local_committee_info.num_preshards(),
            local_committee_info.num_committees(),
        ));

    let (leader_fee, exhaust_burn) = if pool_record.current_decision().is_commit() {
        // A LocalOnly transaction involves exactly the local shard group, so its leader fee is calculated with one
        // involved shard group and it accounts for the entire exhaust burn.
        let num_shard_groups = pool_record.evidence().num_shard_groups();
        if num_shard_groups != 1 {
            return Err(LocalOnlyRefusal::EvidenceSpansShardGroups { num_shard_groups });
        }
        let leader_fee = pool_record.calculate_leader_fee(NonZeroU64::new(1).expect("1 > 0"));
        let shard_group = local_committee_info.shard_group();
        let exhaust_burn = pool_record
            .evidence()
            .exhaust_burn_portion(leader_fee.exhaust_burn(), shard_group)
            .ok_or(LocalOnlyRefusal::LocalShardGroupNotInEvidence { shard_group })?;
        let fee = leader_fee.fee();
        pool_record.set_leader_fee(leader_fee);
        (fee, exhaust_burn)
    } else {
        pool_record.no_leader_fee();
        (0, 0)
    };

    Ok(DerivedCommand {
        command: Command::LocalOnly(pool_record.get_local_only_atom()),
        pool_record,
        execution: Some(execution),
        leader_fee,
        exhaust_burn,
    })
}

/// Derives the command for a transaction at the New stage that prepared as involving foreign shard groups: LocalAccept
/// if it aborts or this shard group only creates its outputs, otherwise LocalPrepare. Neither adds to the block's
/// leader fee or exhaust burn.
pub(super) fn derive_new_multishard_command(
    mut pool_record: TransactionPoolRecord,
    prepared: MultiShardPreparedTransaction,
    local_committee_info: &CommitteeInfo,
) -> Result<DerivedCommand, HotStuffError> {
    let local_shard_group = local_committee_info.shard_group();
    let execution = match prepared.into_evidence_or_execution() {
        EvidenceOrExecution::Execution {
            execution,
            fee_intent_only,
        } => {
            // CASE: All inputs are local and outputs are foreign (i.e. the transaction is executed), or all inputs are
            // foreign, this shard group is output-only and has received every pledge.
            pool_record.update_from_execution(
                local_committee_info.num_preshards(),
                local_committee_info.num_committees(),
                &execution,
            );
            if fee_intent_only {
                pool_record.set_fee_intent_only(true);
            }

            // TODO: this is kinda hacky - we may not be involved in the transaction after ABORT execution, but this
            // would be invalid so we ensure that we are added to evidence. Ideally, we wouldn't sequence this
            // transaction at all - investigate.
            pool_record.evidence_mut().add_shard_group(local_shard_group);

            if execution.decision().is_commit() && !pool_record.evidence().has_inputs(local_shard_group) {
                let num_involved_shard_groups = pool_record.evidence().num_shard_groups();
                let involved = NonZeroU64::new(num_involved_shard_groups as u64)
                    .ok_or_else(|| HotStuffError::InvariantError("Number of involved shard groups is 0".to_string()))?;
                let leader_fee = pool_record.calculate_leader_fee(involved);
                pool_record.set_leader_fee(leader_fee);
            }
            Some(*execution)
        },
        EvidenceOrExecution::Evidence { evidence } => {
            // CASE: All local inputs were resolved. Consensus continues to gather the foreign inputs. Evidence the
            // record already holds from foreign proposals is kept, so the local inputs are merged into it.
            pool_record
                .set_local_decision(Decision::Commit)
                .merge_evidence(evidence);
            pool_record.evidence_mut().add_shard_group(local_shard_group);
            None
        },
    };

    let atom = pool_record.get_current_multi_shard_atom()?;
    let command = if pool_record.current_decision().is_abort() ||
        pool_record.evidence().is_committee_output_only(local_shard_group)
    {
        // Neither an aborting transaction nor one whose foreign shard groups have prepared every input needs a
        // prepare phase here
        Command::LocalAccept(atom)
    } else {
        Command::LocalPrepare(atom)
    };

    Ok(DerivedCommand {
        command,
        pool_record,
        execution,
        leader_fee: 0,
        exhaust_burn: 0,
    })
}

/// The reason a replica refuses `proposed` when it derived `derived` for the same transaction. Fields are compared in
/// a fixed order, so a proposal that differs in several is refused for the first.
pub(super) fn local_only_disagreement(derived: &LocalOnlyAtom, proposed: &LocalOnlyAtom) -> Option<NoVoteReason> {
    if derived.decision != proposed.decision {
        return Some(NoVoteReason::DecisionDisagreement {
            local: derived.decision,
            remote: proposed.decision,
        });
    }
    if derived.transaction_fee != proposed.transaction_fee {
        return Some(NoVoteReason::FeeDisagreement);
    }
    leader_fee_disagreement(derived.leader_fee.as_ref(), proposed.leader_fee.as_ref())
}

/// The LocalPrepare or LocalAccept command `command` is, as derived for a transaction at the New stage.
pub(super) fn as_new_multishard_command(command: &Command) -> Option<(MultiShardCommandKind, &MultiShardAtom)> {
    match command {
        Command::LocalPrepare(atom) => Some((MultiShardCommandKind::LocalPrepare, atom)),
        Command::LocalAccept(atom) => Some((MultiShardCommandKind::LocalAccept, atom)),
        _ => None,
    }
}

/// The reason a replica refuses a `proposed_kind` command for a transaction at the New stage when it derived
/// `derived_kind` with `derived`. Fields are compared in a fixed order, so a proposal that differs in several is
/// refused for the first.
pub(super) fn new_multishard_disagreement(
    derived_kind: MultiShardCommandKind,
    derived: &MultiShardAtom,
    proposed_kind: MultiShardCommandKind,
    proposed: &MultiShardAtom,
) -> Option<NoVoteReason> {
    if derived.decision != proposed.decision {
        return Some(NoVoteReason::DecisionDisagreement {
            local: derived.decision,
            remote: proposed.decision,
        });
    }
    if let Some(reason) = fee_intent_only_disagreement(derived.fee_intent_only, proposed) {
        return Some(reason);
    }
    if derived_kind != proposed_kind {
        return Some(NoVoteReason::CommandDisagreement {
            transaction_id: proposed.id,
            local: derived_kind.as_str(),
            remote: proposed_kind.as_str(),
        });
    }
    if let Some(reason) = outcome_disagreement(derived, proposed) {
        return Some(reason);
    }
    if derived.transaction_fee != proposed.transaction_fee {
        return Some(NoVoteReason::FeeDisagreement);
    }
    if let Some(reason) = leader_fee_disagreement(derived.leader_fee.as_ref(), proposed.leader_fee.as_ref()) {
        return Some(reason);
    }
    if derived.evidence != proposed.evidence {
        return Some(NoVoteReason::InvalidEvidence {
            reason: InvalidEvidenceReason::MismatchedEvidence,
        });
    }
    locked_epoch_disagreement(Some(&derived.locked_epoch), proposed)
}

/// How much of the evidence of a multi-shard atom a replica holds the proposer to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EvidenceMatch {
    /// Every field, including the certificates each shard group's evidence carries.
    Exact,
    /// The pledges only. A LocalAccept is derived before this block's foreign proposals add their certificates on
    /// some members, so only what the transaction pledges is agreed on at that point.
    Pledges,
}

/// The reason a replica refuses the multi-shard `proposed` atom of a command for a transaction at the LocalPrepared or
/// LocalAccepted stage when it derived `derived`. Fields are compared in a fixed order, so a proposal that differs in
/// several is refused for the first.
pub(super) fn multishard_disagreement(
    derived: &MultiShardAtom,
    proposed: &MultiShardAtom,
    evidence_match: EvidenceMatch,
) -> Option<NoVoteReason> {
    if derived.decision != proposed.decision {
        return Some(NoVoteReason::DecisionDisagreement {
            local: derived.decision,
            remote: proposed.decision,
        });
    }
    if let Some(reason) = fee_intent_only_disagreement(derived.fee_intent_only, proposed) {
        return Some(reason);
    }
    if let Some(reason) = outcome_disagreement(derived, proposed) {
        return Some(reason);
    }
    if derived.transaction_fee != proposed.transaction_fee {
        return Some(NoVoteReason::FeeDisagreement);
    }
    if let Some(reason) = leader_fee_disagreement(derived.leader_fee.as_ref(), proposed.leader_fee.as_ref()) {
        return Some(reason);
    }
    let evidence_matches = match evidence_match {
        EvidenceMatch::Exact => derived.evidence == proposed.evidence,
        EvidenceMatch::Pledges => derived.evidence.eq_pledges(&proposed.evidence),
    };
    if !evidence_matches {
        return Some(NoVoteReason::InvalidEvidence {
            reason: InvalidEvidenceReason::MismatchedEvidence,
        });
    }
    locked_epoch_disagreement(Some(&derived.locked_epoch), proposed)
}

/// The reason a replica refuses `proposed` when the transaction is pinned to `local` here. Every shard group involved
/// in the transaction adopts the pin the atom carries, so the atom must carry the pin the transaction executes under.
pub(super) fn locked_epoch_disagreement(
    local: Option<&LockedEpoch>,
    proposed: &MultiShardAtom,
) -> Option<NoVoteReason> {
    (local != Some(&proposed.locked_epoch)).then(|| NoVoteReason::LockedEpochDisagreement {
        transaction_id: proposed.id,
        local: local.cloned(),
        proposed: proposed.locked_epoch.clone(),
    })
}

/// A transaction at the New stage that cannot be sequenced yet: either its signed minimum epoch has not been reached
/// or it is already pinned to a later epoch than the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EpochBeforeTransactionWindow {
    PinnedAfterBlock { locked_epoch: Epoch, block_epoch: Epoch },
    BeforeMinEpoch { min_epoch: Epoch, block_epoch: Epoch },
}

impl EpochBeforeTransactionWindow {
    pub fn into_no_vote(self, transaction_id: TransactionId) -> NoVoteReason {
        match self {
            Self::PinnedAfterBlock {
                locked_epoch,
                block_epoch,
            } => NoVoteReason::LockedEpochAfterBlock {
                transaction_id,
                locked_epoch,
                block_epoch,
            },
            Self::BeforeMinEpoch { min_epoch, block_epoch } => NoVoteReason::MinEpochAfterBlock {
                transaction_id,
                min_epoch,
                block_epoch,
            },
        }
    }
}

/// Pins a transaction at the New stage for sequencing in a block pinned to `block_locked_epoch`.
///
/// A shard group holding inputs of the transaction pins it to the earliest pin of any block that prepares it, its own
/// included, and every input shard group converges on that pin before sending its LocalAccept. A shard group holding
/// none of its inputs learns that pin from the foreign LocalAccepts, which all carry it, and must execute under exactly
/// it: its own block's pin may be earlier, or name a lower rate for the same epoch. Such a shard group waits until its
/// own epoch reaches the pin, so no block carries a transaction pinned to a later epoch than the block.
pub(super) fn pin_new_transaction(
    pool_record: &mut TransactionPoolRecord,
    min_epoch: Option<Epoch>,
    block_locked_epoch: &LockedEpoch,
    local_shard_group: ShardGroup,
) -> Result<(), EpochBeforeTransactionWindow> {
    if let Some(min_epoch) = min_epoch &&
        min_epoch > block_locked_epoch.epoch()
    {
        return Err(EpochBeforeTransactionWindow::BeforeMinEpoch {
            min_epoch,
            block_epoch: block_locked_epoch.epoch(),
        });
    }
    match pool_record.locked_epoch() {
        Some(pin) if !pool_record.evidence().has_inputs(local_shard_group) => {
            if pin.epoch() > block_locked_epoch.epoch() {
                return Err(EpochBeforeTransactionWindow::PinnedAfterBlock {
                    locked_epoch: pin.epoch(),
                    block_epoch: block_locked_epoch.epoch(),
                });
            }
        },
        _ => {
            pool_record.update_locked_epoch(block_locked_epoch.clone());
        },
    }
    Ok(())
}

/// The reason a replica refuses `proposed` when it commits a different part of the transaction than the leader.
pub(super) fn fee_intent_only_disagreement(
    local_fee_intent_only: bool,
    proposed: &MultiShardAtom,
) -> Option<NoVoteReason> {
    (local_fee_intent_only != proposed.fee_intent_only).then_some(NoVoteReason::FeeIntentOnlyDisagreement {
        transaction_id: proposed.id,
        local_fee_intent_only,
        proposed_fee_intent_only: proposed.fee_intent_only,
    })
}

/// The reason a replica refuses `proposed` when it names another outcome than the replica derived. The other shard
/// groups compare the committed outcome with theirs, so a wrong one would abort the transaction everywhere.
fn outcome_disagreement(derived: &MultiShardAtom, proposed: &MultiShardAtom) -> Option<NoVoteReason> {
    (derived.outcome_hash != proposed.outcome_hash).then_some(NoVoteReason::OutcomeDisagreement {
        transaction_id: proposed.id,
        local: derived.outcome_hash,
        proposed: proposed.outcome_hash,
    })
}

fn leader_fee_disagreement(derived: Option<&LeaderFee>, proposed: Option<&LeaderFee>) -> Option<NoVoteReason> {
    match (derived, proposed) {
        (Some(_), None) => Some(NoVoteReason::NoLeaderFee),
        (derived, proposed) if derived != proposed => Some(NoVoteReason::LeaderFeeDisagreement),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use tari_common_types::types::PrivateKey;
    use tari_consensus_types::Decision;
    use tari_engine_types::{commit_result::AbortReason, fees::ExhaustBurnRate};
    use tari_ootle_common_types::{Epoch, NumPreshards, VotePower, committee::CommitteeInfo};
    use tari_ootle_storage::consensus_models::{Evidence, LockedEpoch, TransactionPoolRecord};
    use tari_ootle_transaction::Transaction;

    use super::*;
    use crate::hotstuff::{substate_store::LockStatus, transaction_manager::PreparedTransaction};

    #[test]
    fn derive_new_multishard_command_includes_local_shard_group_in_evidence() {
        let num_preshards = NumPreshards::P256;
        let mut groups = num_preshards.all_shard_groups_iter(2);
        let foreign_group = groups.next().unwrap();
        let local_group = groups.next().unwrap();
        let committee_info = CommitteeInfo::new(num_preshards, 4, 2, local_group, Epoch(1), VotePower::of(1));

        let transaction = Transaction::builder_localnet(Epoch(10)).build_and_seal(&PrivateKey::from(1u64));
        let mut foreign_only_evidence = Evidence::empty();
        foreign_only_evidence.add_shard_group(foreign_group);

        let mut pool_record = TransactionPoolRecord::new_from_transaction(&transaction, foreign_only_evidence.clone());
        pool_record.update_locked_epoch(LockedEpoch::new(
            Epoch(1),
            Default::default(),
            ExhaustBurnRate::try_new(0).unwrap(),
        ));
        pool_record.set_remote_decision(Decision::Abort(AbortReason::ExecutionFailure));

        let PreparedTransaction::MultiShard(prepared) =
            PreparedTransaction::new_multishard_evidence(foreign_only_evidence, LockStatus::new())
        else {
            unreachable!();
        };

        let derived = derive_new_multishard_command(pool_record, prepared, &committee_info).unwrap();
        let Command::LocalAccept(atom) = derived.command else {
            panic!("expected LocalAccept, got {:?}", derived.command);
        };
        assert!(atom.evidence.has(&local_group));
        assert!(derived.pool_record.evidence().has(&local_group));
    }
}
