//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Tests for cross-shard transactions that each hold a lock in one shard group while waiting for one in another.

use std::time::{Duration, Instant};

use tari_common_types::types::PrivateKey;
use tari_consensus_types::Decision;
use tari_engine_types::{commit_result::AbortReason, substate::SubstateId};
use tari_ootle_common_types::{Epoch, InputDeclaration, SubstateLockType};
use tari_ootle_storage::{StateStore, StateStoreReadTransaction, consensus_models::TransactionRecord};
use tari_ootle_transaction::Transaction;

use crate::support::{ExecuteSpec, Test, TestVnDestination, logging::setup_logger};

fn reading_and_writing(seed: u8, reads: &SubstateId, writes: &SubstateId) -> TransactionRecord {
    TransactionRecord::new(
        Transaction::builder_localnet(Epoch(10))
            .add_input(InputDeclaration::read(reads.clone()))
            .add_input(InputDeclaration::write(writes.clone()))
            .build_and_seal(&PrivateKey::from(u64::from(seed))),
    )
}

/// Committee 0 grants `first` its read lock before it sees `second`, and committee 1 the reverse. Each then waits to
/// write what the other reads. The one with the lower id aborts once it has waited for the limit, and the other
/// commits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cycle_of_two_transactions_is_broken_by_aborting_the_lower_id() {
    setup_logger();
    let mut test = Test::builder()
        .modify_consensus_constants(|c| {
            c.pacemaker_block_time = Duration::from_secs(1);
            c.max_cross_shard_lock_wait_blocks = 5;
        })
        .add_committee(0, vec!["1", "2"])
        .add_committee(1, vec!["3", "4"])
        .start()
        .await;

    let in_0 = test
        .create_substates_on_vns(TestVnDestination::Committee(0), 1)
        .remove(0)
        .substate_id()
        .clone();
    let in_1 = test
        .create_substates_on_vns(TestVnDestination::Committee(1), 1)
        .remove(0)
        .substate_id()
        .clone();
    let first = reading_and_writing(1, &in_0, &in_1);
    let second = reading_and_writing(2, &in_1, &in_0);
    for (transaction, reads, writes) in [(&first, &in_0, &in_1), (&second, &in_1, &in_0)] {
        test.add_execution_at_destination(TestVnDestination::All, ExecuteSpec {
            transaction: transaction.transaction().clone(),
            decision: Decision::Commit,
            fee: 1,
            input_locks: vec![
                (reads.clone(), SubstateLockType::Read),
                (writes.clone(), SubstateLockType::Write),
            ],
            new_outputs: vec![],
            validator_fee_withdrawals: vec![],
            calls_template: None,
            fee_intent_fallback: None,
        });
    }

    test.send_transaction_to_destination(TestVnDestination::Committee(0), first.clone())
        .await;
    test.send_transaction_to_destination(TestVnDestination::Committee(1), second.clone())
        .await;
    test.start_epoch(Epoch(1)).await;

    // Each committee holds the lock of the transaction it was sent before it is sent the other
    let holds_locks = |test: &Test, addr: &str, transaction: &TransactionRecord| {
        let vn = test.get_validator(&addr.into());
        let leaf = vn.get_leaf_block();
        !vn.state_store
            .with_read_tx(|tx| tx.substate_locks_get_locked_substates_for_transaction(&leaf, transaction.id()))
            .unwrap()
            .is_empty()
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(holds_locks(&test, "1", &first) && holds_locks(&test, "3", &second)) {
        assert!(Instant::now() < deadline, "the transactions were not locked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    test.send_transaction_to_destination(TestVnDestination::Committee(1), first.clone())
        .await;
    test.send_transaction_to_destination(TestVnDestination::Committee(0), second.clone())
        .await;

    let deadline = Instant::now() + Duration::from_secs(60);
    while ![&first, &second]
        .iter()
        .all(|tx| test.is_transaction_finalized_at_destination(TestVnDestination::All, tx.id()))
    {
        if Instant::now() >= deadline {
            test.dump_pool_info();
            panic!("the transactions still wait on each other");
        }
        let _unused = tokio::time::timeout(Duration::from_millis(100), test.on_block_committed()).await;
    }
    test.stop();

    let (lower, higher) = if first.id() < second.id() {
        (&first, &second)
    } else {
        (&second, &first)
    };
    test.assert_all_validators_have_decision(lower.id(), Decision::Abort(AbortReason::LockInputsFailed))
        .await;
    test.assert_all_validators_have_decision(higher.id(), Decision::Commit)
        .await;
    test.assert_clean_shutdown().await;
}
