//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use tari_engine::runtime::{RuntimeError, TransactionCommitError};
use tari_engine_types::{
    commit_result::ExecutionFailureCode,
    component::derive_component_address_from_public_key,
    indexed_value::IndexedValue,
};
use tari_ootle_transaction::{Epoch, Transaction, args};
use tari_template_builtin::ACCOUNT_TEMPLATE_ADDRESS;
use tari_template_lib::types::{ComponentAddress, ResourceAddress};
use tari_template_test_tooling::{TemplateTest, support::assert_error::assert_reject_reason, xtr_faucet_component};

const CRATE_PATH: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn it_allocates_addresses_in_template_code() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);

    let result = test.execute_expect_success(
        Transaction::builder_localnet(Epoch(1))
            .call_function(test.get_template_address("AddressAllocationTest"), "create", args![])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    let component_addr = result
        .finalize
        .result
        .any_accept()
        .unwrap()
        .up_iter()
        .find_map(|(k, _)| k.as_component_address())
        .unwrap();

    let allocated = test.return_values()[0].decoded::<ComponentAddress>().unwrap();
    assert_eq!(component_addr, allocated);

    let actual = result
        .finalize
        .result
        .any_accept()
        .unwrap()
        .up_iter()
        .find_map(|(k, _)| k.as_resource_address())
        .unwrap();

    let component_state = result
        .finalize
        .result
        .any_accept()
        .unwrap()
        .up_iter()
        .find_map(|(_, substate)| substate.substate_value().component())
        .unwrap();

    let component_state = IndexedValue::from_value(component_state.state().clone()).unwrap();

    // AddressAllocationTest: 0=resource, 1=vault.
    let allocated = component_state.get_value::<ResourceAddress>("$.0").unwrap().unwrap();
    assert_eq!(actual, allocated);
}

#[test]
fn it_fails_if_address_allocation_is_not_used() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);
    let template_addr = test.get_template_address("AddressAllocationTest");

    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .call_function(template_addr, "drop_component_allocation", args![])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    assert_reject_reason(reason, RuntimeError::UnreturnedAddressAllocations {
        allocation_ids: vec![0],
    });
    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .call_function(template_addr, "drop_resource_allocation", args![])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    assert_reject_reason(reason, RuntimeError::UnreturnedAddressAllocations {
        allocation_ids: vec![0],
    });
}

#[test]
fn it_fails_if_instruction_allocated_addresses_are_not_used() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);

    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .allocate_component_address("my_addr")
            .allocate_resource_address("my_res")
            .build_and_seal(test.secret_key()),
        vec![],
    );

    assert_reject_reason(reason, TransactionCommitError::DanglingAddressAllocations { count: 2 });
}

#[test]
fn it_allocates_an_address_using_instructions() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);

    let template_addr = test.get_template_address("AddressAllocationTest");

    let result = test.execute_expect_success(
        Transaction::builder_localnet(Epoch(1))
            .allocate_component_address("my_addr")
            .allocate_resource_address("my_res")
            .call_function(template_addr, "get_component_allocation_address", args![Workspace(
                "my_addr"
            )])
            .call_function(template_addr, "get_resource_allocation_address", args![Workspace(
                "my_res"
            )])
            .call_function(template_addr, "create_from_allocations", args![
                Workspace("my_addr"),
                Workspace("my_res")
            ])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    let actual_comp = result
        .finalize
        .result
        .any_accept()
        .unwrap()
        .up_iter()
        .find_map(|(k, _)| k.as_component_address())
        .unwrap();

    let addr = test.expect_return::<String>(2);
    assert_eq!(addr, actual_comp.to_string());

    let actual_resx = result
        .finalize
        .result
        .any_accept()
        .unwrap()
        .up_iter()
        .find_map(|(k, _)| k.as_resource_address())
        .unwrap();

    let addr = test.expect_return::<String>(3);
    assert_eq!(addr, actual_resx.to_string());
}

#[test]
fn it_allows_calls_to_component_using_the_allocated_address() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);

    let template_addr = test.get_template_address("AddressAllocationTest");

    let result = test.execute_expect_success(
        Transaction::builder_localnet(Epoch(1))
            .allocate_component_address("my_addr")
            .allocate_resource_address("my_res")
            .call_function(template_addr, "create_from_allocations", args![
                Workspace("my_addr"),
                Workspace("my_res")
            ])
            .call_method("my_addr", "get_resource_address", args![])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    let actual_resx = result
        .expect_success()
        .up_iter()
        .find_map(|(k, _)| k.as_resource_address())
        .unwrap();

    let addr = test.expect_return::<ResourceAddress>(3);
    assert_eq!(addr, actual_resx);
}

#[test]
fn it_allows_calls_to_component_using_a_component_on_the_workspace() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);

    let expected_account_addr =
        derive_component_address_from_public_key(&ACCOUNT_TEMPLATE_ADDRESS, &test.to_public_key_bytes());

    test.execute_expect_success(
        Transaction::builder_localnet(Epoch(1))
            .create_account(test.to_public_key_bytes())
            // Put the created account address on the workspace, and
            .put_last_instruction_output_on_workspace("account")
            // use it to call "take"
            .call_method(xtr_faucet_component(), "take", args![Workspace("account")])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    let _account = test.read_only_state_store().get_account(expected_account_addr).unwrap();
}

#[test]
fn it_scopes_address_allocations() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);

    let template_addr = test.get_template_address("AddressAllocationTest");

    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .allocate_component_address("my_addr") // Allocates 0
            // We pass in the allocation ids as numbers to prevent them explicitly coming into scope. e.g. like a
            // malicious contract attempting to guess the id
            .call_function(template_addr, "attempt_access_to_component_alloc_addr", args![0])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    assert_reject_reason(reason, RuntimeError::AddressAllocationNotInScope { id: 0 });

    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .allocate_resource_address("my_res") // Allocates 0
            .call_function(template_addr, "attempt_access_to_resource_alloc_addr", args![0])
            .build_and_seal(test.secret_key()),
        vec![],
    );
    assert_reject_reason(reason, RuntimeError::AddressAllocationNotInScope { id: 0 });

    // Cross template call - fails because the allocation was not brought into scope
    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .allocate_component_address("my_addr")
            .allocate_resource_address("my_res")
            .call_function(template_addr, "cross_template_call_with_ids", args![
                template_addr,
                0,
                1
            ])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    assert_reject_reason(reason, RuntimeError::AddressAllocationNotInScope { id: 0 });

    // Cross template call - succeeds because the allocations where passed into scope
    test.execute_expect_success(
        Transaction::builder_localnet(Epoch(1))
            .allocate_component_address("my_addr")
            .allocate_resource_address("my_res")
            .call_function(template_addr, "cross_template_call_with_allocs", args![
                template_addr,
                Workspace("my_addr"),
                Workspace("my_res")
            ])
            .build_and_seal(test.secret_key()),
        vec![],
    );
}

#[test]
fn it_rejects_consuming_an_allocation_made_by_another_template() {
    let mut test = TemplateTest::new(CRATE_PATH, [
        "tests/templates/address_allocation",
        "tests/templates/faucet",
    ]);

    let template_a = test.get_template_address("AddressAllocationTest");
    let template_b = test.get_template_address("TestFaucet");
    let pk = test.to_public_key_bytes();

    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .call_function(template_a, "allocate_and_pass_to_foreign_template", args![
                pk, template_b
            ])
            .build_and_seal(test.secret_key()),
        vec![],
    );
    assert_reject_reason(reason, RuntimeError::AddressAllocationTemplateMismatch {
        id: 0,
        allocated_by: template_a,
        used_by: template_b,
    });
}

#[test]
fn it_runs_the_auth_hook_in_a_frame_that_does_not_hold_the_hook_allocation() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);

    let template_addr = test.get_template_address("AddressAllocationTest");
    let pk = test.to_public_key_bytes();
    let hook_component = derive_component_address_from_public_key(&template_addr, &pk);

    // The creating frame holds the hook component's allocation and may act on the resource. The child frame it
    // calls does not, so its mint runs the hook, which needs the hook component to exist.
    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .call_function(template_addr, "create_hooked_resource_and_call_unscoped_frame", args![
                template_addr,
                pk
            ])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    // The resource address is unknown before execution, so this pins the error's message from the hook component
    // onwards, together with its failure code.
    assert_eq!(reason.execution_failure_code(), Some(ExecutionFailureCode::NotFound));
    let expected =
        format!("has an auth hook on component {hook_component}, which the transaction did not declare as an input");
    assert!(
        reason.to_string().contains(&expected),
        "Expected reject reason containing \"{expected}\" but got \"{reason}\""
    );
}

#[test]
fn it_lets_a_callee_forward_and_store_a_pending_address_it_was_given() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);

    let template_addr = test.get_template_address("AddressAllocationTest");

    // The callee holds only the address, so it can name the pending component without being able to skip its hooks
    // or consume its allocation.
    test.execute_expect_success(
        Transaction::builder_localnet(Epoch(1))
            .call_function(template_addr, "hand_pending_address_to_callee", args![template_addr])
            .build_and_seal(test.secret_key()),
        vec![],
    );
}

#[test]
fn it_rejects_allocation_if_component_already_exists() {
    let mut test = TemplateTest::new(CRATE_PATH, ["tests/templates/address_allocation"]);
    let template_addr = test.get_template_address("AddressAllocationTest");
    let pk = test.to_public_key_bytes();

    // First transaction creates the component for `pk`
    test.execute_expect_success(
        Transaction::builder_localnet(Epoch(1))
            .call_function(template_addr, "create_with_pk", args![pk])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    // Second transaction attempts to allocate an address for the same `pk`
    let reason = test.execute_expect_failure(
        Transaction::builder_localnet(Epoch(1))
            .call_function(template_addr, "allocate_only_for_pk", args![pk])
            .build_and_seal(test.secret_key()),
        vec![],
    );

    let expected_addr = derive_component_address_from_public_key(&template_addr, &pk);
    assert_reject_reason(reason, RuntimeError::ComponentAlreadyExists { address: expected_addr });
}
