//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use serde::{Deserialize, Serialize};
use tari_consensus_types::{Decision, LeafBlock};
use tari_ootle_transaction::TransactionId;
use tari_template_lib_types::Hash32;

use crate::{
    StateStoreWriteTransaction,
    consensus_models::{Evidence, LeaderFee, LockedEpoch, TransactionPoolRecord, TransactionPoolStage},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransactionPoolStatusUpdate {
    transaction: TransactionPoolRecord,
    ready_now: bool,
}

impl TransactionPoolStatusUpdate {
    pub fn new(transaction: TransactionPoolRecord, ready_now: bool) -> Self {
        Self { transaction, ready_now }
    }

    pub fn transaction(&self) -> &TransactionPoolRecord {
        &self.transaction
    }

    pub fn transaction_id(&self) -> &TransactionId {
        self.transaction.id()
    }

    pub fn stage(&self) -> TransactionPoolStage {
        self.transaction.current_stage()
    }

    pub fn evidence(&self) -> &Evidence {
        self.transaction.evidence()
    }

    pub fn is_ready(&self) -> bool {
        self.transaction.is_ready()
    }

    pub fn is_ready_now(&self) -> bool {
        self.ready_now
    }

    pub fn decision(&self) -> Decision {
        self.transaction.current_decision()
    }

    pub fn remote_decision(&self) -> Option<Decision> {
        self.transaction.remote_decision()
    }

    pub fn local_decision(&self) -> Option<Decision> {
        self.transaction.local_decision()
    }

    pub fn transaction_fee(&self) -> u64 {
        self.transaction.transaction_fee()
    }

    pub fn exhaust_burn(&self) -> u64 {
        self.transaction.exhaust_burn()
    }

    pub fn is_fee_intent_only(&self) -> bool {
        self.transaction.is_fee_intent_only()
    }

    pub fn outcome_hash(&self) -> Option<&Hash32> {
        self.transaction.outcome_hash()
    }

    pub fn leader_fee(&self) -> Option<&LeaderFee> {
        self.transaction.leader_fee()
    }

    pub fn locked_epoch(&self) -> Option<&LockedEpoch> {
        self.transaction.locked_epoch()
    }

    pub fn apply(&self, tx_rec_mut: &mut TransactionPoolRecord) {
        tx_rec_mut.set_evidence(self.evidence().clone());
        tx_rec_mut.set_ready(self.is_ready_now());
        tx_rec_mut.set_local_decision(self.transaction().current_decision());
        tx_rec_mut.set_transaction_fee(self.transaction_fee());
        tx_rec_mut.set_exhaust_burn(self.exhaust_burn());
        tx_rec_mut.set_fee_intent_only(self.is_fee_intent_only());
        tx_rec_mut.set_outcome_hash(self.outcome_hash().copied());
        match self.leader_fee() {
            Some(leader_fee) => {
                tx_rec_mut.set_leader_fee(leader_fee.clone());
            },
            None => {
                tx_rec_mut.no_leader_fee();
            },
        }
        tx_rec_mut.set_locked_epoch(self.locked_epoch().cloned());
        if let Some(decision) = self.transaction().remote_decision() {
            tx_rec_mut.set_remote_decision(decision);
        }
    }
}

impl TransactionPoolStatusUpdate {
    pub fn insert_for_block<TTx: StateStoreWriteTransaction>(
        &self,
        tx: &mut TTx,
        block: &LeafBlock,
    ) -> Result<(), crate::StorageError> {
        tx.transaction_pool_add_pending_update(block, self)
    }
}
