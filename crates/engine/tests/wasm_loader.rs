//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Admission rules the engine applies to an untrusted template binary, and the bounds it keeps over
//! one while it runs. Every module here is hand-written: the `#[template]` macro cannot express a
//! module that declares a start function, an oversized table, or a malformed ABI section, and those
//! are exactly the shapes a published binary may arrive in.

use std::cell::Cell;

use tari_engine::wasm::{WasmExecutionError, WasmModule, WasmValidationError};
use tari_engine_types::{
    commit_result::{ExecutionFailureCode, RejectReason, TransactionResult},
    hashing::hash_template_code,
    limits,
};
use tari_ootle_transaction::{Epoch, Transaction, args};
use tari_template_abi::{ArgDef, FunctionDef, FunctionKind, TemplateDef, TemplateDefV2, Type};
use tari_template_lib::types::TemplateAddress;
use tari_template_test_tooling::{Package, TemplateTest};

/// Bor-encoded `TemplateDef::V2(TemplateDefV2 { template_name: "Buggy", abi_version: 0, functions: [FunctionDef {
/// name: "main", kind: FunctionKind::Function, arguments: [], output: Type::Unit }] })`, behind the 4-byte
/// little-endian length prefix `encode_for_wasm_embedding` adds. Shared with `tests/templates/buggy`, which embeds the
/// same blob.
const TEMPLATE_DEF: &[u8] = &[
    29, 0, 0, 0, 130, 1, 129, 131, 101, 66, 117, 103, 103, 121, 0, 129, 132, 100, 109, 97, 105, 110, 130, 0, 128, 128,
    130, 0, 128,
];

/// [`TEMPLATE_DEF`] with the V1 layout's index and its `main` in the V1 function layout:
/// `{ name, arguments, output, is_mut, is_migration }`.
const V1_TEMPLATE_DEF: &[u8] = &[
    28, 0, 0, 0, 130, 0, 129, 131, 101, 66, 117, 103, 103, 121, 0, 129, 133, 100, 109, 97, 105, 110, 128, 130, 0, 128,
    244, 244,
];

/// Renders bytes as a WAT string literal.
fn wat_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\{b:02x}")).collect()
}

/// A module carrying everything the loader requires of a template — the ABI section, the memory,
/// the entrypoint and the allocator pair — with `parts` splicing in whatever the test is about.
///
/// `tari_alloc` hands out one fixed region, at offset 1024: the engine stages a single `CallInfo`
/// per call, and nothing here allocates again. `Buggy_main` returns a pointer to the
/// `[u32 alloc_len][payload]` pair at offset 16 — clear of that region — whose payload is the
/// encoded unit the declared return type expects.
fn template_module(parts: &str) -> Vec<u8> {
    template_module_importing("", parts)
}

/// [`template_module`] for a module that also imports host functions, which the text format
/// requires to come before any definition.
fn template_module_importing(imports: &str, parts: &str) -> Vec<u8> {
    template_module_defining(TEMPLATE_DEF, imports, parts)
}

/// [`template_module_importing`] for a module whose ABI section is `template_def`, length prefix included.
fn template_module_defining(template_def: &[u8], imports: &str, parts: &str) -> Vec<u8> {
    let wat = format!(
        r#"
        (module
          {imports}
          (memory (export "memory") 3)
          (data (i32.const 16) "\05\00\00\00\80")
          {parts}
          (@custom "tari_tdef" "{}")
        )
        "#,
        wat_bytes(template_def)
    );
    wat::parse_str(&wat).unwrap()
}

/// The `Buggy` template's ABI section, declaring `main` with one argument of type `arg_type` and returning `output`.
fn template_def_with(arg_type: Type, output: Type) -> Vec<u8> {
    TemplateDef::V2(TemplateDefV2 {
        template_name: "Buggy".to_string(),
        abi_version: 0,
        functions: vec![FunctionDef {
            name: "main".to_string(),
            kind: FunctionKind::Function,
            arguments: vec![ArgDef {
                name: "arg".to_string(),
                arg_type,
            }],
            output,
        }],
    })
    .encode_for_wasm_embedding()
    .unwrap()
}

fn other(len: usize) -> Type {
    Type::Other { name: "A".repeat(len) }
}

/// The allocator pair and entrypoint a template that only has to load needs.
const ABI_EXPORTS: &str = r#"
    (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
    (func (export "tari_free") (param i32))
    (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 20))
"#;

fn validation_error(code: &[u8]) -> String {
    WasmModule::validate_and_load(code)
        .expect_err("module was accepted")
        .to_string()
}

#[test]
fn accepts_a_hand_written_template() {
    let def = WasmModule::validate_and_load(&template_module(ABI_EXPORTS)).unwrap();
    assert_eq!(def.template_name(), "Buggy");
}

#[test]
fn rejects_a_start_section() {
    // The start function is referenced by index rather than by name: a named symbol makes `wat`
    // emit a `name` custom section, which the loader rejects before it looks at anything else.
    let code = template_module(&format!(
        r#"
        {ABI_EXPORTS}
        (func)
        (start 3)
        "#
    ));

    let err = WasmModule::validate_and_load(&code).expect_err("module with a start section was accepted");
    assert!(
        matches!(
            err,
            tari_engine::template::TemplateLoaderError::WasmModuleError(WasmExecutionError::WasmValidationError(
                WasmValidationError::StartSectionNotAllowed
            ))
        ),
        "unexpected error: {err}"
    );
}

#[test]
fn rejects_a_table_declaring_more_elements_than_the_limit() {
    let over_limit = limits::WASM_LIMITS.max_table_elements + 1;

    // A declared maximum above the limit.
    let err = validation_error(&template_module(&format!(
        r#"
        {ABI_EXPORTS}
        (table 1 {over_limit} funcref)
        "#
    )));
    assert!(err.contains("table element limit"), "unexpected error: {err}");

    // A minimum above the limit, which the host allocates outright at instantiation.
    let err = validation_error(&template_module(&format!(
        r#"
        {ABI_EXPORTS}
        (table {over_limit} funcref)
        "#
    )));
    assert!(err.contains("table element limit"), "unexpected error: {err}");
}

#[test]
fn rejects_a_memory_declaring_more_pages_than_the_limit() {
    let over_limit = limits::WASM_LIMITS.max_memory_pages + 1;
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory (export "memory") {over_limit})
          {ABI_EXPORTS}
          (@custom "tari_tdef" "{}")
        )
        "#,
        wat_bytes(TEMPLATE_DEF)
    ))
    .unwrap();

    let err = validation_error(&code);
    assert!(err.contains("memory limit"), "unexpected error: {err}");
}

#[test]
fn the_template_def_fixture_is_the_encoded_buggy_definition() {
    let def = TemplateDef::V2(TemplateDefV2 {
        template_name: "Buggy".to_string(),
        abi_version: 0,
        functions: vec![FunctionDef {
            name: "main".to_string(),
            kind: FunctionKind::Function,
            arguments: vec![],
            output: Type::Unit,
        }],
    });
    assert_eq!(def.encode_for_wasm_embedding().unwrap(), TEMPLATE_DEF);
}

#[test]
fn rejects_a_v1_template_definition() {
    let code = template_module_defining(V1_TEMPLATE_DEF, "", ABI_EXPORTS);

    let err = validation_error(&code);
    assert!(err.contains("V1 layout"), "unexpected error: {err}");
}

#[test]
fn rejects_a_module_without_a_template_def_section() {
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory (export "memory") 1)
          {ABI_EXPORTS}
        )
        "#
    ))
    .unwrap();

    let err = validation_error(&code);
    assert!(err.contains("tari_tdef"), "unexpected error: {err}");
}

/// The legacy embedding: a guest-controlled `_ABI_TEMPLATE_DEF` global pointing into linear memory.
/// The engine reads the ABI from the module's own section and never from guest memory, so a module
/// that carries only the global is one without an ABI.
#[test]
fn rejects_a_module_carrying_only_the_legacy_abi_global() {
    let code = wat::parse_str(
        r#"
        (module
          (memory (export "memory") 1)
          (global (export "_ABI_TEMPLATE_DEF") i32 (i32.const -1))
        )
        "#,
    )
    .unwrap();

    let err = validation_error(&code);
    assert!(err.contains("tari_tdef"), "unexpected error: {err}");
}

#[test]
fn rejects_a_malformed_template_def_section() {
    // Shorter than the length prefix.
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory (export "memory") 1)
          {ABI_EXPORTS}
          (@custom "tari_tdef" "\01\02")
        )
        "#
    ))
    .unwrap();
    let err = validation_error(&code);
    assert!(err.contains("length prefix"), "unexpected error: {err}");

    // A length prefix that overruns the section.
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory (export "memory") 1)
          {ABI_EXPORTS}
          (@custom "tari_tdef" "\ff\00\00\00\80")
        )
        "#
    ))
    .unwrap();
    let err = validation_error(&code);
    assert!(err.contains("inconsistent"), "unexpected error: {err}");

    // A length prefix that stops short of the section, leaving trailing bytes after it.
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory (export "memory") 1)
          {ABI_EXPORTS}
          (@custom "tari_tdef" "\05\00\00\00\80\00")
        )
        "#
    ))
    .unwrap();
    let err = validation_error(&code);
    assert!(err.contains("inconsistent"), "unexpected error: {err}");

    // A prefix matching the section over a valid `TemplateDef` followed by a trailing CBOR item.
    let mut section = TEMPLATE_DEF.to_vec();
    section.push(0x00);
    let full_len = u32::try_from(section.len()).unwrap();
    section[..4].copy_from_slice(&full_len.to_le_bytes());
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory (export "memory") 1)
          {ABI_EXPORTS}
          (@custom "tari_tdef" "{}")
        )
        "#,
        wat_bytes(&section)
    ))
    .unwrap();
    let err = validation_error(&code);
    assert!(err.contains("decode template definition"), "unexpected error: {err}");

    // A well-formed prefix over a payload that is not a `TemplateDef`.
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory (export "memory") 1)
          {ABI_EXPORTS}
          (@custom "tari_tdef" "\05\00\00\00\ff")
        )
        "#
    ))
    .unwrap();
    let err = validation_error(&code);
    assert!(err.contains("decode template definition"), "unexpected error: {err}");
}

#[test]
fn rejects_more_tables_than_the_limit() {
    let tables = "(table 1 funcref)\n".repeat(limits::WASM_LIMITS.max_tables + 1);
    let code = template_module(&format!(
        r#"
        {ABI_EXPORTS}
        {tables}
        "#
    ));

    let err = validation_error(&code);
    assert!(err.contains("tables"), "unexpected error: {err}");
}

#[test]
fn rejects_more_globals_than_the_limit() {
    let globals = "(global i32 (i32.const 0))\n".repeat(limits::WASM_LIMITS.max_globals + 1);
    let code = template_module(&format!(
        r#"
        {ABI_EXPORTS}
        {globals}
        "#
    ));

    let err = validation_error(&code);
    assert!(err.contains("globals"), "unexpected error: {err}");
}

/// The exports every template needs: the memory [`template_module`] adds, and [`ABI_EXPORTS`].
const NUM_ABI_EXPORTS: usize = 4;

/// The names an instance of `code` exports, which wasmer builds a map of at every instantiation.
fn instance_export_names(code: &[u8]) -> Vec<String> {
    let tari_engine::template::LoadedTemplate::Wasm(loaded) = WasmModule::load(code).expect("module was rejected");
    let mut store = loaded.create_store();
    let instance = wasmer::Instance::new(&mut store, loaded.wasm_module(), &wasmer::imports! {}).unwrap();
    instance.exports.iter().map(|(name, _)| name.clone()).collect()
}

/// A stored template loads whatever it exports, so what its instances cost cannot depend on how many
/// exports it declares.
#[test]
fn an_instance_of_a_stored_template_carries_only_the_exports_the_engine_uses() {
    let exports = ["global", "table", "memory"]
        .iter()
        .flat_map(|kind| (0..100).map(move |i| format!("(export \"{kind}{i}\" ({kind} 0))\n")))
        .collect::<String>();
    let code = template_module(&format!(
        r#"
        (global i32 (i32.const 0))
        (table 1 funcref)
        {ABI_EXPORTS}
        {exports}
        "#
    ));
    WasmModule::validate(&code).expect_err("a module over the export limit was accepted");

    let mut names = instance_export_names(&code);
    let mut expected = instance_export_names(&template_module(ABI_EXPORTS));
    names.sort();
    expected.sort();
    assert_eq!(names, expected);
    for name in ["memory", "tari_alloc", "tari_free", "Buggy_main"] {
        assert!(names.iter().any(|n| n == name), "{name} is not exported");
    }

    load_and_call(code).expect("call failed");
}

/// The engine exports every mutable global itself, on top of what the module exports.
#[test]
fn the_exports_of_an_instance_are_bounded_for_a_module_at_the_limits() {
    let max_exports = limits::WASM_LIMITS.max_exports;
    let max_mutable_globals = limits::WASM_LIMITS.max_mutable_globals;
    let exports = (NUM_ABI_EXPORTS..max_exports)
        .map(|i| format!("(export \"e{i}\" (global 0))\n"))
        .collect::<String>();
    let module_with_mutable_globals = |count: usize| {
        let globals = "(global (mut i32) (i32.const 0))\n".repeat(count);
        template_module(&format!(
            "(global i32 (i32.const 0))\n{globals}\n{ABI_EXPORTS}\n{exports}"
        ))
    };

    let code = module_with_mutable_globals(max_mutable_globals);
    WasmModule::validate_and_load(&code).expect("a module at the limits was refused");
    let baseline = instance_export_names(&template_module(ABI_EXPORTS)).len();
    assert_eq!(instance_export_names(&code).len(), baseline + max_mutable_globals);

    let err = WasmModule::validate(&module_with_mutable_globals(max_mutable_globals + 1))
        .expect_err("a module over the mutable global limit was accepted");
    assert!(
        matches!(
            err,
            tari_engine::template::TemplateLoaderError::WasmModuleError(WasmExecutionError::WasmValidationError(
                WasmValidationError::TooManyMutableGlobals { count, max_mutable_globals: max }
            )) if count == max_mutable_globals + 1 && max == max_mutable_globals
        ),
        "unexpected error: {err}"
    );
}

/// The limit counts every export, whatever kind of item it names and however many other exports name
/// the same one.
#[test]
fn rejects_more_exports_than_the_limit() {
    let max = limits::WASM_LIMITS.max_exports;
    for kind in ["global", "table", "memory"] {
        let module_with_exports = |total: usize| {
            let exports = (NUM_ABI_EXPORTS..total)
                .map(|i| format!("(export \"e{i}\" ({kind} 0))\n"))
                .collect::<String>();
            template_module(&format!(
                r#"
                (global i32 (i32.const 0))
                (table 1 funcref)
                {ABI_EXPORTS}
                {exports}
                "#
            ))
        };

        WasmModule::validate_and_load(&module_with_exports(max))
            .unwrap_or_else(|err| panic!("{max} exports of kind {kind} were refused: {err}"));

        let err = WasmModule::validate(&module_with_exports(max + 1))
            .expect_err("a module over the export limit was accepted");
        assert!(
            matches!(
                err,
                tari_engine::template::TemplateLoaderError::WasmModuleError(WasmExecutionError::WasmValidationError(
                    WasmValidationError::TooManyExports { count, max_exports }
                )) if count == max + 1 && max_exports == max
            ),
            "unexpected error for {kind}: {err}"
        );
    }
}

#[test]
fn rejects_an_export_name_longer_than_the_limit() {
    let max = limits::WASM_LIMITS.max_export_name_length;
    let module_with_export_name = |len: usize| {
        let name = "e".repeat(len);
        template_module(&format!(
            r#"
            {ABI_EXPORTS}
            (global (export "{name}") i32 (i32.const 0))
            "#
        ))
    };

    WasmModule::validate_and_load(&module_with_export_name(max)).expect("an export name at the limit was refused");

    let err = WasmModule::validate(&module_with_export_name(max + 1))
        .expect_err("an export name over the limit was accepted");
    assert!(
        matches!(
            err,
            tari_engine::template::TemplateLoaderError::WasmModuleError(WasmExecutionError::WasmValidationError(
                WasmValidationError::ExportNameTooLong { length, max_length }
            )) if length == max + 1 && max_length == max
        ),
        "unexpected error: {err}"
    );
}

/// The engine calls `tari_alloc` and `tari_free` on every invocation, so a module that exports
/// neither — or exports them under another signature — is refused at admission.
#[test]
fn rejects_a_missing_or_mistyped_allocator() {
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory (export "memory") 1)
          (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 20))
          (@custom "tari_tdef" "{}")
        )
        "#,
        wat_bytes(TEMPLATE_DEF)
    ))
    .unwrap();
    let err = validation_error(&code);
    assert!(err.contains("tari_alloc"), "unexpected error: {err}");

    let code = template_module(
        r#"
        (func (export "tari_alloc") (param i64) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 20))
        "#,
    );
    let err = validation_error(&code);
    assert!(err.contains("tari_alloc"), "unexpected error: {err}");
}

#[test]
fn rejects_an_entrypoint_with_the_wrong_signature() {
    let code = template_module(
        r#"
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32) (result i32) (i32.const 20))
        "#,
    );

    let err = validation_error(&code);
    assert!(err.contains("Buggy_main"), "unexpected error: {err}");
}

#[test]
fn rejects_a_module_without_a_memory_export() {
    let code = wat::parse_str(format!(
        r#"
        (module
          (memory 1)
          {ABI_EXPORTS}
          (@custom "tari_tdef" "{}")
        )
        "#,
        wat_bytes(TEMPLATE_DEF)
    ))
    .unwrap();

    let err = validation_error(&code);
    assert!(err.contains("`memory`"), "unexpected error: {err}");
}

#[test]
fn rejects_an_unexpected_exported_function() {
    let code = template_module(&format!(
        r#"
        {ABI_EXPORTS}
        (func (export "i_shouldnt_be_here") (result i32) (i32.const 0))
        "#
    ));

    let err = validation_error(&code);
    assert!(err.contains("i_shouldnt_be_here"), "unexpected error: {err}");
}

/// A template writes to the validator's log through engine calls, which are metered and whose log
/// entries are bounded per transaction, and through the one panic that ends a call. A module
/// importing a debug host call is refused.
#[test]
fn rejects_a_module_importing_tari_debug() {
    let code = template_module_importing(r#"(import "env" "tari_debug" (func (param i32 i32)))"#, ABI_EXPORTS);

    let err = validation_error(&code);
    assert!(err.contains("tari_debug"), "unexpected error: {err}");
}

/// Loads `code` as a template and calls its `main`, returning the WASM points the call consumed.
///
/// The harness's template provider is a fixed map, so the module is registered directly rather than
/// published: these tests are about what the engine does with a template while it runs, not about
/// the publishing path.
fn load_and_call(code: Vec<u8>) -> Result<u64, RejectReason> {
    let (mut test, address) = load(code);
    call_main(&mut test, address)
}

fn load(code: Vec<u8>) -> (TemplateTest, TemplateAddress) {
    let address: TemplateAddress = hash_template_code(&code);
    let mut builder = Package::builder();
    builder.add_all_builtin_templates();
    builder
        .add_template_from_code(address, code)
        .expect("template was rejected by the loader");
    let mut test = TemplateTest::from_package(builder.build());
    test.bootstrap_state();
    (test, address)
}

fn call_main(test: &mut TemplateTest, address: TemplateAddress) -> Result<u64, RejectReason> {
    let result = test
        .try_execute(
            Transaction::builder_localnet(Epoch(1))
                .call_function(address, "main", args![])
                .build_and_seal(test.secret_key()),
            vec![],
        )
        .expect("execution failed");

    match result.finalize.result {
        TransactionResult::Accept(_) => Ok(result.wasm_execution_points),
        TransactionResult::Reject(reason) | TransactionResult::AcceptFeeRejectRest(_, reason) => Err(reason),
    }
}

/// A table is immutable once instantiated, so a reused instance never needs its tables restored:
/// `table.grow` is refused when the module is loaded.
#[test]
fn a_table_growing_module_is_refused() {
    let code = template_module(
        r#"
        (table 1 funcref)
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (drop (table.grow 0 (ref.null func) (i32.const 1)))
          (i32.const 20))
        "#,
    );

    let err = WasmModule::load(&code).expect_err("a table-growing module was accepted");
    assert!(err.to_string().contains("modifies a table"), "unexpected error: {err}");
}

/// The value a template returns is bounded like the arguments passed into it. Without a bound the
/// engine decodes, validates and carries whatever a template writes into its linear memory.
#[test]
fn an_oversized_return_value_is_rejected() {
    let payload_len = limits::ENGINE_LIMITS.max_call_size + 1;
    let alloc_len = (payload_len + 4) as u32;
    // The blob sits past the region `tari_alloc` hands out, which holds this call's `CallInfo`.
    let code = template_module(&format!(
        r#"
        (data (i32.const 1048) "{}")
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 1052))
        "#,
        wat_bytes(&alloc_len.to_le_bytes())
    ));

    let reason = load_and_call(code).expect_err("an oversized return value was accepted");
    let RejectReason::ExecutionFailure { code, message } = reason else {
        panic!("expected an execution failure, got {reason:?}");
    };
    assert_eq!(code, ExecutionFailureCode::LimitExceeded);
    assert!(
        message.contains(&limits::ENGINE_LIMITS.max_call_size.to_string()),
        "unexpected error: {message}"
    );
}

/// `tari_alloc` is template code the engine drives, so what it spends is charged to the transaction
/// like the template function's own consumption.
#[test]
fn points_spent_in_tari_alloc_are_charged() {
    let code = template_module(
        r#"
        (func (export "tari_alloc") (param i32) (result i32)
          (local $i i32)
          (local.set $i (i32.const 100000))
          (block $done
            (loop $again
              (br_if $done (i32.eqz (local.get $i)))
              (local.set $i (i32.sub (local.get $i) (i32.const 1)))
              (br $again)))
          (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 20))
        "#,
    );

    let points = load_and_call(code).expect("call failed");
    // The entrypoint itself costs a handful of points, so anything on this scale can only have come
    // from the allocator's loop.
    assert!(points > 100_000, "only {points} points were charged");
}

/// `memory.copy` is one operator whose work is a runtime operand, so its charge must follow the
/// length it is given rather than the flat cost of the instruction.
#[test]
fn memory_copy_points_scale_with_the_bytes_copied() {
    fn points_for_copy_of(len: u32) -> u64 {
        let code = template_module(&format!(
            r#"
            (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
            (func (export "tari_free") (param i32))
            (func (export "Buggy_main") (param i32 i32) (result i32)
              (memory.copy (i32.const 65536) (i32.const 0) (i32.const {len}))
              (i32.const 20))
            "#
        ));
        load_and_call(code).expect("call failed")
    }

    let empty = points_for_copy_of(0);
    let one_page = points_for_copy_of(65_536);

    assert_eq!(
        one_page - empty,
        65_536,
        "a 64 KiB copy cost {one_page} points against {empty} for an empty one"
    );
}

/// A copy small enough to be what a template actually does stays close to the flat cost, so the
/// length-proportional charge does not price ordinary code out of the budget.
#[test]
fn a_small_memory_copy_stays_cheap() {
    let code = template_module(
        r#"
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (memory.copy (i32.const 65536) (i32.const 0) (i32.const 32))
          (i32.const 20))
        "#,
    );

    let points = load_and_call(code).expect("call failed");
    assert!(points < 1_000, "a 32-byte copy cost {points} points");
}

/// The length charge is emitted before the copy runs, so a length no budget can cover fails on the
/// meter rather than on wasmer's bounds check — the meter is what bounds the CPU a transaction may
/// claim, and a bounds trap would mean the copy was attempted first.
#[test]
fn an_unbounded_memory_copy_traps_on_the_meter() {
    let code = template_module(
        r#"
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (memory.copy (i32.const 0) (i32.const 0) (i32.const -1))
          (i32.const 20))
        "#,
    );

    let reason = load_and_call(code).expect_err("an unbounded copy was accepted");
    // The meter must be what stops it. A bounds check would refuse the copy for free, leaving a
    // module able to ask for unbounded work and pay for none of it.
    assert_eq!(
        reason.execution_failure_code(),
        Some(ExecutionFailureCode::LimitExceeded),
        "the copy did not trap on the meter: {reason}"
    );
    assert!(
        !reason.to_string().contains("out of bounds"),
        "the copy did not trap on the meter: {reason}"
    );
}

/// `memory.grow` past what the tunables can grant returns -1 having moved nothing, so the charge is
/// taken on the pages that could actually be granted. Billing the requested delta would price a
/// refusal like a success, and a large enough request would exhaust the meter and trap where the
/// module is entitled to its -1.
#[test]
fn an_impossible_memory_grow_is_charged_only_for_what_could_be_granted() {
    fn points_for_grow_of(pages: i64) -> Result<u64, RejectReason> {
        load_and_call(template_module(&format!(
            r#"
            (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
            (func (export "tari_free") (param i32))
            (func (export "Buggy_main") (param i32 i32) (result i32)
              (if (i32.ne (memory.grow (i32.const {pages})) (i32.const -1))
                (then unreachable))
              (i32.const 20))
            "#
        )))
    }

    // Both are refused by the tunables — the module declares 3 of the 32 pages it may have — so both
    // do the same zero work and must cost the same.
    let just_over = points_for_grow_of(limits::WASM_LIMITS.max_memory_pages as i64).expect("call failed");
    let absurd = points_for_grow_of(1_000_000).expect("call failed");

    assert_eq!(
        absurd, just_over,
        "a 1,000,000-page request cost {absurd} against {just_over} for one just over the cap"
    );
}

/// The charge sequence `BulkMetering` emits is invisible to the static cost function by
/// construction, so the static cost of the operators it instruments has to cover it. Otherwise a
/// module repeating a zero-length copy executes that sequence for free.
#[test]
fn a_zero_length_copy_pays_for_the_charge_sequence() {
    const COPIES: u64 = 100;

    fn points_for_copies(n: u64) -> u64 {
        let body = (0..n)
            .map(|_| "(memory.copy (i32.const 65536) (i32.const 0) (i32.const 0))")
            .collect::<Vec<_>>()
            .join("\n");
        load_and_call(template_module(&format!(
            r#"
            (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
            (func (export "tari_free") (param i32))
            (func (export "Buggy_main") (param i32 i32) (result i32)
              {body}
              (i32.const 20))
            "#
        )))
        .expect("call failed")
    }

    // Three `i32.const` operands at 1 point each accompany every copy.
    const OPERAND_COST: u64 = 3;
    let marginal = (points_for_copies(COPIES) - points_for_copies(0)) / COPIES - OPERAND_COST;

    // The executed sequence is ~12 points; the charge must at least cover it.
    assert!(
        marginal >= 12,
        "a zero-length copy was charged {marginal} points, less than the sequence it runs"
    );
}

/// Element segments are written into the instance's tables at every instantiation, just as data
/// segments are copied into its memory, and the module author chooses how many entries there are.
/// Charging only the flat instantiation cost would let a table-heavy template buy that work for
/// nothing.
#[test]
fn element_segment_entries_are_charged_per_instantiation() {
    use tari_engine_types::limits::{PER_TEMPLATE_ELEMENT_ENTRY, instantiation_points};

    const ENTRIES: u64 = 4096;

    let funcrefs = vec!["0"; ENTRIES as usize].join(" ");
    let code = template_module(&format!(
        r#"
        (table {ENTRIES} {ENTRIES} funcref)
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 20))
        (elem (i32.const 0) func {funcrefs})
        "#
    ));

    let shape = match WasmModule::load(&code).expect("module was rejected") {
        tari_engine::template::LoadedTemplate::Wasm(loaded) => loaded.shape(),
    };

    assert_eq!(shape.element_segment_entries, ENTRIES);
    assert!(
        instantiation_points(&shape) >= ENTRIES * PER_TEMPLATE_ELEMENT_ENTRY,
        "a {ENTRIES}-entry table was not charged for its entries"
    );
}

/// Every segment must be dropped at instantiation, so that `memory.init`, `table.init` and the
/// drop operators can change nothing a reused instance would need restored: a passive segment is
/// refused when the module is loaded.
#[test]
fn passive_segments_are_refused() {
    for segment in [r#"(data "passive bytes")"#, "(elem func 0)"] {
        let code = template_module(&format!(
            r#"
            (table 4 4 funcref)
            {segment}
            (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
            (func (export "tari_free") (param i32))
            (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 20))
            "#
        ));

        let err = WasmModule::load(&code).expect_err("a passive segment was accepted");
        assert!(
            err.to_string().contains("passive"),
            "unexpected error for {segment}: {err}"
        );
    }
}

/// Instantiation re-syncs a fixed-size table in full after each active element segment it writes,
/// empty ones included, so the work grows with segments times table slots while a segment costs a
/// few bytes. One active segment is what a linker emits for a template's function table.
#[test]
fn a_second_active_element_segment_is_refused() {
    let max = limits::WASM_LIMITS.max_element_segments;
    for (table, segment) in [
        ("(table 16384 16384 funcref)", "(elem (i32.const 0) func)"),
        ("(table 1 1 funcref)", "(elem (i32.const 0) func 0)"),
        ("(table 1 funcref)", "(elem (i32.const 0) func 0)"),
    ] {
        let segments = vec![segment; max + 1].join("\n");
        let code = template_module(&format!(
            r#"
            {table}
            {ABI_EXPORTS}
            {segments}
            "#
        ));

        let err = WasmModule::validate_and_load(&code).expect_err("a second active element segment was accepted");
        assert!(
            matches!(
                err,
                tari_engine::template::TemplateLoaderError::WasmModuleError(WasmExecutionError::WasmValidationError(
                    WasmValidationError::TooManyElementSegments { .. }
                ))
            ),
            "unexpected error for {table}: {err}"
        );
    }
}

/// Declarative segments, which `rustc` emits for functions referenced by `ref.func`, stay out of
/// every table, so only the active segment counts toward the limit.
#[test]
fn declarative_element_segments_load_alongside_the_active_one() {
    let declarative = vec!["(elem declare func 0)"; 64].join("\n");
    let code = template_module(&format!(
        r#"
        (table 4 4 funcref)
        {ABI_EXPORTS}
        (elem (i32.const 0) func 0 1)
        {declarative}
        "#
    ));

    let shape = match WasmModule::load(&code).expect("module was rejected") {
        tari_engine::template::LoadedTemplate::Wasm(loaded) => loaded.shape(),
    };
    assert_eq!(shape.element_segment_entries, 2);
}

/// Every element segment is active or declarative, and both are dropped at instantiation, so a
/// `table.init` has nothing to copy: it can only trap or do nothing. A zero-length one still
/// re-syncs the whole table, so it is refused when the module is loaded.
#[test]
fn table_init_is_refused() {
    let code = template_module(
        r#"
        (table 4 4 funcref)
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (table.init 0 0 (i32.const 0) (i32.const 0) (i32.const 0))
          (i32.const 20))
        (elem (i32.const 0) func 0)
        "#,
    );

    let err = WasmModule::load(&code).expect_err("table.init was accepted");
    assert!(err.to_string().contains("TableInit"), "unexpected error: {err}");
}

/// A zero-length active data segment contributes no bytes but is still walked, offset-evaluated and
/// bounds-checked at every instantiation. Pricing data segments by payload alone would make a
/// section full of them free, and nothing caps how many a module declares.
#[test]
fn empty_data_segments_are_charged_per_segment() {
    use tari_engine_types::limits::{PER_TEMPLATE_DATA_SEGMENT, instantiation_points};

    const SEGMENTS: u64 = 64;

    let empties = (0..SEGMENTS)
        .map(|_| r#"(data (i32.const 0) "")"#)
        .collect::<Vec<_>>()
        .join("\n");
    let code = template_module(&format!(
        r#"
        {empties}
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 20))
        "#
    ));

    let shape = match WasmModule::load(&code).expect("module was rejected") {
        tari_engine::template::LoadedTemplate::Wasm(loaded) => loaded.shape(),
    };

    // `template_module` carries one active segment of its own.
    assert_eq!(shape.data_segment_count, SEGMENTS + 1);
    assert!(
        instantiation_points(&shape) >= SEGMENTS * PER_TEMPLATE_DATA_SEGMENT,
        "{SEGMENTS} empty segments were not charged for"
    );
}

/// Tables are allocated and zeroed at every instantiation whether or not an element segment writes
/// to them, and a module claims that storage in a handful of bytes.
#[test]
fn declared_table_capacity_is_charged_without_any_element_segment() {
    use tari_engine_types::limits::{PER_TEMPLATE_TABLE_SLOT, instantiation_points};

    const SLOTS: u64 = 4096;

    let code = template_module(&format!(
        r#"
        (table {SLOTS} {SLOTS} funcref)
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32) (i32.const 20))
        "#
    ));

    let shape = match WasmModule::load(&code).expect("module was rejected") {
        tari_engine::template::LoadedTemplate::Wasm(loaded) => loaded.shape(),
    };

    assert_eq!(shape.declared_table_slots, SLOTS);
    assert_eq!(shape.element_segment_entries, 0);
    assert!(
        instantiation_points(&shape) >= SLOTS * PER_TEMPLATE_TABLE_SLOT,
        "a {SLOTS}-slot table was not charged for"
    );
}

/// What the engine wrote to the validator's log while one call ran.
#[derive(Debug, Clone, Copy, Default)]
struct Logged {
    /// Records at the levels a validator writes out by default.
    records: usize,
    bytes: usize,
    /// Bytes of debug records under [`TEMPLATE_LOG_TARGET`], which the shipped validator log config
    /// enables.
    template_debug_bytes: usize,
}

thread_local! {
    static LOGGED: Cell<Logged> = const {
        Cell::new(Logged {
            records: 0,
            bytes: 0,
            template_debug_bytes: 0,
        })
    };
}

/// Log target of what the engine logs on a template's behalf.
const TEMPLATE_LOG_TARGET: &str = "tari::ootle::wasm";

/// Counts records at the levels a validator logs by default, and debug records under
/// [`TEMPLATE_LOG_TARGET`]. The engine runs a call on the thread that submits it, so a thread-local
/// tally sees only the test's own call.
struct CountingLogger;

impl log::Log for CountingLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info ||
            (metadata.target() == TEMPLATE_LOG_TARGET && metadata.level() <= log::Level::Debug)
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let bytes = record.args().to_string().len();
        LOGGED.with(|logged| {
            let mut tally = logged.get();
            if record.level() <= log::Level::Info {
                tally.records += 1;
                tally.bytes += bytes;
            } else {
                tally.template_debug_bytes += bytes;
            }
            logged.set(tally);
        });
    }

    fn flush(&self) {}
}

/// Loads `code` and calls its `main`, tallying what the call alone logs.
fn call_logged(code: Vec<u8>) -> (Result<u64, RejectReason>, Logged) {
    static LOGGER: CountingLogger = CountingLogger;
    // Each test installs the same logger; only the first install in a process takes.
    let _ignore = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Debug);

    let (mut test, address) = load(code);
    LOGGED.with(|logged| logged.set(Logged::default()));
    let result = call_main(&mut test, address);
    (result, LOGGED.with(Cell::get))
}

/// Offset and length of an all-zero, valid UTF-8 run in [`template_module`]'s memory, larger than
/// any panic message the engine keeps.
const OVERSIZED_PANIC: (u32, u32) = (65536, 131072);

const ON_PANIC_IMPORT: &str = r#"(import "env" "on_panic" (func $on_panic (param i32 i32 i32 i32)))"#;

/// `on_panic` is a host call rather than a trap, so a template is free to make it any number of
/// times. Only the first report of an invocation is kept, and only it is logged.
#[test]
fn repeated_panic_reports_keep_the_first_and_are_not_logged() {
    let (offset, len) = OVERSIZED_PANIC;
    let code = template_module_importing(
        ON_PANIC_IMPORT,
        &format!(
            r#"
        (data (i32.const 64) "first")
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (local $i i32)
          (call $on_panic (i32.const 64) (i32.const 5) (i32.const 1) (i32.const 1))
          (local.set $i (i32.const 200))
          (loop $again
            (call $on_panic (i32.const {offset}) (i32.const {len}) (i32.const 2) (i32.const 1))
            (local.set $i (i32.sub (local.get $i) (i32.const 1)))
            (br_if $again (local.get $i)))
          unreachable)
        "#
        ),
    );

    let (result, logged) = call_logged(code);
    let reason = result.expect_err("a trapping call was accepted");
    let RejectReason::ExecutionFailure { message, .. } = reason else {
        panic!("expected an execution failure, got {reason:?}");
    };
    assert!(
        message.contains("first"),
        "the first panic was not kept: {message:.200}"
    );
    assert!(
        message.len() < 1024,
        "a later panic replaced the first: {} bytes",
        message.len()
    );
    assert!(
        logged.bytes < 4096,
        "{} bytes logged across {} records",
        logged.bytes,
        logged.records
    );
    assert!(
        logged.template_debug_bytes < 1024,
        "{} bytes of panics logged",
        logged.template_debug_bytes
    );
}

/// A panic message is truncated before the engine reads it, so an oversized one never reaches the
/// transaction result or the log at full size.
#[test]
fn an_oversized_panic_message_is_truncated() {
    let (offset, len) = OVERSIZED_PANIC;
    let code = template_module_importing(
        ON_PANIC_IMPORT,
        &format!(
            r#"
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (call $on_panic (i32.const {offset}) (i32.const {len}) (i32.const 1) (i32.const 1))
          unreachable)
        "#
        ),
    );

    let (result, logged) = call_logged(code);
    let reason = result.expect_err("a trapping call was accepted");
    let RejectReason::ExecutionFailure { message, .. } = reason else {
        panic!("expected an execution failure, got {reason:?}");
    };
    let limit = limits::ENGINE_LIMITS.max_panic_message_size;
    assert!(
        message.len() <= limit + 1024,
        "a {} byte panic message was kept",
        message.len()
    );
    assert!(
        logged.bytes <= 2 * limit,
        "{} bytes logged across {} records",
        logged.bytes,
        logged.records
    );
    assert!(
        logged.template_debug_bytes > 0 && logged.template_debug_bytes <= limit + 1024,
        "{} bytes of the panic logged",
        logged.template_debug_bytes
    );
}

/// A dispatcher's decode failure is reported with a short marker that the engine expands with the argument's ABI type.
/// The expansion is held to the same bound as a panic message the template writes out in full.
#[test]
fn a_decode_failure_expands_within_the_panic_message_limit() {
    // Within every admission limit, and still rendering to far more than a panic message may carry.
    let arg_type = Type::Tuple(vec![Type::Tuple(vec![other(256); 7]); 31]);
    let marker = b"\x01A0: x";
    let code = template_module_defining(
        &template_def_with(arg_type, Type::Unit),
        ON_PANIC_IMPORT,
        &format!(
            r#"
        (data (i32.const 4096) "{}")
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (call $on_panic (i32.const 4096) (i32.const {}) (i32.const 1) (i32.const 1))
          unreachable)
        "#,
            wat_bytes(marker),
            marker.len()
        ),
    );

    let (mut test, address) = load(code);
    let result = test
        .try_execute(
            Transaction::builder_localnet(Epoch(1))
                .call_function(address, "main", args![0u8])
                .build_and_seal(test.secret_key()),
            vec![],
        )
        .expect("execution failed");
    let reason = match result.finalize.result {
        TransactionResult::Reject(reason) | TransactionResult::AcceptFeeRejectRest(_, reason) => reason,
        TransactionResult::Accept(_) => panic!("a trapping call was accepted"),
    };
    let RejectReason::ExecutionFailure { message, .. } = reason else {
        panic!("expected an execution failure, got {reason:?}");
    };
    assert!(
        message.contains("failed to decode tuple argument at position 0"),
        "the marker was not expanded: {message:.200}"
    );
    let limit = limits::ENGINE_LIMITS.max_panic_message_size;
    assert!(
        message.len() <= limit + 1024,
        "a {}-byte panic marker expanded to a {}-byte reject reason",
        marker.len(),
        message.len()
    );
}

/// Every ABI type a template declares, at every depth, is held to the limits its outermost level is.
#[test]
fn rejects_an_abi_type_past_the_limits_at_any_depth() {
    let max_width = limits::WASM_LIMITS.max_function_arguments;
    let max_name = limits::WASM_LIMITS.max_function_name_length;
    let max_depth = limits::WASM_LIMITS.max_abi_type_depth;
    let max_nodes = limits::WASM_LIMITS.max_abi_type_nodes;

    let nested = |mut ty: Type, levels: usize| {
        for _ in 0..levels {
            ty = Type::Vec(Box::new(ty));
        }
        ty
    };
    let past_the_node_limit = Type::Tuple(vec![Type::Tuple(vec![Type::U8; max_width]); max_nodes / max_width + 1]);

    let cases = [
        ("a nested name", nested(other(max_name + 1), 1), Type::Unit),
        (
            "a nested tuple",
            Type::Option(Box::new(Type::Tuple(vec![Type::U8; max_width + 1]))),
            Type::Unit,
        ),
        ("a deep type", nested(Type::U8, max_depth), Type::Unit),
        ("a type of many parts", past_the_node_limit, Type::Unit),
        ("an output name", Type::U8, other(max_name + 1)),
        ("a nested output", Type::U8, nested(other(max_name + 1), 2)),
    ];
    for (case, arg_type, output) in cases {
        let code = template_module_defining(&template_def_with(arg_type, output), "", ABI_EXPORTS);
        let error = WasmModule::validate_and_load(&code)
            .err()
            .unwrap_or_else(|| panic!("{case} past the limits was admitted"))
            .to_string();
        // The error names the function, and none of the type, which is the template's to size.
        assert!(error.contains("main"), "{case}: {error}");
        assert!(error.len() < 512, "{case}: a {}-byte error", error.len());
    }

    let at_the_limits = Type::Tuple(vec![nested(other(max_name), max_depth - 2); 2]);
    let code = template_module_defining(&template_def_with(at_the_limits, other(max_name)), "", ABI_EXPORTS);
    WasmModule::validate_and_load(&code).expect("a type at the limits was rejected");
}

/// A panic report is logged only once the trap it announces ends the call, so a template that
/// reports a panic and then returns normally writes nothing to the log.
#[test]
fn a_panic_report_the_call_survives_is_not_logged() {
    let (offset, len) = OVERSIZED_PANIC;
    let code = template_module_importing(
        ON_PANIC_IMPORT,
        &format!(
            r#"
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (call $on_panic (i32.const {offset}) (i32.const {len}) (i32.const 1) (i32.const 1))
          (i32.const 20))
        "#
        ),
    );

    let (result, logged) = call_logged(code);
    result.expect("a call that returned normally was rejected");
    assert_eq!(logged.template_debug_bytes, 0, "a panic the call survived was logged");
}

const TARI_ENGINE_IMPORT: &str = r#"(import "env" "tari_engine" (func $tari_engine (param i32 i32 i32) (result i32)))"#;

/// A template that ignores the null a failed engine call returns can go on making calls that fail.
/// Any one of them fails the transaction, and only the first is logged.
#[test]
fn repeated_failed_engine_calls_are_logged_once() {
    let code = template_module_importing(
        TARI_ENGINE_IMPORT,
        r#"
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (local $i i32)
          (local.set $i (i32.const 200))
          (loop $again
            (drop (call $tari_engine (i32.const 0x7fff) (i32.const 0) (i32.const 0)))
            (local.set $i (i32.sub (local.get $i) (i32.const 1)))
            (br_if $again (local.get $i)))
          (i32.const 20))
        "#,
    );

    let (result, logged) = call_logged(code);
    result.expect_err("a call whose engine calls failed was accepted");
    assert!(logged.records < 10, "{} records logged", logged.records);
}

/// A template log entry is echoed to the validator's log only once the engine has retained it, so
/// entries refused for their size or number are not written out either.
#[test]
fn refused_template_log_entries_are_not_logged() {
    use tari_template_lib::{args::EmitLogArg, types::LogLevel};

    let arg = tari_bor::encode(&EmitLogArg {
        message: "x".repeat(2 * limits::ENGINE_LIMITS.max_log_size_bytes),
        level: LogLevel::Error,
    })
    .unwrap();
    let arg_len = arg.len();
    let code = template_module_importing(
        TARI_ENGINE_IMPORT,
        &format!(
            r#"
        (data (i32.const 65536) "{}")
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (local $i i32)
          (local.set $i (i32.const 200))
          (loop $again
            (drop (call $tari_engine (i32.const 0) (i32.const 65536) (i32.const {arg_len})))
            (local.set $i (i32.sub (local.get $i) (i32.const 1)))
            (br_if $again (local.get $i)))
          (i32.const 20))
        "#,
            wat_bytes(&arg)
        ),
    );

    let (result, logged) = call_logged(code);
    result.expect_err("a call whose log entries were refused was accepted");
    assert!(
        logged.bytes < 4096,
        "{} bytes logged across {} records",
        logged.bytes,
        logged.records
    );
}

/// Once an engine call has failed, the invocation is lost, so the engine dispatches nothing the
/// template calls after it: valid log entries emitted after a refused one are neither retained nor
/// echoed, and the first failure stays the reject reason.
#[test]
fn no_engine_call_is_dispatched_after_one_has_failed() {
    use tari_template_lib::{args::EmitLogArg, types::LogLevel};

    let encode = |message: String| {
        tari_bor::encode(&EmitLogArg {
            message,
            level: LogLevel::Error,
        })
        .unwrap()
    };
    let oversized = encode("x".repeat(limits::ENGINE_LIMITS.max_log_size_bytes + 1));
    let valid = encode("after the refusal".to_string());
    let (oversized_len, valid_len) = (oversized.len(), valid.len());
    let code = template_module_importing(
        TARI_ENGINE_IMPORT,
        &format!(
            r#"
        (data (i32.const 4096) "{}")
        (data (i32.const 65536) "{}")
        (func (export "tari_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (local $i i32)
          (drop (call $tari_engine (i32.const 0) (i32.const 65536) (i32.const {oversized_len})))
          (local.set $i (i32.const 200))
          (loop $again
            (drop (call $tari_engine (i32.const 0) (i32.const 4096) (i32.const {valid_len})))
            (local.set $i (i32.sub (local.get $i) (i32.const 1)))
            (br_if $again (local.get $i)))
          (i32.const 20))
        "#,
            wat_bytes(&valid),
            wat_bytes(&oversized)
        ),
    );

    let (result, logged) = call_logged(code);
    let reason = result.expect_err("a call whose first log entry was refused was accepted");
    assert!(
        reason.to_string().contains("Log entry of"),
        "the reject reason is not the first failure: {reason}"
    );
    assert!(logged.records < 10, "{} records logged", logged.records);
}

/// An engine call that fails while the engine is still handling another — here, one the template's
/// `tari_alloc` makes as the engine stages a response — is the cause of that call failing, so it
/// stays the reject reason.
#[test]
fn a_failure_while_staging_a_response_stays_the_reject_reason() {
    use tari_template_lib::{args::EmitLogArg, types::LogLevel};

    let arg = tari_bor::encode(&EmitLogArg {
        message: "staged".to_string(),
        level: LogLevel::Info,
    })
    .unwrap();
    let arg_len = arg.len();
    let code = template_module_importing(
        TARI_ENGINE_IMPORT,
        &format!(
            r#"
        (global $in_main (mut i32) (i32.const 0))
        (data (i32.const 4096) "{}")
        (func (export "tari_alloc") (param i32) (result i32)
          (if (result i32) (global.get $in_main)
            (then
              (drop (call $tari_engine (i32.const 0x7fff) (i32.const 0) (i32.const 0)))
              (i32.const 0))
            (else (i32.const 1024))))
        (func (export "tari_free") (param i32))
        (func (export "Buggy_main") (param i32 i32) (result i32)
          (global.set $in_main (i32.const 1))
          (drop (call $tari_engine (i32.const 0) (i32.const 4096) (i32.const {arg_len})))
          (global.set $in_main (i32.const 0))
          (i32.const 20))
        "#,
            wat_bytes(&arg)
        ),
    );

    let (result, _) = call_logged(code);
    let reason = result.expect_err("a call whose response could not be staged was accepted");
    assert!(
        reason.to_string().contains("Invalid engine op"),
        "the reject reason is not the first failure: {reason}"
    );
}

#[test]
fn rejects_duplicate_function_names_and_colliding_function_idents() {
    use tari_template_abi::{Receiver, func_hasher::hash_function_name};

    let expected_ident = hash_function_name("admin_90260");
    assert_eq!(expected_ident, hash_function_name("public_13865"));

    let duplicate_def = TemplateDef::V2(TemplateDefV2 {
        template_name: "Buggy".to_string(),
        abi_version: 0,
        functions: vec![
            FunctionDef {
                name: "transfer".to_string(),
                kind: FunctionKind::Method(Receiver::RefMut),
                arguments: vec![],
                output: Type::Unit,
            },
            FunctionDef {
                name: "transfer".to_string(),
                kind: FunctionKind::Function,
                arguments: vec![],
                output: Type::Unit,
            },
        ],
    })
    .encode_for_wasm_embedding()
    .unwrap();

    let duplicate_code = template_module_defining(&duplicate_def, "", ABI_EXPORTS);
    let err =
        WasmModule::validate_and_load(&duplicate_code).expect_err("module with duplicate function names was accepted");
    assert!(
        matches!(
            &err,
            tari_engine::template::TemplateLoaderError::WasmModuleError(WasmExecutionError::WasmValidationError(
                WasmValidationError::DuplicateFunctionName { name }
            )) if name == "transfer"
        ),
        "unexpected error: {err:?}"
    );

    let colliding_def = TemplateDef::V2(TemplateDefV2 {
        template_name: "Buggy".to_string(),
        abi_version: 0,
        functions: vec![
            FunctionDef {
                name: "admin_90260".to_string(),
                kind: FunctionKind::Method(Receiver::RefMut),
                arguments: vec![],
                output: Type::Unit,
            },
            FunctionDef {
                name: "public_13865".to_string(),
                kind: FunctionKind::Method(Receiver::Ref),
                arguments: vec![],
                output: Type::Unit,
            },
        ],
    })
    .encode_for_wasm_embedding()
    .unwrap();

    let colliding_code = template_module_defining(&colliding_def, "", ABI_EXPORTS);
    let err = WasmModule::validate_and_load(&colliding_code)
        .expect_err("module with colliding function identifiers was accepted");
    assert!(
        matches!(
            &err,
            tari_engine::template::TemplateLoaderError::WasmModuleError(WasmExecutionError::WasmValidationError(
                WasmValidationError::FunctionIdentCollision { first, second, ident }
            )) if first == "admin_90260" && second == "public_13865" && *ident == expected_ident
        ),
        "unexpected error: {err:?}"
    );
}

/// A stored template passed the publish admission rules in force when it was published, and loads on those terms: a
/// rule added later refuses new templates while a published one that breaks it keeps loading.
#[test]
fn a_stored_template_loads_without_the_publish_admission_rules() {
    let duplicate_def = TemplateDef::V2(TemplateDefV2 {
        template_name: "Buggy".to_string(),
        abi_version: 0,
        functions: vec![
            FunctionDef {
                name: "transfer".to_string(),
                kind: FunctionKind::Function,
                arguments: vec![],
                output: Type::Unit,
            },
            FunctionDef {
                name: "transfer".to_string(),
                kind: FunctionKind::Function,
                arguments: vec![],
                output: Type::Unit,
            },
        ],
    })
    .encode_for_wasm_embedding()
    .unwrap();
    let segments = ["(elem (i32.const 0) func)"; limits::WASM_LIMITS.max_element_segments + 1].join("\n");
    let exports = format!(
        r#"
        (table 1 1 funcref)
        {ABI_EXPORTS}
        (func (export "unexpected"))
        {segments}
        "#
    );
    // Breaks a `TemplateDef` rule, an export rule and a structural limit at once.
    let code = template_module_defining(&duplicate_def, "", &exports);

    WasmModule::validate_and_load(&code).expect_err("publish admitted a module that breaks its rules");
    let loaded = WasmModule::load(&code).expect("a stored template was refused at load");
    assert_eq!(loaded.template_name(), "Buggy");
}
