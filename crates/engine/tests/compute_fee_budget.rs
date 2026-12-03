//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! The per-transaction WASM compute budget is bounded by the fees paid, except in the fee intent,
//! which runs on a flat `FREE_COMPUTE_GRACE_POINTS` of credit — enough to source its fee (withdraw,
//! claim-burn, AMM swap, …) before it calls `pay_fee`. Past the fee checkpoint each WASM call's
//! metering allowance is capped to the points the fees paid so far can cover. These tests prove a
//! transaction cannot extract more than the credit of unpaid compute, that paying more raises the
//! allowance in the main instructions but not in the fee intent, and that fee-sourcing compute
//! within the credit is allowed.

use tari_crypto::ristretto::RistrettoSecretKey;
use tari_engine::fees::FeeTable;
use tari_engine_types::{
    commit_result::{ExecutionFailureCode, RejectReason, TransactionResult},
    fees::FeeSource,
    hashing::hash_template_code,
    limits::FREE_COMPUTE_GRACE_POINTS,
};
use tari_ootle_transaction::{Epoch, Transaction, args};
use tari_template_abi::{EngineOp, FunctionDef, FunctionKind, TemplateDef, TemplateDefV2, Type};
use tari_template_lib::{
    args::{CallAction, CallFunctionArg, CallInvokeArg},
    types::{ComponentAddress, NonFungibleAddress, TemplateAddress, bytes::Bytes},
};
use tari_template_test_tooling::{Package, TemplateTest};

const CRATE_PATH: &str = env!("CARGO_MANIFEST_DIR");
const METERING_BENCH: &str = "tests/templates/metering_bench";

/// A call sized above the grace (and above `grace + the tests' fee payment`, so it still traps when
/// a tiny fee is paid) but well under `MAX_WASM_POINTS_PER_TRANSACTION`, so the per-transaction hard
/// cap is never the binding constraint — only the payment-funded allowance is.
const ABOVE_GRACE_POINTS: u64 = FREE_COMPUTE_GRACE_POINTS * 2;
/// A call sized below the grace, runnable on credit before any fee is paid.
const BELOW_GRACE_POINTS: u64 = FREE_COMPUTE_GRACE_POINTS / 2;

struct Harness {
    test: TemplateTest,
    bench: TemplateAddress,
    account: ComponentAddress,
    owner: NonFungibleAddress,
    key: RistrettoSecretKey,
    per_round: u64,
}

/// Builds a test where only WASM execution is priced (1 fee unit per metering point) so a
/// transaction's fee charge equals the points it consumed and a small payment isolates the compute
/// budget, then calibrates points-per-round so calls can be sized to a known multiple of the grace.
fn setup() -> Harness {
    let mut test = TemplateTest::new(CRATE_PATH, [METERING_BENCH]);
    let bench = test.get_template_address("MeteringBench");
    let (account, owner, key) = test.create_funded_account();

    let mut fee_table = FeeTable::zero_rated();
    fee_table.per_wasm_point_cost = 1;
    fee_table.wasm_points_cost_divisor = 1;
    test.set_fee_table(fee_table);
    test.enable_fees();

    let per_round = {
        let mut points = |rounds: u64| -> u64 {
            let tx = Transaction::builder_localnet(Epoch(1))
                .pay_fee_from_component(account, 900_000_000u64)
                .call_function(bench, "bench_div_u64", args![rounds])
                .build_and_seal(&key);
            let result = test.execute_expect_success(tx, vec![owner.clone()]);
            result
                .finalize
                .fee_receipt
                .fee_breakdown()
                .iter()
                .find_map(|(s, a)| (*s == FeeSource::WasmExecution).then_some(*a))
                .expect("WasmExecution charge present")
        };
        (points(20_000) - points(10_000)) / 10_000
    };

    Harness {
        test,
        bench,
        account,
        owner,
        key,
        per_round,
    }
}

fn assert_insufficient_fees(reason: &RejectReason) {
    assert!(
        matches!(reason, RejectReason::InsufficientFeesPaid(_)),
        "expected an insufficient-fees-for-compute failure, got {reason:?}",
    );
}

fn assert_fee_intent_credit_exceeded(reason: &RejectReason) {
    assert!(
        matches!(
            reason,
            RejectReason::ExecutionFailure {
                code: ExecutionFailureCode::LimitExceeded,
                message,
            } if message.contains("compute credit")
        ),
        "expected the fee intent's compute credit to be the binding limit, got {reason:?}",
    );
}

/// A transaction that pays only a tiny fee cannot run more compute than that fee funds, even though
/// the call is well under the per-transaction hard cap and would otherwise succeed. The fee intent
/// still commits and the whole payment is collected, and because the credit does not extend past the
/// fee checkpoint the validator is paid for every point it ran — there is no absorbed loss.
#[test]
fn underpaid_compute_is_capped_at_what_the_payment_funds() {
    const FEE_PAYMENT: u64 = 1_000_000;

    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();

    let rounds = ABOVE_GRACE_POINTS / per_round;
    let tx = Transaction::builder_localnet(Epoch(1))
        .pay_fee_from_component(account, FEE_PAYMENT)
        .call_function(bench, "bench_div_u64", args![rounds])
        .build_and_seal(&key);

    let result = test.try_execute(tx, vec![owner]).unwrap();
    assert_insufficient_fees(result.expect_failure());

    assert!(
        result.finalize.is_fee_only(),
        "expected the fee intent to commit and the rest to be rejected (AcceptFeeRejectRest)",
    );
    let fee_receipt = &result.finalize.fee_receipt;
    assert_eq!(
        fee_receipt.total_fees_paid(),
        FEE_PAYMENT,
        "the entire fee payment should be collected",
    );
    assert_eq!(
        fee_receipt.total_refunded(),
        0,
        "nothing is refunded when compute exceeds the payment"
    );
    assert_eq!(
        fee_receipt.unpaid_debt(),
        0,
        "the allowance is exactly what the payment funds, so no compute runs unpaid",
    );
}

/// Nested cross-template calls draw on the same payment-funded allowance as the frame that made
/// them. Each of the two frames here fits the payment on its own but not together, so the second
/// to finish must trap: the fee intent commits and every point that ran is paid for.
#[test]
fn nested_calls_share_the_payment_funded_allowance() {
    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();

    let rounds = ABOVE_GRACE_POINTS / per_round;
    // What `paying_more_raises_the_compute_allowance` proves funds one frame of this size.
    let fee_payment = ABOVE_GRACE_POINTS + 10_000_000;
    let tx = Transaction::builder_localnet(Epoch(1))
        .pay_fee_from_component(account, fee_payment)
        .call_function(bench, "nested_div_u64", args![bench, 1u32, rounds])
        .build_and_seal(&key);

    let result = test.try_execute(tx, vec![owner]).unwrap();
    assert_insufficient_fees(result.expect_failure());
    assert!(
        result.finalize.is_fee_only(),
        "expected the fee intent to commit and the rest to be rejected (AcceptFeeRejectRest), got {:?}",
        result.finalize.result,
    );
    let fee_receipt = &result.finalize.fee_receipt;
    assert_eq!(fee_receipt.total_fees_paid(), fee_payment);
    assert_eq!(
        fee_receipt.unpaid_debt(),
        0,
        "nested frames must not run compute the payment does not fund",
    );
}

/// The credit is scoped to the fee intent. A call sized within the grace — and which therefore
/// succeeds inside a fee intent, per `fee_intent_may_spend_compute_within_grace_before_paying` —
/// still traps when it runs in the main instructions of a transaction whose payment does not fund
/// it. Without this scoping every transaction would carry `FREE_COMPUTE_GRACE_POINTS` of compute it
/// never pays for, on top of what it bought.
#[test]
fn grace_does_not_extend_past_the_fee_checkpoint() {
    const FEE_PAYMENT: u64 = 1_000_000;
    // The payment must fund materially less than the call needs, so the credit is what the call
    // would otherwise be leaning on.
    const _: () = assert!(BELOW_GRACE_POINTS > FEE_PAYMENT * 2);

    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();

    let rounds = BELOW_GRACE_POINTS / per_round;
    let tx = Transaction::builder_localnet(Epoch(1))
        .pay_fee_from_component(account, FEE_PAYMENT)
        .call_function(bench, "bench_div_u64", args![rounds])
        .build_and_seal(&key);

    let result = test.try_execute(tx, vec![owner]).unwrap();
    assert_insufficient_fees(result.expect_failure());
}

/// Paying more fees raises the compute allowance: the same call that fails when underpaid commits
/// when the fee funds compute beyond the grace.
#[test]
fn paying_more_raises_the_compute_allowance() {
    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();

    let rounds = ABOVE_GRACE_POINTS / per_round;
    // Sized from the call's point cost (1 fee unit per point) plus margin for the fixed charges,
    // so it keeps funding the call as the grace constant moves.
    let fee_payment = ABOVE_GRACE_POINTS + 10_000_000;
    let tx = Transaction::builder_localnet(Epoch(1))
        .pay_fee_from_component(account, fee_payment)
        .call_function(bench, "bench_div_u64", args![rounds])
        .build_and_seal(&key);

    test.execute_expect_success(tx, vec![owner]);
}

/// The fee intent may spend real compute to source its fee before it pays, as long as it stays within
/// the grace.
#[test]
fn fee_intent_may_spend_compute_within_grace_before_paying() {
    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();

    let rounds = BELOW_GRACE_POINTS / per_round;
    let tx = Transaction::builder_localnet(Epoch(1))
        .with_fee_instructions_builder(|builder| {
            builder
                .call_function(bench, "bench_div_u64", args![rounds])
                .pay_fee_from_component(account, 20_000_000u64)
        })
        .build_and_seal(&key);

    test.execute_expect_success(tx, vec![owner]);
}

/// A fee intent that tries to run more than the grace of compute before paying traps out-of-gas and
/// the whole transaction is rejected — bounding the free compute extractable by stuffing an unbounded
/// loop into the fee intent.
#[test]
fn fee_intent_cannot_exceed_grace_compute() {
    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();

    let rounds = ABOVE_GRACE_POINTS / per_round;
    let tx = Transaction::builder_localnet(Epoch(1))
        .with_fee_instructions_builder(|builder| {
            builder
                .call_function(bench, "bench_div_u64", args![rounds])
                .pay_fee_from_component(account, 50_000_000u64)
        })
        .build_and_seal(&key);

    let reason = test.execute_expect_failure(tx, vec![owner]);
    assert_fee_intent_credit_exceeded(&reason);
}

/// The fee intent's credit is flat: paying first does not buy more compute inside it. A payment
/// that comfortably funds the call in the main instructions still leaves it trapped when the call
/// runs in the fee intent.
///
/// Without this, the fee intent would be the only place worth executing anything. A failure there
/// leaves no checkpoint to fall back to, so the transaction settles as a rejection that collects
/// nothing — the same work in the main instructions falls back to a fee-intent commit and is paid
/// for.
#[test]
fn paying_first_does_not_raise_the_fee_intents_allowance() {
    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();

    let rounds = ABOVE_GRACE_POINTS / per_round;
    // The payment `paying_more_raises_the_compute_allowance` proves is enough to run this call in
    // the main instructions.
    let fee_payment = ABOVE_GRACE_POINTS + 10_000_000;
    let tx = Transaction::builder_localnet(Epoch(1))
        .with_fee_instructions_builder(|builder| {
            builder
                .pay_fee_from_component(account, fee_payment)
                .call_function(bench, "bench_div_u64", args![rounds])
        })
        .build_and_seal(&key);

    let reason = test.execute_expect_failure(tx, vec![owner]);
    assert_fee_intent_credit_exceeded(&reason);
}

/// The credit binds a dry run as it binds a real run, so an above-credit fee intent fails
/// estimation instead of first appearing at submission — where the sender has no remediation
/// beyond restructuring the transaction.
#[test]
fn a_dry_run_is_bound_by_the_fee_intents_credit() {
    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();

    let rounds = ABOVE_GRACE_POINTS / per_round;
    let tx = Transaction::builder_localnet(Epoch(1))
        .with_fee_instructions_builder(|builder| {
            builder
                .call_function(bench, "bench_div_u64", args![rounds])
                .pay_fee_from_component(account, 50_000_000u64)
        })
        .build_and_seal(&key);

    test.set_dry_run(true);
    let reason = test.execute_expect_failure(tx, vec![owner]);
    assert_fee_intent_credit_exceeded(&reason);
}

/// Host-only instructions after the last WASM call are charged outside every invocation's
/// allowance, so a main intent that spends its allowance and then runs them can finish a few
/// microtari past the payment. The fee intent paid for its own commit, so that commit still settles
/// and collects the whole payment; the shortfall is no reason to refund the work that already ran.
#[test]
fn charges_after_the_last_invocation_still_collect_the_payment() {
    const TRAILING_HOST_CALLS: u64 = 8;

    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();
    let mut fee_table = test.fee_table().clone();
    fee_table.per_module_call_cost = 1;
    test.set_fee_table(fee_table);

    let rounds = ABOVE_GRACE_POINTS / per_round;
    let tx = |payment: u64| {
        let mut builder = Transaction::builder_localnet(Epoch(1))
            .pay_fee_from_component(account, payment)
            .call_function(bench, "bench_div_u64", args![rounds]);
        for _ in 0..TRAILING_HOST_CALLS {
            builder = builder.drop_all_proofs_in_workspace();
        }
        builder.build_and_seal(&key)
    };

    // Both payments encode at the same width, so the two runs meter identically.
    let funded = test.execute_expect_success(tx(ABOVE_GRACE_POINTS * 2), vec![owner.clone()]);
    let charged = funded.finalize.fee_receipt.total_fees_charged();

    // Short by less than the trailing calls cost: the WASM call still fits its allowance and
    // finishes, and only the trailing calls take the total past the payment.
    let payment = charged - TRAILING_HOST_CALLS / 2;
    let result = test.try_execute(tx(payment), vec![owner]).unwrap();
    assert_eq!(
        result.wasm_execution_points, funded.wasm_execution_points,
        "the WASM call must run to completion"
    );

    assert!(
        result.finalize.is_fee_only(),
        "expected the fee intent to commit and the rest to be rejected (AcceptFeeRejectRest), got {:?}",
        result.finalize.result,
    );
    assert_insufficient_fees(result.expect_failure());
    let fee_receipt = &result.finalize.fee_receipt;
    assert_eq!(fee_receipt.total_fees_paid(), payment, "the whole payment is collected");
    assert_eq!(
        fee_receipt.total_fees_charged(),
        charged,
        "the receipt reports what was metered"
    );
    assert_eq!(fee_receipt.unpaid_debt(), TRAILING_HOST_CALLS / 2);
}

/// A fee intent whose own commit costs more than it paid commits nothing. The fee checkpoint prices
/// the fee intent's execution as the fee-intent fallback does, so a payment that covers the fee
/// intent's state but not the compute it ran is rejected at the checkpoint: the main intent never
/// starts, and the rejection reports the fee intent's execution in the fee it requires.
#[test]
fn the_fee_checkpoint_prices_the_fee_intents_execution() {
    // Covers every charge under this fee table except the points the fee intent's own call ran.
    const FEE_PAYMENT: u64 = 1_000;
    const MAIN_HOST_CALLS: u64 = 8;

    let Harness {
        mut test,
        bench,
        account,
        owner,
        key,
        per_round,
    } = setup();
    // Host-only instructions are charged as they run and need no compute allowance, so their
    // charges show whether the main intent ran at all.
    let mut fee_table = test.fee_table().clone();
    fee_table.per_module_call_cost = 1;
    test.set_fee_table(fee_table);

    let rounds = BELOW_GRACE_POINTS / per_round;
    let tx = |host_calls: u64| {
        let mut builder = Transaction::builder_localnet(Epoch(1)).with_fee_instructions_builder(|builder| {
            builder
                .call_function(bench, "bench_div_u64", args![rounds])
                .pay_fee_from_component(account, FEE_PAYMENT)
        });
        for _ in 0..host_calls {
            builder = builder.drop_all_proofs_in_workspace();
        }
        builder.build_and_seal(&key)
    };

    let one_call = test.try_execute(tx(1), vec![owner.clone()]).unwrap();
    let result = test.try_execute(tx(MAIN_HOST_CALLS), vec![owner]).unwrap();

    let TransactionResult::Reject(RejectReason::InsufficientFeesPaid(message)) = &result.finalize.result else {
        panic!(
            "expected the whole transaction to be rejected, got {:?}",
            result.finalize.result
        );
    };
    let breakdown = result.finalize.fee_receipt.fee_breakdown();
    assert_eq!(
        breakdown.get(FeeSource::RuntimeCall),
        one_call
            .finalize
            .fee_receipt
            .fee_breakdown()
            .get(FeeSource::RuntimeCall),
        "the main intent must not start: {message}",
    );
    assert_eq!(result.finalize.fee_receipt.total_fees_paid(), 0);

    let fee_intent_execution = breakdown.get(FeeSource::WasmExecution);
    assert_eq!(
        fee_intent_execution, result.wasm_execution_points,
        "the rejection must price the fee intent's execution"
    );
    assert!(result.finalize.charged_fees() >= fee_intent_execution);
}

fn wat_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\{b:02x}")).collect()
}

fn single_fn_template_def(template_name: &str) -> Vec<u8> {
    TemplateDef::V2(TemplateDefV2 {
        template_name: template_name.to_string(),
        abi_version: 0,
        functions: vec![FunctionDef {
            name: "main".to_string(),
            kind: FunctionKind::Function,
            arguments: vec![],
            output: Type::Unit,
        }],
    })
    .encode_for_wasm_embedding()
    .unwrap()
}

/// Hand-written WAT callee whose `main` executes `iters` metered loop iterations (~6 points/iter).
fn burn_callee_template(iters: u32) -> Vec<u8> {
    let template_def = single_fn_template_def("BurnCallee");
    let wat = format!(
        r#"
        (module
          (memory (export "memory") 3)
          (data (i32.const 16) "\05\00\00\00\80")
          (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
          (func (export "tari_free") (param i32))
          (func (export "BurnCallee_main") (param i32 i32) (result i32) (local i32)
            (local.set 2 (i32.const {iters}))
            (loop
              (local.set 2 (i32.sub (local.get 2) (i32.const 1)))
              (br_if 0 (local.get 2)))
            (i32.const 20))
          (@custom "tari_tdef" "{template_def}")
        )
        "#,
        template_def = wat_bytes(&template_def),
    );
    wat::parse_str(&wat).unwrap()
}

/// Hand-written WAT caller that calls `callee` via `EngineOp::CallInvoke`, then runs `alloc_body`
/// inside `tari_alloc` when the engine stages the nested call's response.
fn alloc_burner_template(callee: TemplateAddress, alloc_body: &str) -> Vec<u8> {
    let template_def = single_fn_template_def("AllocBurner");
    let call_fn_arg = tari_bor::encode(&CallFunctionArg {
        template_address: callee,
        function: "main".to_string(),
        args: vec![],
    })
    .unwrap();
    let invoke_arg = tari_bor::encode(&CallInvokeArg {
        action: CallAction::CallFunction,
        args: vec![Bytes::from(call_fn_arg)],
    })
    .unwrap();
    let wat = format!(
        r#"
        (module
          (import "env" "tari_engine" (func (param i32 i32 i32) (result i32)))
          (memory (export "memory") 3)
          (global (mut i32) (i32.const 0))
          (data (i32.const 16) "\05\00\00\00\80")
          (data (i32.const 2048) "{arg}")
          (func (export "tari_alloc") (param i32) (result i32) (local i32)
            (if (global.get 0)
              (then
                {alloc_body}
              ))
            (i32.const 1024))
          (func (export "tari_free") (param i32))
          (func (export "AllocBurner_main") (param i32 i32) (result i32)
            (global.set 0 (i32.const 1))
            (drop (call 0 (i32.const {op}) (i32.const 2048) (i32.const {arg_len})))
            (i32.const 20))
          (@custom "tari_tdef" "{template_def}")
        )
        "#,
        arg = wat_bytes(&invoke_arg),
        arg_len = invoke_arg.len(),
        op = EngineOp::CallInvoke.as_i32(),
        template_def = wat_bytes(&template_def),
    );
    wat::parse_str(&wat).unwrap()
}

fn setup_alloc_burner_test(
    callee_iters: u32,
    alloc_body: &str,
) -> (
    TemplateTest,
    TemplateAddress,
    ComponentAddress,
    NonFungibleAddress,
    RistrettoSecretKey,
) {
    let callee_code = burn_callee_template(callee_iters);
    let callee_addr = hash_template_code(&callee_code);
    let caller_code = alloc_burner_template(callee_addr, alloc_body);
    let caller_addr = hash_template_code(&caller_code);

    let mut builder = Package::builder();
    builder.add_all_builtin_templates();
    builder.add_template_from_code(callee_addr, callee_code).unwrap();
    builder.add_template_from_code(caller_addr, caller_code).unwrap();

    let mut test = TemplateTest::from_package(builder.build());
    test.bootstrap_state();
    let (account, owner, key) = test.create_funded_account();

    let mut fee_table = FeeTable::zero_rated();
    fee_table.per_wasm_point_cost = 1;
    fee_table.wasm_points_cost_divisor = 1;
    test.set_fee_table(fee_table);
    test.enable_fees();

    (test, caller_addr, account, owner, key)
}

/// Guest `tari_alloc` invoked while staging an engine call response must run on the clamped
/// post-call meter, and trapping out-of-gas there must report `InsufficientFeesPaid`.
#[test]
fn response_allocation_respects_clamped_payment_allowance_and_reports_insufficient_fees() {
    const FEE_PAYMENT: u64 = 2_000_000;
    // Callee burns ~1.5M points (~6 points/iter), leaving ~0.5M headroom; `tari_alloc` tries to
    // burn ~1.2M points, which fits the unclamped outer meter but exceeds remaining headroom.
    let alloc_loop = "(local.set 1 (i32.const 200000)) \
                      (loop (local.set 1 (i32.sub (local.get 1) (i32.const 1))) (br_if 0 (local.get 1)))";
    let (mut test, caller, account, owner, key) = setup_alloc_burner_test(250_000, alloc_loop);

    let tx = Transaction::builder_localnet(Epoch(1))
        .pay_fee_from_component(account, FEE_PAYMENT)
        .call_function(caller, "main", args![])
        .build_and_seal(&key);

    let result = test.try_execute(tx, vec![owner]).unwrap();
    assert_insufficient_fees(result.expect_failure());
    assert!(result.finalize.is_fee_only());
    assert_eq!(result.finalize.fee_receipt.total_fees_paid(), FEE_PAYMENT);
    assert_eq!(
        result.finalize.fee_receipt.unpaid_debt(),
        0,
        "response allocation must not execute unpaid compute past the clamped allowance",
    );
    assert!(
        result.wasm_execution_points <= FEE_PAYMENT,
        "total WASM points {} exceeded payment allowance {FEE_PAYMENT}",
        result.wasm_execution_points,
    );
}

/// Inside a fee intent, guest `tari_alloc` after a nested call must also be bounded by the
/// remaining `FREE_COMPUTE_GRACE_POINTS` credit and report the credit limit rather than `TemplateError`.
#[test]
fn response_allocation_respects_fee_intent_compute_credit() {
    // Callee burns ~24M points; `tari_alloc` tries to burn ~18M more (exceeding the 32M credit).
    let alloc_loop = "(local.set 1 (i32.const 3000000)) \
                      (loop (local.set 1 (i32.sub (local.get 1) (i32.const 1))) (br_if 0 (local.get 1)))";
    let (mut test, caller, account, owner, key) = setup_alloc_burner_test(4_000_000, alloc_loop);

    let tx = Transaction::builder_localnet(Epoch(1))
        .with_fee_instructions_builder(|builder| {
            builder
                .call_function(caller, "main", args![])
                .pay_fee_from_component(account, 100_000u64)
        })
        .build_and_seal(&key);

    let result = test.try_execute(tx, vec![owner]).unwrap();
    assert_fee_intent_credit_exceeded(result.expect_failure());
    assert!(
        result.wasm_execution_points <= FREE_COMPUTE_GRACE_POINTS,
        "total WASM points {} exceeded fee intent credit {FREE_COMPUTE_GRACE_POINTS}",
        result.wasm_execution_points,
    );
}

/// A non-OOG trap inside guest `tari_alloc` while compute remains must still report `TemplateError`.
#[test]
fn non_oog_trap_in_response_allocation_remains_template_error() {
    let (mut test, caller, account, owner, key) = setup_alloc_burner_test(10, "(unreachable)");

    let tx = Transaction::builder_localnet(Epoch(1))
        .pay_fee_from_component(account, 2_000_000u64)
        .call_function(caller, "main", args![])
        .build_and_seal(&key);

    let result = test.try_execute(tx, vec![owner]).unwrap();
    assert!(
        matches!(
            result.expect_failure(),
            RejectReason::ExecutionFailure {
                code: ExecutionFailureCode::TemplateError,
                ..
            }
        ),
        "expected TemplateError for unreachable trap, got {:?}",
        result.expect_failure(),
    );
}
