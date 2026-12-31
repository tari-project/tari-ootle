//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use tari_consensus_types::{BlockId, Decision};
use tari_engine_types::substate::SubstateId;
use tari_ootle_common_types::{Epoch, ShardGroup, SubstateVersion, ValidatorSetHash, displayable::Displayable};
use tari_ootle_transaction::TransactionId;
use tari_sidechain::FixedHash;
use tari_template_lib_types::Hash32;

use crate::consensus_models::{LockedEpoch, TransactionPoolStage};

#[derive(Debug, Clone, thiserror::Error)]
pub enum NoVoteReason {
    #[error("Already voted at this height. Not voting again.")]
    AlreadyVotedAtHeight,
    #[error("Stage disagreement. Expected: {expected:?}, Actual: {stage:?}")]
    StageDisagreement {
        expected: TransactionPoolStage,
        stage: TransactionPoolStage,
    },
    #[error("Stage transaction not applicable. {current}->{next} output-only={is_output_only} decision: {decision}")]
    StageTransitionNotApplicable {
        current: TransactionPoolStage,
        next: TransactionPoolStage,
        is_output_only: bool,
        decision: Decision,
    },
    #[error("The leader proposed {remote} for transaction {transaction_id}, but this node derives {local}")]
    CommandDisagreement {
        transaction_id: TransactionId,
        local: &'static str,
        remote: &'static str,
    },
    #[error("The transaction is not in the pool")]
    TransactionNotInPool,
    #[error("Decision disagreement. Local: {local:?}, Remote: {remote:?}")]
    DecisionDisagreement { local: Decision, remote: Decision },
    #[error("Proposed invalid command SomeAccept(Commit, {transaction_id}) in {block_id}")]
    SomeAcceptAtomMustBeAbort {
        transaction_id: TransactionId,
        block_id: BlockId,
    },
    #[error("Proposed invalid command AllAccept(Abort, {transaction_id}) in {block_id}")]
    AllAcceptMustBeCommit {
        transaction_id: TransactionId,
        block_id: BlockId,
    },
    #[error("Fee disagreement")]
    FeeDisagreement,
    #[error(
        "The leader proposed that transaction {transaction_id} commits {}, but this node commits {}",
        commit_scope(*proposed_fee_intent_only),
        commit_scope(*local_fee_intent_only)
    )]
    FeeIntentOnlyDisagreement {
        transaction_id: TransactionId,
        local_fee_intent_only: bool,
        proposed_fee_intent_only: bool,
    },
    #[error(
        "Transaction {transaction_id} commits {}, but the execution this node holds for it commits {}",
        commit_scope(*fee_intent_only),
        commit_scope(*execution_fee_intent_only)
    )]
    FeeIntentExecutionMismatch {
        transaction_id: TransactionId,
        fee_intent_only: bool,
        execution_fee_intent_only: bool,
    },
    #[error(
        "The leader proposed that transaction {transaction_id} executes to outcome {}, but this node executes it to {}",
        proposed.display(),
        local.display()
    )]
    OutcomeDisagreement {
        transaction_id: TransactionId,
        local: Option<Hash32>,
        proposed: Option<Hash32>,
    },
    #[error(
        "The shard groups involved in transaction {transaction_id} agree on outcome {}, but the execution this node \
         holds for it has outcome {}",
        agreed.display(),
        executed.display()
    )]
    OutcomeExecutionMismatch {
        transaction_id: TransactionId,
        agreed: Option<Hash32>,
        executed: Option<Hash32>,
    },
    #[error("Leader fee disagreement")]
    LeaderFeeDisagreement,
    #[error("Total leader fee disagreement")]
    TotalLeaderFeeDisagreement,
    #[error("Total accumulated exhaust burn disagreement")]
    TotalExhaustBurnDisagreement,
    #[error("No leader fee")]
    NoLeaderFee,
    #[error("Local only proposed for multi shard")]
    LocalOnlyProposedForMultiShard,
    #[error("Multi shard proposed for local only")]
    MultiShardProposedForLocalOnly,
    #[error("Foreign proposal command in block missing")]
    ForeignProposalCommandInBlockMissing,
    #[error("Foreign proposal already proposed")]
    ForeignProposalAlreadyProposed,
    #[error("Foreign proposal not received")]
    ForeignProposalNotReceived,
    #[error("Foreign proposal already confirmed")]
    ForeignProposalAlreadyConfirmed,
    #[error("Foreign proposal processing failed")]
    ForeignProposalProcessingFailed,
    #[error("The leader proposed foreign proposal {block_id}, which failed validation when this node received it")]
    ForeignProposalInvalid { block_id: BlockId },
    #[error("The leader named shard group {atom} for foreign proposal {block_id}, but the proposal is from {actual}")]
    ForeignProposalShardGroupMismatch {
        block_id: BlockId,
        atom: ShardGroup,
        actual: ShardGroup,
    },
    #[error("The node is not at the end of the epoch")]
    NotEndOfEpoch,
    #[error("The node is not at the end of the epoch and other commands are present")]
    EndOfEpochWithOtherCommands,
    #[error("The proposer included commands in a block that extends the end-of-epoch block")]
    CommandsAfterEndOfEpoch,
    #[error(
        "The proposer ended an epoch that changes the number of committees while a cross-shard transaction is still \
         in LocalPrepared"
    )]
    EndOfEpochWithTransactionsInLocalPrepared,
    #[error("End-of-epoch next-epoch hash mismatch. Local oracle: {local}, proposed: {proposed}")]
    EndOfEpochHashMismatch { local: FixedHash, proposed: FixedHash },
    #[error(
        "End-of-epoch next-epoch hash cannot be ratified: local oracle has not observed the next epoch boundary block"
    )]
    EndOfEpochHashNotObserved,
    #[error("End-of-epoch block does not name the exhaust burn rate the next epoch opens at")]
    EndOfEpochBurnRateMissing,
    #[error("End-of-epoch next-epoch exhaust burn rate mismatch. Local: {local_bps}bps, proposed: {proposed_bps}bps")]
    EndOfEpochBurnRateMismatch { local_bps: u16, proposed_bps: u16 },
    #[error("End-of-epoch block does not name the next epoch's validator set hash")]
    EndOfEpochValidatorSetMissing,
    #[error(
        "End-of-epoch next-epoch validator set hash cannot be ratified: this node has not assigned the next epoch's \
         committees"
    )]
    EndOfEpochValidatorSetNotKnown,
    #[error("End-of-epoch next-epoch validator set hash mismatch. Local: {local}, proposed: {proposed}")]
    EndOfEpochValidatorSetMismatch {
        local: ValidatorSetHash,
        proposed: ValidatorSetHash,
    },
    #[error("The state Merkle root does not match")]
    StateMerkleRootMismatch,
    #[error("Not all foreign input pledges are present")]
    NotAllForeignInputPledges,
    #[error(
        "{command} proposed for transaction {transaction_id} at stage {stage} before the shard groups involved in it \
         were ready"
    )]
    ProposedBeforeShardGroupsReady {
        transaction_id: TransactionId,
        stage: TransactionPoolStage,
        command: &'static str,
    },
    #[error("Invalid evidence")]
    InvalidEvidence { reason: InvalidEvidenceReason },
    #[error("Block transaction execution weight {total_weight} exceeds the maximum {max_weight}")]
    BlockWeightExceeded { total_weight: u64, max_weight: u64 },
    #[error("Block wasm execution points {total_points} exceed the maximum {max_points}")]
    BlockExecutionPointsExceeded { total_points: u64, max_points: u64 },
    #[error("Block puts up {total_bytes} bytes of substates in one shard, exceeding the maximum {max_bytes}")]
    BlockShardOutputBytesExceeded { total_bytes: usize, max_bytes: usize },
    #[error(
        "Block pledges {total_bytes} bytes of input substates to foreign shard groups, exceeding the maximum \
         {max_bytes}"
    )]
    BlockPledgeBytesExceeded { total_bytes: usize, max_bytes: usize },
    #[error("Block pledges {substate_id} to foreign shard groups at both version {pledged} and version {requested}")]
    BlockPledgesConflictingVersions {
        substate_id: SubstateId,
        pledged: SubstateVersion,
        requested: SubstateVersion,
    },
    #[error(
        "Block loads {total_bytes} bytes of input substates to execute its transactions, exceeding the maximum \
         {max_bytes}"
    )]
    BlockInputLoadBytesExceeded { total_bytes: usize, max_bytes: usize },
    #[error(
        "Block carries {num_proposals} foreign proposals totalling {total_bytes} bytes, exceeding the maximum \
         {max_bytes}"
    )]
    BlockForeignProposalBytesExceeded {
        num_proposals: usize,
        total_bytes: usize,
        max_bytes: usize,
    },
    /// Locking succeeded but the transaction's state diff does not apply over the pending store. An honest proposer
    /// skips such a transaction: the lock rules classify the underlying failure as one that no later block can clear.
    #[error("The proposer proposed a conflicting transaction {transaction_id}: {details}")]
    ConflictingTransactionProposed {
        transaction_id: TransactionId,
        details: String,
    },
    #[error("The leader pinned transaction {transaction_id} to {proposed}, but this node pins it to {}", local.display())]
    LockedEpochDisagreement {
        transaction_id: TransactionId,
        local: Option<LockedEpoch>,
        proposed: LockedEpoch,
    },
    #[error(
        "The leader sequenced transaction {transaction_id}, pinned to {locked_epoch}, in a block of the earlier \
         {block_epoch}"
    )]
    LockedEpochAfterBlock {
        transaction_id: TransactionId,
        locked_epoch: Epoch,
        block_epoch: Epoch,
    },
    #[error(
        "The leader sequenced transaction {transaction_id}, whose minimum epoch is {min_epoch}, in a block of the \
         earlier {block_epoch}"
    )]
    MinEpochAfterBlock {
        transaction_id: TransactionId,
        min_epoch: Epoch,
        block_epoch: Epoch,
    },
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum InvalidEvidenceReason {
    #[error("Expected evidence to contain {shard_group} but it was missing")]
    MissingInvolvedShardGroup { shard_group: ShardGroup },
    #[error("Evidence mismatched")]
    MismatchedEvidence,
    #[error("Not all shard groups prepared in evidence")]
    NotAllShardGroupsPrepared,
}

impl NoVoteReason {
    pub fn as_code_str(&self) -> &'static str {
        match self {
            Self::AlreadyVotedAtHeight => "ShouldNotVote",
            Self::StageDisagreement { .. } => "StageDisagreement",
            Self::StageTransitionNotApplicable { .. } => "StageTransitionNotApplicable",
            Self::CommandDisagreement { .. } => "CommandDisagreement",
            Self::TransactionNotInPool => "TransactionNotInPool",
            Self::DecisionDisagreement { .. } => "DecisionDisagreement",
            Self::SomeAcceptAtomMustBeAbort { .. } => "SomeAcceptAtomMustBeAbort",
            Self::AllAcceptMustBeCommit { .. } => "AllAcceptMustBeCommit",
            Self::FeeDisagreement => "FeeDisagreement",
            Self::FeeIntentOnlyDisagreement { .. } => "FeeIntentOnlyDisagreement",
            Self::FeeIntentExecutionMismatch { .. } => "FeeIntentExecutionMismatch",
            Self::OutcomeDisagreement { .. } => "OutcomeDisagreement",
            Self::OutcomeExecutionMismatch { .. } => "OutcomeExecutionMismatch",
            Self::LeaderFeeDisagreement => "LeaderFeeDisagreement",
            Self::TotalExhaustBurnDisagreement => "TotalExhaustBurnDisagreement",
            Self::NoLeaderFee => "NoLeaderFee",
            Self::LocalOnlyProposedForMultiShard => "LocalOnlyProposedForMultiShard",
            Self::MultiShardProposedForLocalOnly => "MultiShardProposedForLocalOnly",
            Self::ForeignProposalCommandInBlockMissing => "ForeignProposalCommandInBlockMissing",
            Self::ForeignProposalAlreadyProposed => "ForeignProposalAlreadyProposed",
            Self::ForeignProposalNotReceived => "ForeignProposalNotReceived",
            Self::ForeignProposalAlreadyConfirmed => "ForeignProposalAlreadyConfirmed",
            Self::ForeignProposalProcessingFailed => "ForeignProposalProcessingFailed",
            Self::ForeignProposalInvalid { .. } => "ForeignProposalInvalid",
            Self::ForeignProposalShardGroupMismatch { .. } => "ForeignProposalShardGroupMismatch",
            Self::NotEndOfEpoch => "NotEndOfEpoch",
            Self::EndOfEpochWithOtherCommands => "EndOfEpochWithOtherCommands",
            Self::CommandsAfterEndOfEpoch => "CommandsAfterEndOfEpoch",
            Self::EndOfEpochWithTransactionsInLocalPrepared => "EndOfEpochWithTransactionsInLocalPrepared",
            Self::EndOfEpochHashMismatch { .. } => "EndOfEpochHashMismatch",
            Self::EndOfEpochHashNotObserved => "EndOfEpochHashNotObserved",
            Self::EndOfEpochBurnRateMissing => "EndOfEpochBurnRateMissing",
            Self::EndOfEpochBurnRateMismatch { .. } => "EndOfEpochBurnRateMismatch",
            Self::EndOfEpochValidatorSetMissing => "EndOfEpochValidatorSetMissing",
            Self::EndOfEpochValidatorSetNotKnown => "EndOfEpochValidatorSetNotKnown",
            Self::EndOfEpochValidatorSetMismatch { .. } => "EndOfEpochValidatorSetMismatch",
            Self::TotalLeaderFeeDisagreement => "TotalLeaderFeeDisagreement",
            Self::StateMerkleRootMismatch => "StateMerkleRootMismatch",
            Self::NotAllForeignInputPledges => "NotAllForeignInputPledges",
            Self::ProposedBeforeShardGroupsReady { .. } => "ProposedBeforeShardGroupsReady",
            Self::InvalidEvidence { .. } => "InvalidEvidence",
            Self::BlockWeightExceeded { .. } => "BlockWeightExceeded",
            Self::BlockExecutionPointsExceeded { .. } => "BlockExecutionPointsExceeded",
            Self::BlockShardOutputBytesExceeded { .. } => "BlockShardOutputBytesExceeded",
            Self::BlockPledgeBytesExceeded { .. } => "BlockPledgeBytesExceeded",
            Self::BlockPledgesConflictingVersions { .. } => "BlockPledgesConflictingVersions",
            Self::BlockInputLoadBytesExceeded { .. } => "BlockInputLoadBytesExceeded",
            Self::BlockForeignProposalBytesExceeded { .. } => "BlockForeignProposalBytesExceeded",
            Self::ConflictingTransactionProposed { .. } => "ConflictingTransactionProposed",
            Self::LockedEpochDisagreement { .. } => "LockedEpochDisagreement",
            Self::LockedEpochAfterBlock { .. } => "LockedEpochAfterBlock",
            Self::MinEpochAfterBlock { .. } => "MinEpochAfterBlock",
        }
    }
}

fn commit_scope(fee_intent_only: bool) -> &'static str {
    if fee_intent_only {
        "only its fee intent"
    } else {
        "in full"
    }
}
