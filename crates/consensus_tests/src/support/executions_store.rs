//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

use tari_consensus_types::Decision;
use tari_engine_types::{ValidatorFeeWithdrawal, published_template::PublishedTemplateAddress, substate::SubstateId};
use tari_ootle_common_types::SubstateLockType;
use tari_ootle_transaction::{Transaction, TransactionId};

type TestExecutionOutputMap = HashMap<TransactionId, ExecuteSpec>;

#[derive(Debug, Clone, Default)]
pub struct TestExecutionSpecStore {
    transactions: Arc<RwLock<TestExecutionOutputMap>>,
}

impl TestExecutionSpecStore {
    pub fn new() -> Self {
        Self {
            transactions: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn insert(&self, spec: ExecuteSpec) -> &Self {
        self.transactions
            .write()
            .unwrap()
            .insert(spec.transaction.calculate_id(), spec);
        self
    }

    pub fn get(&self, transaction_id: &TransactionId) -> Option<ExecuteSpec> {
        self.transactions.read().unwrap().get(transaction_id).cloned()
    }
}

#[derive(Debug, Clone)]
pub struct ExecuteSpec {
    pub transaction: Transaction,
    pub decision: Decision,
    pub fee: u64,
    pub input_locks: Vec<(SubstateId, SubstateLockType)>,
    pub new_outputs: Vec<SubstateId>,
    pub validator_fee_withdrawals: Vec<ValidatorFeeWithdrawal>,
    /// A template the main intent calls. Execution commits only the fee intent unless the template resolves, from the
    /// uncommitted ancestors of the block it executes in or from durably committed state.
    pub calls_template: Option<PublishedTemplateAddress>,
    /// When set, a commit also settles this fee-intent fallback.
    pub fee_intent_fallback: Option<FeeIntentFallbackSpec>,
}

/// A fee-intent fallback that writes the transaction's write-locked inputs and its receipt but none of its
/// `new_outputs`.
#[derive(Debug, Clone)]
pub struct FeeIntentFallbackSpec {
    pub fee: u64,
    /// Substates the fee intent creates and the main intent spends, so the full execution creates none of them.
    pub spent_outputs: Vec<SubstateId>,
}
