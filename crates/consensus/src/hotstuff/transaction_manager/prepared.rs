//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use tari_engine_types::substate::SubstateId;
use tari_ootle_common_types::SubstateVersion;
use tari_ootle_storage::consensus_models::{Evidence, TransactionExecution};

use crate::hotstuff::{substate_store::LockStatus, transaction_manager::LockedMultishardExecution};

#[derive(Debug)]
pub enum PreparedTransaction {
    LocalOnly(Box<LocalPreparedTransaction>),
    MultiShard(MultiShardPreparedTransaction),
    /// The transaction's local inputs do not fit in what the block being proposed can still pledge to foreign
    /// shard groups. Nothing was locked for it.
    PledgeBudgetReached {
        total_bytes: usize,
        max_bytes: usize,
    },
    /// The block already pledges one of the transaction's local inputs to foreign shard groups at another version.
    /// Nothing was locked for it. A proposer defers the transaction; a validator withholds its vote from the block.
    PledgeVersionConflict {
        substate_id: SubstateId,
        pledged: SubstateVersion,
        requested: SubstateVersion,
    },
    /// Loading the transaction's local inputs would take the block past the input bytes it may load. Nothing was
    /// locked for it. A proposer defers the transaction; a validator withholds its vote from the block.
    InputLoadBudgetReached {
        total_bytes: usize,
        max_bytes: usize,
    },
    /// One or more of the transaction's declared local inputs are locked by another transaction in a way that no
    /// execution of it could lock alongside, and none of those inputs names a version. The lock status is always a
    /// deferrable conflict. The transaction was not executed and nothing was locked for it.
    InputsLocked {
        lock_status: LockStatus,
    },
}

impl PreparedTransaction {
    pub fn new_local_accept(executed: TransactionExecution, lock_status: LockStatus) -> Self {
        Self::LocalOnly(Box::new(LocalPreparedTransaction::Accept {
            execution: executed,
            lock_status,
        }))
    }

    pub fn new_local_early_abort(execution: TransactionExecution) -> Self {
        Self::LocalOnly(Box::new(LocalPreparedTransaction::EarlyAbort { execution }))
    }

    pub fn lock_status(&self) -> &LockStatus {
        static DEFAULT_LOCK_STATUS: LockStatus = LockStatus::new();
        match self {
            Self::LocalOnly(local) => match &**local {
                LocalPreparedTransaction::Accept { lock_status, .. } => lock_status,
                LocalPreparedTransaction::EarlyAbort { .. } => &DEFAULT_LOCK_STATUS,
            },
            Self::MultiShard(multishard) => &multishard.lock_status,
            Self::PledgeBudgetReached { .. } |
            Self::PledgeVersionConflict { .. } |
            Self::InputLoadBudgetReached { .. } => &DEFAULT_LOCK_STATUS,
            Self::InputsLocked { lock_status } => lock_status,
        }
    }

    pub fn into_lock_status(self) -> LockStatus {
        match self {
            Self::LocalOnly(local) => match *local {
                LocalPreparedTransaction::Accept { lock_status, .. } => lock_status,
                LocalPreparedTransaction::EarlyAbort { .. } => LockStatus::new(),
            },
            Self::MultiShard(multishard) => multishard.lock_status,
            Self::PledgeBudgetReached { .. } |
            Self::PledgeVersionConflict { .. } |
            Self::InputLoadBudgetReached { .. } => LockStatus::new(),
            Self::InputsLocked { lock_status } => lock_status,
        }
    }

    pub fn new_multishard_executed(execution: TransactionExecution, lock_status: LockStatus) -> Self {
        Self::new_multishard_locked(LockedMultishardExecution {
            execution,
            lock_status,
            fee_intent_only: false,
        })
    }

    pub fn new_multishard_locked(locked: LockedMultishardExecution) -> Self {
        Self::MultiShard(MultiShardPreparedTransaction {
            execution_or_evidence: EvidenceOrExecution::Execution {
                execution: Box::new(locked.execution),
                fee_intent_only: locked.fee_intent_only,
            },
            lock_status: locked.lock_status,
        })
    }

    pub fn new_multishard_evidence(initial_evidence: Evidence, lock_status: LockStatus) -> Self {
        Self::MultiShard(MultiShardPreparedTransaction {
            execution_or_evidence: EvidenceOrExecution::Evidence {
                evidence: initial_evidence,
            },
            lock_status,
        })
    }
}

#[derive(Debug)]
pub enum LocalPreparedTransaction {
    Accept {
        execution: TransactionExecution,
        lock_status: LockStatus,
    },
    EarlyAbort {
        execution: TransactionExecution,
    },
}

#[derive(Debug)]
pub enum EvidenceOrExecution {
    Evidence {
        evidence: Evidence,
    },
    Execution {
        execution: Box<TransactionExecution>,
        /// The execution commits only the transaction's fee intent. See
        /// [`MultiShardAtom::fee_intent_only`](tari_ootle_storage::consensus_models::MultiShardAtom::fee_intent_only).
        fee_intent_only: bool,
    },
}

#[derive(Debug)]
pub struct MultiShardPreparedTransaction {
    execution_or_evidence: EvidenceOrExecution,
    lock_status: LockStatus,
}

impl MultiShardPreparedTransaction {
    pub fn into_evidence_or_execution(self) -> EvidenceOrExecution {
        self.execution_or_evidence
    }
}
