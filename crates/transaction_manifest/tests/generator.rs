//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::collections::HashMap;

use tari_engine_types::substate::SubstateId;
use tari_ootle_template_metadata::MetadataHashWriter;
use tari_ootle_transaction::{
    Blob,
    ComponentReference,
    Instruction,
    args::{InstructionArg, WorkspaceOffsetId},
    call_args,
};
use tari_template_lib_types::{
    ComponentAddress,
    ObjectKey,
    ResourceAddress,
    TemplateAddress,
    TemplateMetadataHash,
    access_rules::{AccessRule, ComponentAccessRules},
    crypto::RistrettoPublicKeyBytes,
    rule,
};
use tari_transaction_manifest::{ManifestInstructions, ManifestValue, parse_manifest};

fn sample_template(seed: u8) -> TemplateAddress {
    TemplateAddress::from_array([seed; ObjectKey::LENGTH])
}

fn sample_component(seed: u8) -> ComponentAddress {
    ComponentAddress::from_array([seed; ObjectKey::LENGTH])
}

fn sample_resource(seed: u8) -> ResourceAddress {
    ResourceAddress::from_array([seed; ObjectKey::LENGTH])
}

#[test]
fn publish_template_accepts_0x_prefixed_metadata_hash() {
    let mut writer = MetadataHashWriter::new();
    std::io::Write::write_all(&mut writer, b"template-metadata-cbor").unwrap();
    let hash = writer.finalize();
    let expected_hash: TemplateMetadataHash = hash.clone().into();
    let hex_plain = hash.to_hex();

    for prefix in ["", "0x", "0X"] {
        let manifest = format!(
            r#"
            fn main() {{
                publish_template!(wasm, metadata = "{prefix}{hex_plain}");
            }}
        "#
        );
        let blobs = HashMap::from([("wasm".to_string(), Blob::from(vec![0x00, 0x61, 0x73, 0x6d]))]);
        let ManifestInstructions {
            instructions,
            blobs: out_blobs,
            ..
        } = parse_manifest(&manifest, HashMap::new(), Default::default(), blobs)
            .unwrap_or_else(|e| panic!("expected prefix '{prefix}' to succeed, got: {e}"));

        assert_eq!(out_blobs.len(), 1);
        assert_eq!(instructions, vec![Instruction::PublishTemplate {
            binary: 0,
            metadata_hash: Some(expected_hash.clone()),
        }]);
    }
}

#[test]
fn publish_template_rejects_unaliased_global_input_variable() {
    let comp = sample_component(0x11);
    let globals = HashMap::from([("target".to_string(), SubstateId::Component(comp).into())]);
    let blobs = HashMap::from([("target".to_string(), Blob::from(vec![1u8, 2, 3]))]);

    // Without blobs["target"], an unaliased global must still report InvalidVariableType rather than BlobNotProvided.
    let err_no_blob = parse_manifest(
        "fn main() { publish_template!(target); }",
        globals.clone(),
        Default::default(),
        HashMap::new(),
    )
    .err()
    .expect("unaliased global in publish_template! must fail");
    assert!(
        err_no_blob.to_string().contains("Invalid variable type"),
        "expected InvalidVariableType, got: {err_no_blob}"
    );

    // Even when a blob happens to share the name, bare `target` resolves to the global input (matching `let target =
    // var!["target"]`), not the blob.
    let err_with_blob = parse_manifest(
        "fn main() { publish_template!(target); }",
        globals,
        Default::default(),
        blobs,
    )
    .err()
    .expect("unaliased global in publish_template! must not silently publish a same-named blob");
    assert!(
        err_with_blob.to_string().contains("Invalid variable type"),
        "expected InvalidVariableType, got: {err_with_blob}"
    );
}

#[test]
fn direct_account_constructor_call_is_rejected_at_manifest_compile_time() {
    let err = parse_manifest(
        "fn main() { let acc = Account::create(); }",
        HashMap::new(),
        Default::default(),
        Default::default(),
    )
    .err()
    .expect("direct Account::create() call must be rejected");
    let msg = err.to_string();
    assert!(
        msg.contains("Account::create") && msg.contains("create_account!"),
        "unexpected error: {msg}"
    );

    // Importing the builtin account template address under another alias must also reject `create`.
    let account_hex = "00".repeat(32);
    let aliased = format!(
        r#"
        use template_{account_hex} as CustomAccount;
        fn main() {{
            CustomAccount::create();
        }}
    "#
    );
    let err = parse_manifest(&aliased, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("aliased Account::create() call must be rejected");
    assert!(err.to_string().contains("create_account!"), "unexpected error: {err}");
}

#[test]
fn raw_identifiers_unraw_across_globals_blobs_templates_and_calls() {
    let tpl_addr = sample_template(0x22);
    let comp_addr = sample_component(0x33);
    let badge_addr = sample_resource(0x44);
    let pk_bytes = [0x55u8; 32];

    let templates = HashMap::from([("type".to_string(), tpl_addr)]);
    let globals = HashMap::from([
        ("match".to_string(), SubstateId::Component(comp_addr).into()),
        ("in".to_string(), SubstateId::Resource(badge_addr).into()),
        (
            "ref".to_string(),
            ManifestValue::Value(tari_bor::Value::Bytes(pk_bytes.to_vec())),
        ),
    ]);
    let blobs = HashMap::from([("loop".to_string(), Blob::from(vec![7u8, 8, 9]))]);

    let manifest = r#"
        use r#type;

        fn r#while() {
            r#type::r#default(r#in, [r#in], address!(r#in), blob!(r#loop));
        }

        fn main() {
            r#while();
            let r#box = r#match.r#default();
            create_account!(r#ref, bucket = r#box);
            set_access_rules!(r#match, default = deny_all, r#default = resource(r#in));
            publish_template!(r#loop);
        }
    "#;

    let ManifestInstructions {
        instructions,
        blobs: out_blobs,
        ..
    } = parse_manifest(manifest, globals, templates, blobs).unwrap();

    assert_eq!(out_blobs.len(), 1);
    assert_eq!(out_blobs.get(0).unwrap().as_bytes(), &[7u8, 8, 9]);

    assert_eq!(instructions[0], Instruction::CallFunction {
        address: tpl_addr,
        function: "default".try_into().unwrap(),
        args: vec![
            call_args![badge_addr][0].clone(),
            InstructionArg::literal(tari_bor::Value::Array(vec![tari_bor::to_value(&badge_addr).unwrap()])).unwrap(),
            call_args![badge_addr][0].clone(),
            InstructionArg::Blob(0),
        ],
    });
    assert_eq!(instructions[1], Instruction::CallMethod {
        call: ComponentReference::Address(comp_addr),
        method: "default".try_into().unwrap(),
        args: vec![],
    });
    assert_eq!(instructions[2], Instruction::PutLastInstructionOutputOnWorkspace {
        key: 0,
    });
    assert_eq!(instructions[3], Instruction::CreateAccount {
        owner_public_key: RistrettoPublicKeyBytes::from(pk_bytes),
        owner_rule: None,
        access_rules: None,
        bucket_workspace_id: Some(WorkspaceOffsetId::new(0)),
    });
    assert_eq!(instructions[4], Instruction::SetComponentAccessRules {
        component: ComponentReference::Address(comp_addr),
        access_rules: ComponentAccessRules::new()
            .default(AccessRule::DenyAll)
            .add_method_rule("default", rule!(resource(badge_addr))),
    });
    assert_eq!(instructions[5], Instruction::PublishTemplate {
        binary: 0,
        metadata_hash: None,
    });
}

#[test]
fn raw_identifier_cannot_redefine_imported_template_or_duplicate_tuple_binding() {
    let other_hex = "ab".repeat(32);

    // `r#Account` refers to the pre-imported `Account` alias and must not redefine it to another template.
    let redefine_account = format!(
        r#"
        use template_{other_hex} as r#Account;
        fn main() {{}}
    "#
    );
    let err = parse_manifest(
        &redefine_account,
        HashMap::new(),
        Default::default(),
        Default::default(),
    )
    .err()
    .expect("redefining Account via r#Account must fail");
    assert!(
        err.to_string().contains("Account"),
        "expected Account alias redefinition error, got: {err}"
    );

    // `let (a, r#a) = ...` binds the same identifier twice in one pattern.
    let dup_tuple = format!(
        r#"
        use template_{other_hex} as Counter;
        fn main() {{
            let (a, r#a) = Counter::split();
        }}
    "#
    );
    let err = parse_manifest(&dup_tuple, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("duplicate raw/unraw tuple binding must fail");
    assert!(
        err.to_string().contains("bound more than once"),
        "expected duplicate tuple binding error, got: {err}"
    );

    // `fn helper()` and `fn r#helper()` define the same helper function name.
    let dup_helper = r#"
        fn helper() {}
        fn r#helper() {}
        fn main() {}
    "#;
    let err = parse_manifest(dup_helper, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("duplicate raw/unraw helper function must fail");
    assert!(
        err.to_string().contains("duplicate function `helper`"),
        "expected duplicate helper error, got: {err}"
    );
}
