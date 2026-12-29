//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Tests that every shard group involved in a transaction commits the same execution of it, or none of them commits.

use std::sync::{Arc, OnceLock};

use ootle_byte_type::ToByteType;
use tari_consensus::messages::HotstuffMessage;
use tari_consensus_types::Decision;
use tari_engine_types::{
    commit_result::AbortReason,
    hashing::hash_template_code,
    published_template::PublishedTemplateAddress,
    substate::SubstateId,
};
use tari_ootle_common_types::{Epoch, NodeHeight, SubstateLockType, crypto::create_key_pair};
use tari_ootle_storage::consensus_models::TransactionRecord;
use tari_ootle_transaction::{Transaction, TransactionId};

use crate::support::{
    ExecuteSpec,
    MessageFilter,
    Test,
    TestAddress,
    TestVnDestination,
    load_binary_fixture,
    logging::setup_logger,
};

/// The number of blocks validators may commit while a wait for finalization is in progress.
const MAX_BLOCKS_TO_FINALIZE: u64 = 40;

async fn wait_for_finalized_at(test: &mut Test, destination: TestVnDestination, transaction_id: &TransactionId) {
    let (_, _, _, start_height) = test.on_block_committed().await;
    while !test.is_transaction_finalized_at_destination(destination.clone(), transaction_id) {
        let (address, _, _, height) = test.on_block_committed().await;
        if height > start_height + NodeHeight(MAX_BLOCKS_TO_FINALIZE) {
            test.dump_pool_info();
            panic!("{transaction_id} was not finalized by {height} on {address}");
        }
    }
}

/// Withholds from `recipients` every foreign proposal in which another shard group accepts the given transaction.
fn withhold_foreign_accept(
    transaction_id: Arc<OnceLock<TransactionId>>,
    recipients: [&'static str; 2],
) -> MessageFilter {
    let recipients = recipients.map(TestAddress::new);
    Box::new(move |_from, to, msg| {
        let HotstuffMessage::ForeignProposal(msg) = msg else {
            return true;
        };
        let accepts_transaction = msg
            .proposal
            .full_commands_iter()
            .filter_map(|command| command.local_accept())
            .any(|atom| transaction_id.get() == Some(atom.id()));
        !(accepts_transaction && recipients.contains(to))
    })
}

/// Shard group 0 has committed the publish of a template and shard group 1 has not when they execute a call to it.
/// Group 0 executes the call in full and group 1 only its fee intent, so both abort and neither writes anything.
async fn assert_a_call_only_one_shard_group_resolves_aborts_everywhere(foreign_input_lock: SubstateLockType) {
    setup_logger();
    let publish_id = Arc::new(OnceLock::new());
    let mut test = Test::builder()
        .add_committee(0, vec!["1", "2"])
        .add_committee(1, vec!["3", "4"])
        .with_message_filter(withhold_foreign_accept(publish_id.clone(), ["3", "4"]))
        .start()
        .await;

    let (secret, public) = create_key_pair();
    let wasm = load_binary_fixture("state.wasm");
    let template =
        PublishedTemplateAddress::from_author_and_binary_hash(&public.to_byte_type(), &hash_template_code(&wasm));
    let publish_inputs = test.create_substates_on_vns(TestVnDestination::All, 1);
    let publish = Transaction::builder_localnet(Epoch(1))
        .publish_template(wasm)
        .with_inputs(publish_inputs.iter().cloned().map(Into::into))
        .build_and_seal(&secret);
    publish_id.set(publish.calculate_id()).unwrap();

    let input = test
        .create_substates_on_vns(TestVnDestination::Committee(0), 1)
        .remove(0);
    let foreign_input = test
        .create_substates_on_vns(TestVnDestination::Committee(1), 1)
        .remove(0);
    let call = Transaction::builder_localnet(Epoch(1))
        .with_inputs([input.clone().into(), foreign_input.clone().into()])
        .build_and_seal(&create_key_pair().0);

    test.add_execution_at_destination(TestVnDestination::All, ExecuteSpec {
        transaction: publish.clone(),
        decision: Decision::Commit,
        fee: 1,
        input_locks: publish_inputs
            .into_iter()
            .map(|input| (input.into_substate_id(), SubstateLockType::Write))
            .collect(),
        new_outputs: vec![SubstateId::Template(template)],
        validator_fee_withdrawals: vec![],
        calls_template: None,
        fee_intent_fallback_fee: None,
    })
    .add_execution_at_destination(TestVnDestination::All, ExecuteSpec {
        transaction: call.clone(),
        decision: Decision::Commit,
        fee: 1,
        input_locks: vec![
            (input.into_substate_id(), SubstateLockType::Write),
            (foreign_input.into_substate_id(), foreign_input_lock),
        ],
        new_outputs: vec![],
        validator_fee_withdrawals: vec![],
        calls_template: Some(template),
        fee_intent_fallback_fee: None,
    });
    let publish = TransactionRecord::new(publish);
    let call = TransactionRecord::new(call);

    test.send_transaction_to_destination(TestVnDestination::All, publish.clone())
        .await;
    test.start_epoch(Epoch(1)).await;
    wait_for_finalized_at(&mut test, TestVnDestination::Committee(0), publish.id()).await;
    test.send_transaction_to_destination(TestVnDestination::All, call.clone())
        .await;
    wait_for_finalized_at(&mut test, TestVnDestination::All, call.id()).await;
    test.stop();

    for (address, resolves) in [("1", true), ("2", true), ("3", false), ("4", false)] {
        let validator = test.get_validator(&TestAddress::new(address));
        let misses = validator.transaction_executor.get_template_miss_count(call.id());
        assert_eq!(misses == 0, resolves, "{address} missed the template {misses} time(s)");
        assert!(
            validator.transaction_executor.get_execute_count(call.id()) > 0,
            "{address} never executed the call"
        );
    }
    test.assert_all_validators_have_decision(call.id(), Decision::Abort(AbortReason::ExecutionOutcomeMismatch))
        .await;
    test.assert_all_validators_did_not_commit(call.id());

    test.assert_clean_shutdown().await;
}

/// The full execution writes nothing in the shard group that executes only the fee intent, so neither group is left
/// waiting for the other's outputs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shard_groups_that_execute_a_transaction_to_different_outcomes_abort_it() {
    assert_a_call_only_one_shard_group_resolves_aborts_everywhere(SubstateLockType::Read).await;
}

/// The full execution writes a substate of the shard group that executes only the fee intent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shard_group_does_not_wait_for_an_output_the_other_outcome_lacks() {
    assert_a_call_only_one_shard_group_resolves_aborts_everywhere(SubstateLockType::Write).await;
}

/// An input shard group and an output-only shard group that execute a transaction to the same outcome commit it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shard_groups_that_execute_a_transaction_to_one_outcome_commit_it() {
    setup_logger();
    let mut test = Test::builder()
        .add_committee(0, vec!["1", "2"])
        .add_committee(1, vec!["3", "4"])
        .add_committee(2, vec!["5", "6"])
        .start()
        .await;
    let inputs = [0, 1].map(|committee| {
        test.create_substates_on_vns(TestVnDestination::Committee(committee), 1)
            .remove(0)
    });
    let output = test.build_outputs_for_committee(2, 1).remove(0);
    let transaction = Transaction::builder_localnet(Epoch(1))
        .with_inputs(inputs.iter().cloned().map(Into::into))
        .build_and_seal(&create_key_pair().0);
    test.add_execution_at_destination(TestVnDestination::All, ExecuteSpec {
        transaction: transaction.clone(),
        decision: Decision::Commit,
        fee: 1,
        input_locks: inputs
            .into_iter()
            .map(|input| (input.into_substate_id(), SubstateLockType::Write))
            .collect(),
        new_outputs: vec![output],
        validator_fee_withdrawals: vec![],
        calls_template: None,
        fee_intent_fallback_fee: None,
    });
    let transaction = TransactionRecord::new(transaction);

    test.send_transaction_to_destination(TestVnDestination::All, transaction.clone())
        .await;
    test.start_epoch(Epoch(1)).await;
    wait_for_finalized_at(&mut test, TestVnDestination::All, transaction.id()).await;
    test.stop();

    test.assert_all_validators_have_decision(transaction.id(), Decision::Commit)
        .await;
    test.assert_all_validators_committed(transaction.id());

    test.assert_clean_shutdown().await;
}
