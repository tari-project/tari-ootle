//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{collections::HashSet, fmt::Display, time::Duration};

use minicbor::{CborLen, Decode, Encode};
use serde::{Deserialize, Serialize};
use tari_consensus_types::{BlockId, Decision, LeafBlock};
use tari_engine_types::{
    commit_result::{ExecuteResult, FeeIntentFallback, RejectReason},
    substate::SubstateDiff,
};
use tari_ootle_common_types::{
    Epoch,
    LockIntent,
    NodeHeight,
    NumPreshards,
    VersionedSubstateId,
    hashing::hash_execution_outcome,
};
use tari_ootle_transaction::{Network, TransactionId};
use tari_template_lib_types::Hash32;
use time::PrimitiveDateTime;

use crate::{
    StateStoreReadTransaction,
    StateStoreWriteTransaction,
    StorageError,
    consensus_models::{Evidence, VersionedSubstateIdLockIntent},
};

#[derive(Debug, Clone, Serialize, Deserialize, Encode, Decode, CborLen)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TransactionExecution {
    #[n(0)]
    pub result: ExecuteResult,
    #[n(1)]
    pub resolved_inputs: Vec<VersionedSubstateIdLockIntent>,
    #[n(2)]
    pub resulting_outputs: Vec<VersionedSubstateIdLockIntent>,
    /// What the transaction commits instead if its outputs cannot be created. Settled by the executing node and
    /// never sent to clients.
    #[n(3)]
    #[serde(skip)]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub fee_intent_fallback: Option<Box<FeeIntentFallback>>,
    /// This execution commits only the fee intent of a transaction that cannot create one of its outputs. Set by
    /// [`Self::take_fee_intent_commit`] and node-internal.
    #[n(4)]
    #[serde(skip)]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub is_fee_intent_commit: bool,
    /// The outputs of the full execution that a fee-intent commit does not create. The transaction still involves
    /// their shard groups, which every shard group must count alike, so they are part of a multishard transaction's
    /// evidence but are never locked or written. Set by [`Self::take_fee_intent_commit`] and node-internal.
    #[n(5)]
    #[cbor(default)]
    #[serde(skip)]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub rejected_outputs: Vec<VersionedSubstateIdLockIntent>,
    /// Commits to the outcome of the full execution and of its fee-intent fallback (see
    /// [`MultiShardAtom::outcome_hash`](super::MultiShardAtom::outcome_hash)). A fee-intent commit keeps the hash of
    /// the execution it was taken from. `None` for an abort, which commits nothing. Set by
    /// [`Self::settle_outcome_hash`] and node-internal.
    #[n(6)]
    #[serde(skip)]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub outcome_hash: Option<Hash32>,
}

impl TransactionExecution {
    pub fn new(
        result: ExecuteResult,
        resolved_inputs: Vec<VersionedSubstateIdLockIntent>,
        resulting_outputs: Vec<VersionedSubstateIdLockIntent>,
    ) -> Self {
        Self {
            result,
            resolved_inputs,
            resulting_outputs,
            fee_intent_fallback: None,
            is_fee_intent_commit: false,
            rejected_outputs: Vec::new(),
            outcome_hash: None,
        }
    }

    pub fn with_fee_intent_fallback(mut self, fallback: Option<FeeIntentFallback>) -> Self {
        self.fee_intent_fallback = fallback.map(Box::new);
        self
    }

    /// Records the hash of what this execution, made under `epoch`, may commit. A receipt covers the whole diff it is
    /// part of, along with the events and the fees, so the hashes of the receipts are all it needs to cover.
    pub fn settle_outcome_hash(&mut self, network: Network, epoch: Epoch) -> Result<(), MissingReceiptError> {
        let hash_receipt = |diff: &SubstateDiff| {
            diff.up_iter()
                .find(|(id, _)| id.is_transaction_receipt())
                .map(|(_, receipt)| receipt.to_value_hash(network, epoch))
                .ok_or(MissingReceiptError {
                    transaction_hash: self.result.finalize.transaction_hash,
                })
        };
        let outcome_hash = match self.result.finalize.any_accept() {
            Some(diff) => {
                let receipt_hash = hash_receipt(diff)?;
                let fee_intent_receipt_hash = self
                    .fee_intent_fallback
                    .as_ref()
                    .map(|fallback| hash_receipt(&fallback.diff))
                    .transpose()?;
                Some(hash_execution_outcome(&receipt_hash, fee_intent_receipt_hash.as_ref()))
            },
            None => None,
        };
        self.outcome_hash = outcome_hash;
        Ok(())
    }

    /// The execution committing only this execution's fee intent, rejecting the rest for `reason`, or `None` if
    /// there is no fee intent to commit. Inputs keep the locks this execution resolved, which cover every input the
    /// fee intent touches. The outputs only this execution creates become the commit's rejected outputs.
    pub fn take_fee_intent_commit(&mut self, reason: RejectReason) -> Option<Self> {
        let fallback = self.fee_intent_fallback.take()?;
        let resulting_outputs = output_locks(&fallback.diff);
        let rejected_outputs = outputs_not_in(&self.resulting_outputs, &resulting_outputs);
        Some(Self {
            result: ExecuteResult {
                finalize: fallback.into_finalize_result(&self.result.finalize, reason),
                execution_time: self.result.execution_time,
                execute_epoch: self.result.execute_epoch,
                wasm_execution_points: self.result.wasm_execution_points,
                native_execution_points: self.result.native_execution_points,
            },
            resolved_inputs: self.resolved_inputs.clone(),
            resulting_outputs,
            fee_intent_fallback: None,
            is_fee_intent_commit: true,
            rejected_outputs,
            outcome_hash: self.outcome_hash,
        })
    }

    pub fn abort(transaction_id: &TransactionId, reject_reason: RejectReason) -> Self {
        Self {
            result: ExecuteResult::new_rejected(transaction_id.as_hash(), reject_reason, None),
            resolved_inputs: Vec::new(),
            resulting_outputs: Vec::new(),
            fee_intent_fallback: None,
            is_fee_intent_commit: false,
            rejected_outputs: Vec::new(),
            outcome_hash: None,
        }
    }

    pub fn result(&self) -> &ExecuteResult {
        &self.result
    }

    pub fn into_result(self) -> ExecuteResult {
        self.result
    }

    pub fn decision(&self) -> Decision {
        Decision::from(&self.result.finalize.result)
    }

    pub fn outcome_hash(&self) -> Option<&Hash32> {
        self.outcome_hash.as_ref()
    }

    pub fn transaction_fee(&self) -> u64 {
        if self.decision().is_abort() {
            return 0;
        }

        // The atom's transaction fee is the leader's share of what was paid; the burn share is carried
        // separately (see [Self::exhaust_burn]).
        self.result.finalize.fee_receipt.pre_burn_fees_paid()
    }

    /// The exhaust burn collected by the executor for this transaction. Deterministic execution output,
    /// carried into `LeaderFee::exhaust_burn` and validated by recompute-and-compare like the transaction fee.
    pub fn exhaust_burn(&self) -> u64 {
        if self.decision().is_abort() {
            return 0;
        }

        self.result.finalize.fee_receipt.exhaust_burn()
    }

    pub fn resolved_inputs(&self) -> &[VersionedSubstateIdLockIntent] {
        &self.resolved_inputs
    }

    pub fn resulting_outputs(&self) -> &[VersionedSubstateIdLockIntent] {
        &self.resulting_outputs
    }

    pub fn rejected_outputs(&self) -> &[VersionedSubstateIdLockIntent] {
        &self.rejected_outputs
    }

    /// The outputs that this execution does not create but its fee-intent commit would: the substates that the fee
    /// intent creates or writes and the main intent then spends. Empty if there is no fee intent to fall back to.
    pub fn fee_intent_only_outputs(&self) -> Vec<VersionedSubstateIdLockIntent> {
        self.fee_intent_fallback
            .as_ref()
            .map(|fallback| outputs_not_in(&output_locks(&fallback.diff), &self.resulting_outputs))
            .unwrap_or_default()
    }

    /// The outputs whose shard groups the transaction involves: those of the full execution and those of its
    /// fee-intent commit. Any involved shard group may find that only the fee intent can commit, so both outcomes
    /// involve the same shard groups, and an execution and the fee-intent commit taken from it return the same outputs.
    pub fn involved_outputs(&self) -> impl Iterator<Item = VersionedSubstateIdLockIntent> {
        self.resulting_outputs
            .iter()
            .chain(&self.rejected_outputs)
            .cloned()
            .chain(self.fee_intent_only_outputs())
    }

    /// The inputs and outputs whose shard groups the transaction involves.
    pub fn involved_locks(&self) -> impl Iterator<Item = VersionedSubstateIdLockIntent> {
        self.resolved_inputs.iter().cloned().chain(self.involved_outputs())
    }

    pub fn abort_reason(&self) -> Option<&RejectReason> {
        self.result().finalize.result.any_reject()
    }

    pub fn execution_time(&self) -> Duration {
        self.result.execution_time
    }

    /// The evidence of a local-only execution, listing the outputs it creates. Every output a local-only execution
    /// involves is local, so those it does not create involve no shard group beyond those listed.
    pub fn to_evidence(&self, num_preshards: NumPreshards, num_committees: u32) -> Evidence {
        let mut evidence = Evidence::from_lock_intents(
            num_preshards,
            num_committees,
            self.resolved_inputs().iter().chain(self.resulting_outputs()),
        );
        if self.decision().is_abort() {
            evidence.abort();
        }
        evidence
    }

    pub fn for_block(self, block: LeafBlock, transaction_id: TransactionId) -> BlockTransactionExecution {
        BlockTransactionExecution {
            block,
            transaction_id,
            execution: self,
        }
    }
}

/// The OUTPUT locks on every substate `diff` puts up.
fn output_locks(diff: &SubstateDiff) -> Vec<VersionedSubstateIdLockIntent> {
    diff.up_iter()
        .map(|(id, substate)| {
            VersionedSubstateIdLockIntent::output(VersionedSubstateId::new(id.clone(), substate.version()))
        })
        .collect()
}

/// The locks in `outputs` on substate versions that no lock in `excluded` names.
fn outputs_not_in(
    outputs: &[VersionedSubstateIdLockIntent],
    excluded: &[VersionedSubstateIdLockIntent],
) -> Vec<VersionedSubstateIdLockIntent> {
    let excluded = excluded
        .iter()
        .map(|output| output.to_versioned_substate_id_ref())
        .collect::<HashSet<_>>();
    outputs
        .iter()
        .filter(|output| !excluded.contains(&output.to_versioned_substate_id_ref()))
        .cloned()
        .collect()
}

impl TransactionExecution {
    pub fn get_finalized<TTx: StateStoreReadTransaction>(
        tx: &TTx,
        transaction_id: &TransactionId,
    ) -> Result<Self, StorageError> {
        tx.finalized_transaction_execution_get(transaction_id)
    }

    pub fn get_finalized_time<TTx: StateStoreReadTransaction>(
        tx: &TTx,
        transaction_id: &TransactionId,
    ) -> Result<PrimitiveDateTime, StorageError> {
        tx.finalized_transaction_execution_get_finalized_time(transaction_id)
    }
}

impl Display for TransactionExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "TransactionExecution({}, decision: {}, execution_time: {:.2?})",
            self.result.finalize.result,
            self.decision(),
            self.execution_time()
        )
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Transaction {transaction_hash} commits without a transaction receipt")]
pub struct MissingReceiptError {
    pub transaction_hash: Hash32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Encode, Decode, CborLen)]
pub struct BlockTransactionExecution {
    #[n(0)]
    block: LeafBlock,
    #[n(1)]
    transaction_id: TransactionId,
    #[n(2)]
    execution: TransactionExecution,
}

impl BlockTransactionExecution {
    pub fn new(
        block: LeafBlock,
        transaction_id: TransactionId,
        result: ExecuteResult,
        resolved_inputs: Vec<VersionedSubstateIdLockIntent>,
        resulting_outputs: Vec<VersionedSubstateIdLockIntent>,
    ) -> Self {
        Self {
            block,
            transaction_id,
            execution: TransactionExecution::new(result, resolved_inputs, resulting_outputs),
        }
    }

    pub fn transaction_execution(&self) -> &TransactionExecution {
        &self.execution
    }

    pub fn into_transaction_execution(self) -> TransactionExecution {
        self.execution
    }

    pub fn block_id(&self) -> &BlockId {
        self.block.block_id()
    }

    pub fn block_epoch(&self) -> Epoch {
        self.block.epoch()
    }

    pub fn block_height(&self) -> NodeHeight {
        self.block.height()
    }

    pub fn decision(&self) -> Decision {
        self.execution.decision()
    }

    pub fn transaction_id(&self) -> &TransactionId {
        &self.transaction_id
    }

    pub fn result(&self) -> &ExecuteResult {
        self.execution.result()
    }

    pub fn resolved_inputs(&self) -> &[VersionedSubstateIdLockIntent] {
        &self.execution.resolved_inputs
    }

    pub fn resulting_outputs(&self) -> &[VersionedSubstateIdLockIntent] {
        &self.execution.resulting_outputs
    }

    pub fn execution_time(&self) -> Duration {
        self.execution.result.execution_time
    }

    pub fn transaction_fee(&self) -> u64 {
        self.execution.transaction_fee()
    }

    pub fn exhaust_burn(&self) -> u64 {
        self.execution.exhaust_burn()
    }
}

impl BlockTransactionExecution {
    pub fn insert_if_required<TTx: StateStoreWriteTransaction>(&self, tx: &mut TTx) -> Result<bool, StorageError> {
        tx.block_transaction_executions_insert_or_ignore(self)
    }

    /// Fetches any pending execution that happened before the given block until the commit block (parent of locked
    /// block)
    pub fn get_pending_for_block<TTx: StateStoreReadTransaction>(
        tx: &TTx,
        transaction_id: &TransactionId,
        from_block: &LeafBlock,
    ) -> Result<Self, StorageError> {
        tx.block_transaction_executions_get_pending_for_block(transaction_id, from_block)
    }
}

impl Display for BlockTransactionExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "BlockTransactionExecution({}, transaction_id: {}, decision: {}, execution_time: {:.2?})",
            self.block,
            self.transaction_id,
            self.decision(),
            self.execution_time()
        )
    }
}

#[cfg(test)]
mod tests {
    use tari_engine_types::{
        commit_result::{FinalizeResult, TransactionResult},
        fees::FeeReceipt,
        substate::{Substate, SubstateId},
        transaction_receipt::{FinalizeOutcome, TransactionReceipt},
    };
    use tari_ootle_common_types::SubstateVersion;
    use tari_template_lib_types::TransactionReceiptAddress;

    use super::*;

    const EPOCH: Epoch = Epoch(3);

    fn receipt_diff(outcome: FinalizeOutcome) -> SubstateDiff {
        let mut diff = SubstateDiff::new();
        diff.up(
            SubstateId::TransactionReceipt(TransactionReceiptAddress::from(Hash32::from_array([1; 32]))),
            Substate::new(SubstateVersion::ZERO, TransactionReceipt {
                outcome,
                diff_summary: Default::default(),
                fee_withdrawals: Default::default(),
                events: Default::default(),
                fee_receipt: FeeReceipt::default(),
                epoch: EPOCH,
                intent_commitment: Default::default(),
            }),
        );
        diff
    }

    fn execution(result: TransactionResult, fallback_diff: Option<SubstateDiff>) -> TransactionExecution {
        let result = ExecuteResult {
            finalize: FinalizeResult::new(
                Hash32::from_array([1; 32]),
                vec![],
                vec![],
                result,
                FeeReceipt::default(),
            ),
            execution_time: Duration::ZERO,
            execute_epoch: Some(EPOCH),
            wasm_execution_points: 0,
            native_execution_points: 0,
        };
        let fallback = fallback_diff.map(|diff| FeeIntentFallback {
            diff,
            events: vec![],
            logs: vec![],
            fee_receipt: FeeReceipt::default(),
        });
        TransactionExecution::new(result, vec![], vec![]).with_fee_intent_fallback(fallback)
    }

    fn settled(mut execution: TransactionExecution) -> TransactionExecution {
        execution.settle_outcome_hash(Network::LocalNet, EPOCH).unwrap();
        execution
    }

    fn reason() -> RejectReason {
        RejectReason::execution_failure_unclassified("rejected")
    }

    #[test]
    fn a_full_commit_and_a_fee_only_commit_have_different_outcomes() {
        let full = settled(execution(
            TransactionResult::Accept(receipt_diff(FinalizeOutcome::Commit)),
            None,
        ));
        let fee_only = settled(execution(
            TransactionResult::AcceptFeeRejectRest(receipt_diff(FinalizeOutcome::FeeIntentCommit), reason()),
            None,
        ));

        assert_eq!(full.decision(), fee_only.decision());
        assert!(full.outcome_hash().is_some());
        assert!(fee_only.outcome_hash().is_some());
        assert_ne!(full.outcome_hash(), fee_only.outcome_hash());
    }

    /// The shard group that cannot create an output commits the fallback before the others know of it, so the outcome
    /// must be the same before and after the fallback is taken.
    #[test]
    fn a_fee_intent_commit_keeps_the_outcome_of_its_execution() {
        let mut full = settled(execution(
            TransactionResult::Accept(receipt_diff(FinalizeOutcome::Commit)),
            Some(receipt_diff(FinalizeOutcome::FeeIntentCommit)),
        ));
        let outcome = full.outcome_hash().copied();
        assert!(outcome.is_some());

        let commit = full.take_fee_intent_commit(reason()).unwrap();
        assert!(commit.is_fee_intent_commit);
        assert_eq!(commit.outcome_hash().copied(), outcome);
    }

    #[test]
    fn an_outcome_covers_the_fee_intent_fallback() {
        let accept = || TransactionResult::Accept(receipt_diff(FinalizeOutcome::Commit));
        let with_fallback = settled(execution(
            accept(),
            Some(receipt_diff(FinalizeOutcome::FeeIntentCommit)),
        ));
        let without = settled(execution(accept(), None));
        assert_ne!(with_fallback.outcome_hash(), without.outcome_hash());
    }

    #[test]
    fn an_abort_has_no_outcome() {
        let aborted = settled(execution(TransactionResult::Reject(reason()), None));
        assert_eq!(aborted.outcome_hash(), None);
    }

    #[test]
    fn the_outcome_of_a_commit_without_a_receipt_cannot_be_settled() {
        let mut commit = execution(TransactionResult::Accept(SubstateDiff::new()), None);
        commit.settle_outcome_hash(Network::LocalNet, EPOCH).unwrap_err();
        assert_eq!(commit.outcome_hash(), None);
    }
}
