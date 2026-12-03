//   Copyright 2022. The Tari Project
//
//   Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//   following conditions are met:
//
//   1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//   disclaimer.
//
//   2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//   following disclaimer in the documentation and/or other materials provided with the distribution.
//
//   3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//   products derived from this software without specific prior written permission.
//
//   THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//   INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//   DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//   SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//   SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//   WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//   USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use std::{collections::HashMap, fs, str::FromStr};

use tari_bor::cbor;
use tari_engine_types::substate::SubstateId;
use tari_ootle_transaction::{
    AllocatableAddressType,
    ComponentReference,
    Instruction,
    args::{InstructionArg, WorkspaceOffsetId},
    call_arg,
    call_args,
};
use tari_template_lib_types::{
    Amount,
    ComponentAddress,
    ObjectKey,
    ResourceAddress,
    TemplateAddress,
    constants::TARI_TOKEN,
    crypto::RistrettoPublicKeyBytes,
    hex::bytes_from_hex,
};
use tari_transaction_manifest::{ManifestInstructions, ManifestValue, parse_manifest};

#[test]
#[allow(clippy::too_many_lines)]
fn manifest_smoke_test() {
    let input = fs::read_to_string("tests/examples/picture_seller.rs").unwrap();
    let account_component = ComponentAddress::new([0u8; ObjectKey::LENGTH].into());
    let test_faucet_component = ComponentAddress::new([2u8; ObjectKey::LENGTH].into());
    let picture_seller_template =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    let globals = HashMap::from([
        ("account".to_string(), SubstateId::Component(account_component).into()),
        (
            "test_faucet".to_string(),
            SubstateId::Component(test_faucet_component).into(),
        ),
    ]);
    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(&input, globals, Default::default(), Default::default()).unwrap();

    let expected = vec![
        Instruction::CallFunction {
            address: picture_seller_template,
            function: "new".try_into().unwrap(),
            args: call_args![1_000u64],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
        Instruction::CallMethod {
            call: test_faucet_component.into(),
            method: "take_free_coins".try_into().unwrap(),
            args: call_args![1000],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 1 },
        Instruction::CallMethod {
            call: account_component.into(),
            method: "deposit".try_into().unwrap(),
            args: call_args![Workspace(1)],
        },
        Instruction::CallMethod {
            call: account_component.into(),
            method: "set_public_key".try_into().unwrap(),
            args: call_args![
                RistrettoPublicKeyBytes::from_hex("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
                    .unwrap(),
                ComponentAddress::from_str(
                    "component_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                )
                .unwrap(),
                cbor!({"some" => {"data" => [1, 2, 3]}})
            ],
        },
        Instruction::CallMethod {
            call: account_component.into(),
            method: "withdraw".try_into().unwrap(),
            args: call_args![TARI_TOKEN, 1_000],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 2 },
        Instruction::CallMethod {
            call: ComponentReference::Workspace(0),
            method: "buy".try_into().unwrap(),
            args: call_args![Workspace(2)],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 3 },
        Instruction::CallMethod {
            call: account_component.into(),
            method: "deposit".try_into().unwrap(),
            args: call_args![Workspace(3)],
        },
    ];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn workspace_component_reference() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let comp = MyTemplate::new();
            let result = comp.do_something();
        }
    "#;

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let expected = vec![
        Instruction::CallFunction {
            address: template_addr,
            function: "new".try_into().unwrap(),
            args: call_args![],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
        Instruction::CallMethod {
            call: ComponentReference::Workspace(0),
            method: "do_something".try_into().unwrap(),
            args: call_args![],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 1 },
    ];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn allocate_address_macros() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let component_addr = new_component_addr!();
            let resx_addr = new_resource_addr!();
            let comp = MyTemplate::with_address(component_addr, resx_addr);
        }
    "#;

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let expected = vec![
        Instruction::AllocateAddress {
            allocatable_type: AllocatableAddressType::Component,
            workspace_id: 0,
        },
        Instruction::AllocateAddress {
            allocatable_type: AllocatableAddressType::Resource,
            workspace_id: 1,
        },
        Instruction::CallFunction {
            address: template_addr,
            function: "with_address".try_into().unwrap(),
            args: call_args![Workspace(0), Workspace(1)],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 2 },
    ];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn local_function_inlining() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn setup() {
            let comp = MyTemplate::new();
            let result = comp.do_something();
        }

        fn main() {
            setup();
            MyTemplate::final_step();
        }
    "#;

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    // setup() should be inlined: its instructions appear first, then final_step()
    let expected = vec![
        // From setup():
        Instruction::CallFunction {
            address: template_addr,
            function: "new".try_into().unwrap(),
            args: call_args![],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
        Instruction::CallMethod {
            call: ComponentReference::Workspace(0),
            method: "do_something".try_into().unwrap(),
            args: call_args![],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 1 },
        // From main() after setup():
        Instruction::CallFunction {
            address: template_addr,
            function: "final_step".try_into().unwrap(),
            args: call_args![],
        },
    ];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn recursive_function_exceeds_call_depth() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn recurse() {
            recurse();
        }

        fn main() {
            recurse();
        }
    "#;

    let result = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default());
    let err = match result {
        Ok(_) => panic!("Expected MaxCallDepthExceeded error, but got Ok"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("Maximum call depth"),
        "Expected MaxCallDepthExceeded error, got: {err}"
    );
}

#[test]
fn exponential_function_expansion_is_capped() {
    // Depth stays under the call-depth limit; the fan-out is what grows.
    let mut manifest = String::from(
        r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn leaf() {
            let comp = MyTemplate::new();
        }
    "#,
    );
    let mut prev = "leaf".to_string();
    for i in 0..14 {
        let name = format!("f{i}");
        manifest.push_str(&format!(
            "fn {name}() {{ {prev}(); {prev}(); {prev}(); {prev}(); }}
"
        ));
        prev = name;
    }
    manifest.push_str(&format!(
        "fn main() {{ {prev}(); }}
"
    ));

    let result = parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default());
    let err = match result {
        Ok(_) => panic!("Expected TooManyInstructions error, but got Ok"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("expands to more than"),
        "Expected TooManyInstructions error, got: {err}"
    );
}

#[test]
fn exponential_expansion_of_empty_bodies_is_capped() {
    let mut manifest = String::from("fn leaf() {}\n");
    let mut prev = "leaf".to_string();
    for i in 0..14 {
        let name = format!("f{i}");
        let calls = format!("{prev}(); ").repeat(8);
        manifest.push_str(&format!("fn {name}() {{ {calls} }}\n"));
        prev = name;
    }
    manifest.push_str(&format!("fn main() {{ {prev}(); }}\n"));

    let err = parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("Expected TooManyInstructions error, but got Ok");
    assert!(
        err.to_string().contains("expands to more than"),
        "Expected TooManyInstructions error, got: {err}"
    );
}

#[test]
fn create_account_simple() {
    let manifest = r#"
        fn main() {
            let owner_pk = var!["owner_pk"];
            let account = create_account!(owner_pk);
        }
    "#;

    let pk_bytes = [42u8; 32];
    let globals = HashMap::from([(
        "owner_pk".to_string(),
        ManifestValue::Value(tari_bor::Value::Bytes(pk_bytes.to_vec())),
    )]);

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();

    let expected = vec![
        Instruction::CreateAccount {
            owner_public_key: RistrettoPublicKeyBytes::from(pk_bytes),
            owner_rule: None,
            access_rules: None,
            bucket_workspace_id: None,
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
    ];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn create_account_with_bucket() {
    let manifest = r#"
        fn main() {
            let owner_pk = var!["owner_pk"];
            let source = var!["source"];
            let bucket = source.withdraw(TARI, 10);
            let account = create_account!(owner_pk, bucket = bucket);
        }
    "#;

    let pk_bytes = [42u8; 32];
    let source_component = ComponentAddress::new([1u8; ObjectKey::LENGTH].into());
    let globals = HashMap::from([
        (
            "owner_pk".to_string(),
            ManifestValue::Value(tari_bor::Value::Bytes(pk_bytes.to_vec())),
        ),
        ("source".to_string(), SubstateId::Component(source_component).into()),
    ]);

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();

    let expected = vec![
        Instruction::CallMethod {
            call: source_component.into(),
            method: "withdraw".try_into().unwrap(),
            args: call_args![TARI_TOKEN, 10],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
        Instruction::CreateAccount {
            owner_public_key: RistrettoPublicKeyBytes::from(pk_bytes),
            owner_rule: None,
            access_rules: None,
            bucket_workspace_id: Some(WorkspaceOffsetId::new(0)),
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 1 },
    ];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn create_account_without_assignment() {
    let manifest = r#"
        fn main() {
            let owner_pk = var!["owner_pk"];
            create_account!(owner_pk);
        }
    "#;

    let pk_bytes = [42u8; 32];
    let globals = HashMap::from([(
        "owner_pk".to_string(),
        ManifestValue::Value(tari_bor::Value::Bytes(pk_bytes.to_vec())),
    )]);

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();

    let expected = vec![Instruction::CreateAccount {
        owner_public_key: RistrettoPublicKeyBytes::from(pk_bytes),
        owner_rule: None,
        access_rules: None,
        bucket_workspace_id: None,
    }];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn none_literal() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            MyTemplate::create("hello", None, 42);
        }
    "#;

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    let expected = vec![Instruction::CallFunction {
        address: template_addr,
        function: "create".try_into().unwrap(),
        args: call_args!["hello", Literal(Option::<()>::None), 42],
    }];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn metadata_macro_empty() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            MyTemplate::create(metadata![]);
        }
    "#;

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    use tari_template_lib_types::Metadata;
    let expected = vec![Instruction::CallFunction {
        address: template_addr,
        function: "create".try_into().unwrap(),
        args: call_args![Metadata::new()],
    }];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn metadata_macro_with_values() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            MyTemplate::create(metadata!["key=value"]);
        }
    "#;

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    use tari_template_lib_types::Metadata;
    let expected_metadata: Metadata = "key=value".parse().unwrap();
    let expected = vec![Instruction::CallFunction {
        address: template_addr,
        function: "create".try_into().unwrap(),
        args: call_args![expected_metadata],
    }];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn function_call_literals_name_their_macro() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            MyTemplate::create(Amount(100));
        }
    "#;

    let err = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("a function-call literal must not parse");
    assert!(err.to_string().contains("amount!"), "{err}");
}

#[test]
fn typed_metadata_values() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            MyTemplate::create(metadata!({
                "name": "My NFT",
                "index": -1,
                "resource": address!("resource_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
                "price": amount!(1000),
            }));
        }
    "#;

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();
    let resource =
        ResourceAddress::from_str("resource_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef").unwrap();

    use tari_template_lib_types::{Amount, Metadata};
    let mut expected_metadata = Metadata::new();
    expected_metadata
        .insert("name", "My NFT")
        .insert("index", &-1i64)
        .insert("resource", &resource)
        .insert("price", &Amount::from(1000u64));
    assert_eq!(instructions, vec![Instruction::CallFunction {
        address: template_addr,
        function: "create".try_into().unwrap(),
        args: call_args![expected_metadata],
    }]);
}

#[test]
fn negative_integer_arguments() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            MyTemplate::create(-5, -128i8);
        }
    "#;

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();
    assert_eq!(instructions, vec![Instruction::CallFunction {
        address: template_addr,
        function: "create".try_into().unwrap(),
        args: call_args![-5i64, -128i8],
    }]);

    let out_of_range = manifest.replace("-128i8", "-129i8");
    assert!(parse_manifest(&out_of_range, HashMap::new(), Default::default(), Default::default()).is_err());
}

#[test]
fn tuple_destructuring() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let comp = var!["comp"];
            let (a, b) = comp.redeem(100);
            comp.deposit(a);
            comp.deposit(b);
        }
    "#;

    let comp_address = ComponentAddress::new([5u8; ObjectKey::LENGTH].into());
    let globals = HashMap::from([("comp".to_string(), SubstateId::Component(comp_address).into())]);

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();

    use tari_ootle_transaction::args::InstructionArg;

    let expected = vec![
        // comp.redeem(100) -> workspace key 0
        Instruction::CallMethod {
            call: comp_address.into(),
            method: "redeem".try_into().unwrap(),
            args: call_args![100],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
        // comp.deposit(a) where a = workspace 0, offset 0
        Instruction::CallMethod {
            call: comp_address.into(),
            method: "deposit".try_into().unwrap(),
            args: vec![InstructionArg::Workspace(WorkspaceOffsetId::new(0).with_offset(0))],
        },
        // comp.deposit(b) where b = workspace 0, offset 1
        Instruction::CallMethod {
            call: comp_address.into(),
            method: "deposit".try_into().unwrap(),
            args: vec![InstructionArg::Workspace(WorkspaceOffsetId::new(0).with_offset(1))],
        },
    ];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn tuple_destructuring_template_call() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let (x, y, z) = MyTemplate::split(42);
        }
    "#;

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let expected = vec![
        Instruction::CallFunction {
            address: template_addr,
            function: "split".try_into().unwrap(),
            args: call_args![42],
        },
        Instruction::PutLastInstructionOutputOnWorkspace { key: 0 },
    ];

    assert_eq!(instructions, expected);
    assert_eq!(fee_instructions, vec![]);
}

/// `blob!(name)` should resolve to `InstructionArg::Blob(idx)` against the supplied blob map,
/// with the `Blobs` output ordered by first reference. Repeated references reuse the same
/// index.
#[test]
fn blob_macro_resolves_to_indexed_arg() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let comp = MyTemplate::new(blob!(payload_a));
            comp.update(blob!("payload_b"), blob!(payload_a));
        }
    "#;

    let template_addr =
        TemplateAddress::from_hex("c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7").unwrap();

    let mut blob_inputs = HashMap::new();
    blob_inputs.insert(
        "payload_a".to_string(),
        tari_ootle_transaction::Blob::from(vec![1u8, 2, 3]),
    );
    blob_inputs.insert(
        "payload_b".to_string(),
        tari_ootle_transaction::Blob::from(vec![9u8, 8]),
    );

    let ManifestInstructions {
        instructions,
        fee_instructions,
        blobs,
    } = parse_manifest(manifest, HashMap::new(), Default::default(), blob_inputs).unwrap();

    // payload_a was referenced first so it gets index 0; payload_b is index 1.
    assert_eq!(blobs.len(), 2);
    assert_eq!(blobs.get(0).unwrap().as_bytes(), &[1u8, 2, 3]);
    assert_eq!(blobs.get(1).unwrap().as_bytes(), &[9u8, 8]);

    use tari_ootle_transaction::args::InstructionArg;
    assert_eq!(instructions[0], Instruction::CallFunction {
        address: template_addr,
        function: "new".try_into().unwrap(),
        args: vec![InstructionArg::Blob(0)],
    });
    // The second method call reuses payload_a — same index 0 — and adds payload_b at 1.
    assert_eq!(instructions[2], Instruction::CallMethod {
        call: ComponentReference::Workspace(0),
        method: "update".try_into().unwrap(),
        args: vec![InstructionArg::Blob(1), InstructionArg::Blob(0)],
    });
    assert_eq!(fee_instructions, vec![]);
}

#[test]
fn publish_template_macro_resolves_to_publish_template_instruction() {
    let manifest = r#"
        fn main() {
            publish_template!(wasm);
        }
    "#;

    let mut blob_inputs = HashMap::new();
    blob_inputs.insert(
        "wasm".to_string(),
        tari_ootle_transaction::Blob::from(vec![1u8, 2, 3, 4]),
    );

    let ManifestInstructions {
        instructions, blobs, ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), blob_inputs).unwrap();

    assert_eq!(blobs.len(), 1);
    assert_eq!(blobs.get(0).unwrap().as_bytes(), &[1u8, 2, 3, 4]);
    assert_eq!(instructions.len(), 1);
    assert_eq!(instructions[0], Instruction::PublishTemplate {
        binary: 0,
        metadata_hash: None,
    });
}

#[test]
fn publish_template_resolves_blob_let_binding() {
    let manifest = r#"
        fn main() {
            let template = blob!("wasm");
            publish_template!(template);
        }
    "#;

    let mut blob_inputs = HashMap::new();
    blob_inputs.insert(
        "wasm".to_string(),
        tari_ootle_transaction::Blob::from(vec![1u8, 2, 3, 4]),
    );

    let ManifestInstructions {
        instructions, blobs, ..
    } = parse_manifest(manifest, HashMap::new(), Default::default(), blob_inputs).unwrap();

    assert_eq!(blobs.len(), 1);
    assert_eq!(blobs.get(0).unwrap().as_bytes(), &[1u8, 2, 3, 4]);
    assert_eq!(instructions.len(), 1);
    assert_eq!(instructions[0], Instruction::PublishTemplate {
        binary: 0,
        metadata_hash: None,
    });
}

#[test]
fn publish_template_macro_unknown_blob_errors() {
    let manifest = r#"
        fn main() {
            publish_template!(missing);
        }
    "#;
    let err = match parse_manifest(manifest, HashMap::new(), Default::default(), HashMap::new()) {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("blob!('missing')"), "unexpected error: {err}");
}

#[test]
fn blob_macro_unknown_name_errors() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let comp = MyTemplate::new(blob!(missing));
        }
    "#;

    let err = match parse_manifest(manifest, HashMap::new(), Default::default(), HashMap::new()) {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("blob!('missing')"), "unexpected error: {err}");
}

#[test]
fn blob_macro_string_that_is_not_an_identifier_errors() {
    let manifests = [
        r#"fn main() { let x = blob!("my blob"); }"#,
        r#"fn main() { let x = blob!("1bad"); }"#,
        r#"fn main() { let x = blob!(""); }"#,
        r#"fn main() { let x = blob!("a-b"); }"#,
        r#"fn main() { let x = blob!("a::b"); }"#,
        r#"fn main() { let x = blob!("r#_"); }"#,
        r#"fn main() { let x = blob!("r#self"); }"#,
        r#"fn main() { let x = blob!("'a"); }"#,
        r#"fn main() { let x = blob!("/*"); }"#,
        r#"fn main() { let x = blob!("\""); }"#,
        r#"fn main() { let x = blob!("\0"); }"#,
        r#"fn main() { let x = blob!(" foo "); }"#,
        r#"fn main() { let x = blob!("foo /* x */"); }"#,
        r#"fn main() { let x = blob!("foo // x"); }"#,
        r#"
            use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;
            fn main() { let comp = MyTemplate::new(blob!("my blob")); }
        "#,
        r#"
            use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;
            fn main() { let comp = MyTemplate::new(blob!("1bad")); }
        "#,
        r#"
            use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;
            fn main() { let comp = MyTemplate::new(blob!("")); }
        "#,
    ];

    for manifest in manifests {
        let err = match parse_manifest(manifest, HashMap::new(), Default::default(), HashMap::new()) {
            Ok(_) => panic!("expected an error for {manifest}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("not a valid identifier"), "unexpected error: {err}");
    }
}

#[test]
fn put_into_bucket_macro() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let a = MyTemplate::make_bucket();
            let b = MyTemplate::make_bucket();
            put_into_bucket!(b, a);
        }
    "#;

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    assert_eq!(instructions[4], Instruction::PutIntoBucket {
        src: WorkspaceOffsetId::new(1),
        dest: WorkspaceOffsetId::new(0),
    });
}

#[test]
fn put_into_bucket_unknown_variable_errors() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let a = MyTemplate::make_bucket();
            put_into_bucket!(missing, a);
        }
    "#;

    let err = match parse_manifest(manifest, HashMap::new(), Default::default(), HashMap::new()) {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("missing"), "unexpected error: {err}");
}

#[test]
fn authorize_and_drop_authorize_macros() {
    let manifest = r#"
        use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as MyTemplate;

        fn main() {
            let bucket = MyTemplate::make_bucket();
            let proof = MyTemplate::make_proof();
            authorize!(proof);
            MyTemplate::guarded();
            drop_authorize!(proof);
        }
    "#;

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    assert_eq!(instructions[4], Instruction::AuthorizeProof {
        proof: WorkspaceOffsetId::new(1),
    });
    assert!(matches!(instructions[5], Instruction::CallFunction { .. }));
    assert_eq!(instructions[6], Instruction::DropProofAuthorization {
        proof: WorkspaceOffsetId::new(1),
    });
}

#[test]
fn authorize_unknown_variable_errors() {
    let manifest = r#"
        fn main() {
            authorize!(missing);
        }
    "#;

    let err = match parse_manifest(manifest, HashMap::new(), Default::default(), HashMap::new()) {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("missing"), "unexpected error: {err}");
}

#[test]
fn authorize_rejects_an_input_value() {
    let manifest = r#"
        fn main() {
            let pk = var!["pk"];
            authorize!(pk);
        }
    "#;
    let globals = HashMap::from([("pk".to_string(), PK1.parse().unwrap())]);

    let err = match parse_manifest(manifest, globals, Default::default(), HashMap::new()) {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains("workspace value"), "unexpected error: {err}");
}

const LIST_TEMPLATE: &str = "c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7";
const PK1: &str = "044bccd4d01ceb41816bc9106a836806e6f9412646ecda4c2d726d8372b2c843";
const PK2: &str = "5e8b3e7e6e3aa6d8f9c3a3c4e5d9b1f2a7c6e8d0f1a2b3c4d5e6f708192a3b4c";

fn literal(value: tari_bor::Value) -> InstructionArg {
    InstructionArg::literal(value).unwrap()
}

fn list_globals() -> HashMap<String, ManifestValue> {
    HashMap::from([
        ("k1".to_string(), PK1.parse().unwrap()),
        ("k2".to_string(), PK2.parse().unwrap()),
        (
            "gov".to_string(),
            "component_0104000000000000000000000000000000000000000000000000000000000000"
                .parse()
                .unwrap(),
        ),
    ])
}

#[test]
fn list_of_literals() {
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            MyTemplate::create([1u8, 2u8,], [], ["a", -1]);
        }}
    "#
    );

    let ManifestInstructions { instructions, .. } =
        parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    assert_eq!(instructions, vec![Instruction::CallFunction {
        address: TemplateAddress::from_hex(LIST_TEMPLATE).unwrap(),
        function: "create".try_into().unwrap(),
        args: vec![
            literal(cbor!([1, 2])),
            literal(cbor!([])),
            literal(tari_bor::Value::Array(vec![cbor!("a"), cbor!(-1)])),
        ],
    }]);
}

#[test]
fn list_of_input_variables() {
    let manifest = r#"
        fn main() {
            let gov = var!["gov"];
            let k2 = var!["k2"];
            gov.set_council(1u16, [var!["k1"], k2]);
        }
    "#;

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, list_globals(), Default::default(), Default::default()).unwrap();

    let council = vec![
        RistrettoPublicKeyBytes::from_hex(PK1).unwrap(),
        RistrettoPublicKeyBytes::from_hex(PK2).unwrap(),
    ];
    let council_arg = literal(tari_bor::to_value(&council).unwrap());
    // A `Vec<RistrettoPublicKeyBytes>` parameter reads a CBOR array of byte strings.
    assert_eq!(
        council_arg,
        literal(tari_bor::Value::Array(
            council
                .iter()
                .map(|pk| tari_bor::Value::Bytes(pk.as_bytes().to_vec()))
                .collect()
        ))
    );
    assert_eq!(instructions, vec![Instruction::CallMethod {
        call: ComponentReference::Address(
            ComponentAddress::from_hex("0104000000000000000000000000000000000000000000000000000000000000").unwrap()
        ),
        method: "set_council".try_into().unwrap(),
        args: vec![call_arg!(1u16), council_arg],
    }]);
}

#[test]
fn input_variable_macro_as_argument() {
    let manifest = r#"
        fn main() {
            let gov = var!["gov"];
            gov.add(var!["k1"], arg!["k2"]);
        }
    "#;

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, list_globals(), Default::default(), Default::default()).unwrap();

    let Instruction::CallMethod { args, .. } = &instructions[0] else {
        panic!("expected a method call");
    };
    assert_eq!(*args, vec![
        literal(tari_bor::Value::Bytes(bytes_from_hex(PK1).unwrap())),
        literal(tari_bor::Value::Bytes(bytes_from_hex(PK2).unwrap())),
    ]);
}

#[test]
fn nested_lists() {
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            MyTemplate::create([[1u8], [2u8, amount!(3)], [None, TARI]]);
        }}
    "#
    );

    let ManifestInstructions { instructions, .. } =
        parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let Instruction::CallFunction { args, .. } = &instructions[0] else {
        panic!("expected a function call");
    };
    assert_eq!(*args, vec![literal(tari_bor::Value::Array(vec![
        cbor!([1]),
        tari_bor::Value::Array(vec![cbor!(2), tari_bor::to_value(&Amount::new(3)).unwrap()]),
        tari_bor::Value::Array(vec![tari_bor::Value::Null, tari_bor::to_value(&TARI_TOKEN).unwrap()]),
    ]))]);
}

#[test]
fn list_rejects_workspace_values() {
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            let bucket = MyTemplate::make();
            MyTemplate::create([1u8, bucket]);
        }}
    "#
    );

    let err = parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("a workspace value cannot be a list element");
    assert!(err.to_string().contains("bucket"), "{err}");
}

#[test]
fn list_rejects_blobs() {
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            MyTemplate::create([blob!(data)]);
        }}
    "#
    );

    let blobs = HashMap::from([("data".to_string(), tari_ootle_transaction::Blob::from(vec![1u8, 2, 3]))]);
    assert!(parse_manifest(&manifest, HashMap::new(), Default::default(), blobs).is_err());
}

#[test]
fn cbor_literal_rejects_input_variables() {
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            MyTemplate::create(cbor!([var!["k1"]]));
        }}
    "#
    );

    assert!(parse_manifest(&manifest, list_globals(), Default::default(), Default::default()).is_err());
}

#[test]
fn list_valued_input_variable() {
    let manifest = r#"
        fn main() {
            let gov = var!["gov"];
            gov.set_council(1u16, var!["council"]);
        }
    "#;

    let mut globals = list_globals();
    globals.insert("council".to_string(), format!("[{PK1}, {PK2}]").parse().unwrap());

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();

    let council = vec![
        RistrettoPublicKeyBytes::from_hex(PK1).unwrap(),
        RistrettoPublicKeyBytes::from_hex(PK2).unwrap(),
    ];
    let Instruction::CallMethod { args, .. } = &instructions[0] else {
        panic!("expected a method call");
    };
    assert_eq!(args[1], literal(tari_bor::to_value(&council).unwrap()));
}

#[test]
fn list_depth_counts_nested_cbor() {
    let cbor_depth = tari_bor::MAX_DECODE_DEPTH;
    let list_depth = 1;
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            MyTemplate::create({open}cbor!({cbor_open}{cbor_close}){close});
        }}
    "#,
        open = "[".repeat(list_depth),
        close = "]".repeat(list_depth),
        cbor_open = "[".repeat(cbor_depth),
        cbor_close = "]".repeat(cbor_depth),
    );

    let err = parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("a list nested past the decode depth is rejected");
    assert!(err.to_string().contains("nests deeper"), "{err}");
}

#[test]
fn list_passes_a_tuple() {
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            MyTemplate::create([123, "hello"]);
        }}
    "#
    );

    let ManifestInstructions { instructions, .. } =
        parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default()).unwrap();

    let Instruction::CallFunction { args, .. } = &instructions[0] else {
        panic!("expected a function call");
    };
    let bytes = args[0].as_literal_bytes().unwrap();
    assert_eq!(bytes, tari_bor::encode(&(123u64, "hello".to_string())).unwrap());
    let decoded: (u64, String) = tari_bor::decode(bytes).unwrap();
    assert_eq!(decoded, (123, "hello".to_string()));
}

fn caller_component() -> ManifestValue {
    SubstateId::Component(ComponentAddress::new([9u8; ObjectKey::LENGTH].into())).into()
}

#[test]
fn manifest_binding_shadows_input_variable_in_every_position() {
    let manifest = r#"
        fn main() {
            let acc = new_component_addr!();
            acc.withdraw(TARI, acc);
        }
    "#;
    let globals = HashMap::from([("acc".to_string(), caller_component())]);

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();

    let Instruction::CallMethod { call, args, .. } = &instructions[1] else {
        panic!("expected a method call");
    };
    assert_eq!(*call, ComponentReference::Workspace(0));
    assert_eq!(args[1], InstructionArg::Workspace(WorkspaceOffsetId::new(0)));
}

#[test]
fn output_binding_shadows_input_variable() {
    let manifest = r#"
        fn main() {
            let src = var!["src"];
            let bucket = src.withdraw(TARI, 10);
            src.deposit(bucket);
        }
    "#;
    let globals = HashMap::from([
        ("src".to_string(), caller_component()),
        ("bucket".to_string(), "1".parse().unwrap()),
    ]);

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();

    let Instruction::CallMethod { args, .. } = &instructions[2] else {
        panic!("expected a method call");
    };
    assert_eq!(*args, vec![InstructionArg::Workspace(WorkspaceOffsetId::new(0))]);
}

#[test]
fn later_binding_shadows_earlier_input_alias() {
    let manifest = r#"
        fn main() {
            let acc = var!["acc"];
            let acc = new_component_addr!();
            acc.withdraw(TARI, acc);
        }
    "#;
    let globals = HashMap::from([("acc".to_string(), caller_component())]);

    let ManifestInstructions { instructions, .. } =
        parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();

    let Instruction::CallMethod { call, args, .. } = &instructions[1] else {
        panic!("expected a method call");
    };
    assert_eq!(*call, ComponentReference::Workspace(0));
    assert_eq!(args[1], InstructionArg::Workspace(WorkspaceOffsetId::new(0)));
}

#[test]
fn list_rejects_workspace_value_shadowing_input_variable() {
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            let bucket = MyTemplate::make();
            MyTemplate::create([1u8, bucket]);
        }}
    "#
    );
    let globals = HashMap::from([("bucket".to_string(), "1".parse().unwrap())]);

    let err = parse_manifest(&manifest, globals, Default::default(), Default::default())
        .err()
        .expect("a workspace value cannot be a list element");
    assert!(err.to_string().contains("bucket"), "{err}");
}

#[test]
fn template_alias_cannot_be_redefined() {
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as Account;

        fn main() {{
            Account::create();
        }}
    "#
    );

    let err = parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("the built-in Account alias cannot be redefined");
    assert!(err.to_string().contains("Account"), "{err}");
}

#[test]
fn blob_binding_shadows_earlier_binding() {
    let manifest = r#"
        fn main() {
            let acc = var!["acc"];
            let acc = blob!("wasm");
            acc.withdraw(TARI, 10);
        }
    "#;
    let globals = HashMap::from([("acc".to_string(), caller_component())]);
    let blob_inputs = HashMap::from([("wasm".to_string(), tari_ootle_transaction::Blob::from(vec![1u8]))]);

    let err = parse_manifest(manifest, globals, Default::default(), blob_inputs)
        .err()
        .expect("the later blob binding replaces the input alias");
    assert!(err.to_string().contains("blob"), "{err}");
}

#[test]
fn later_binding_shadows_blob_binding() {
    let manifest = r#"
        fn main() {
            let template = blob!("wasm");
            let template = var!["template"];
            publish_template!(template);
        }
    "#;
    let globals = HashMap::from([("template".to_string(), caller_component())]);
    let blob_inputs = HashMap::from([("wasm".to_string(), tari_ootle_transaction::Blob::from(vec![1u8]))]);

    let err = parse_manifest(manifest, globals, Default::default(), blob_inputs)
        .err()
        .expect("the later input binding replaces the blob binding");
    assert!(err.to_string().contains("publish_template!"), "{err}");
}

#[test]
fn local_function_call_cannot_be_bound() {
    let manifest = r#"
        fn helper() {
            drop_all_proofs!();
        }

        fn main() {
            let x = helper();
        }
    "#;

    let err = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("a local function call has no value to bind");
    assert!(err.to_string().contains("local function"), "{err}");
}

/// Parses `manifest` on a thread with the 2 MiB stack a tokio worker gets by default, so a parser
/// whose recursion grows with the input aborts the test rather than passing on a larger stack.
fn parse_on_worker_stack(manifest: String) -> Result<ManifestInstructions, String> {
    assert!(manifest.len() <= 64 * 1024, "the manifest must fit the size cap");
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default()).map_err(|e| e.to_string())
        })
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn deeply_nested_groups_are_rejected() {
    let depth = 20_000;
    for (open, close) in [("(", ")"), ("[", "]"), ("{", "}")] {
        let manifest = format!(
            "fn main() {{ acc.deposit({}1{}); }}",
            open.repeat(depth),
            close.repeat(depth)
        );
        let err = parse_on_worker_stack(manifest)
            .err()
            .expect("deeply nested groups are rejected");
        assert!(err.contains("braces or parentheses"), "{err}");
    }
}

#[test]
fn nesting_up_to_the_depth_cap_fails_with_an_error() {
    // The function body and the call's parentheses are the first two levels.
    let depth = 2 * tari_bor::MAX_DECODE_DEPTH - 2;
    let cases = [
        format!(
            "fn main() {{ acc.deposit({}1{}); }}",
            "[".repeat(depth),
            "]".repeat(depth)
        ),
        format!(
            "fn main() {{ acc.deposit({}1{}); }}",
            "(".repeat(depth),
            ")".repeat(depth)
        ),
        format!(
            "fn main() {{ acc.deposit(cbor!({}1{})); }}",
            "[".repeat(depth - 1),
            "]".repeat(depth - 1)
        ),
        format!(
            "fn main() {{ acc.deposit(amount!({}1{})); }}",
            "(".repeat(depth - 1),
            ")".repeat(depth - 1)
        ),
    ];
    for manifest in cases {
        let err = parse_on_worker_stack(manifest)
            .err()
            .expect("a value nested past the list depth is rejected");
        assert!(
            !err.contains("braces or parentheses"),
            "the parser rejects it, not the group cap: {err}"
        );
    }
}

#[test]
fn long_expression_chains_are_rejected() {
    let cases = [
        format!("fn main() {{ acc.deposit({}1); }}", "-".repeat(30_000)),
        format!("fn main() {{ let x = {}acc; }}", "!".repeat(30_000)),
        format!("fn main() {{ let x = {}acc; }}", "&".repeat(30_000)),
        format!("fn main() {{ let x = {}acc; }}", "acc + ".repeat(8_000)),
        format!("fn main() {{ let x = {}acc; }}", "acc = ".repeat(8_000)),
        format!("fn main() {{ let x = acc{}; }}", ".b()".repeat(10_000)),
        format!("fn main() {{ let x = {}acc; }}", "|| ".repeat(10_000)),
        format!("fn main() {{ let x = {}acc; }}", "return ".repeat(5_000)),
        format!(
            "fn main() {{ let x: {}u8{} = acc; }}",
            "A<".repeat(10_000),
            ">".repeat(10_000)
        ),
        format!("fn main() {{ let {}x = acc; }}", "&".repeat(30_000)),
    ];
    for manifest in cases {
        let prefix = manifest.chars().take(40).collect::<String>();
        assert!(
            parse_on_worker_stack(manifest).is_err(),
            "a chained expression is not a manifest statement: {prefix}"
        );
    }
}

#[test]
fn deepest_valid_list_still_parses() {
    // The scalar inside the innermost list is one more level of the encoded value.
    let depth = tari_bor::MAX_DECODE_DEPTH - 1;
    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            MyTemplate::create({}1u8{});
        }}
    "#,
        "[".repeat(depth),
        "]".repeat(depth),
    );

    let ManifestInstructions { instructions, .. } = parse_on_worker_stack(manifest).unwrap();
    assert_eq!(instructions.len(), 1);
}

#[test]
fn doc_comments_and_attributes_are_ignored() {
    let manifest = r#"
        /// Pays the fee.
        fn fee_main() {
            let account = var!["account"];
            account.pay_fee(1000);
        }

        #[allow(unused)]
        fn main() {
            //! The main body.
            /// The account.
            let mut account = var!["account"];
            account.deposit(amount!(1))
        }
    "#;

    let globals = HashMap::from([("account".to_string(), caller_component())]);
    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, globals, Default::default(), Default::default()).unwrap();
    assert_eq!(instructions.len(), 1);
    assert_eq!(fee_instructions.len(), 1);
}

#[test]
fn multi_segment_call_and_argument_paths_are_rejected() {
    const STMT_CALL: &str = "Invalid function call, expected `Template::function(..)` or `local_function()`";
    const LET_CALL: &str = "Invalid function call, expected `Template::function(..)`";
    const ARG_PATH: &str = "Invalid path, only single segment paths are supported";
    let cases = [
        ("fn main() { Foo::Bar::baz(); }", STMT_CALL),
        ("fn main() { let x = Foo::Bar::baz(); }", LET_CALL),
        ("fn main() { ::Foo::bar(); }", STMT_CALL),
        ("fn main() { let x = ::Foo::bar(); }", LET_CALL),
        ("fn main() { Foo::bar(Baz::Qux); }", ARG_PATH),
    ];
    for (manifest, expected) in cases {
        let err = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default())
            .err()
            .expect("Expected syntax error for invalid path");
        assert_eq!(
            err.to_string(),
            format!("Syntax error: {expected}"),
            "Unexpected error for `{manifest}`"
        );
    }
}

#[test]
fn local_function_call_with_arguments_is_rejected() {
    let manifest = r#"
        fn helper() {
            drop_all_proofs!();
        }

        fn main() {
            helper(1);
        }
    "#;

    let err = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("local function calls take no arguments");
    assert!(err.to_string().contains("take no arguments"), "{err}");
}

#[test]
fn duplicate_functions_and_tuple_bindings_are_rejected() {
    let dup_fn = r#"
        fn helper() {}
        fn helper() {}
        fn main() {}
    "#;
    let err = parse_manifest(dup_fn, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("duplicate helper function should fail");
    assert!(err.to_string().contains("duplicate function `helper`"), "{err}");

    for name in ["main", "fee_main"] {
        let dup_entry = format!("fn {name}() {{ drop_all_proofs!(); }} fn {name}() {{ drop_all_proofs!(); }}");
        let err = parse_manifest(&dup_entry, HashMap::new(), Default::default(), Default::default())
            .err()
            .unwrap_or_else(|| panic!("duplicate `{name}` should fail"));
        assert!(
            err.to_string().contains(&format!("duplicate function `{name}`")),
            "{err}"
        );
    }

    let dup_tuple = r#"
        fn main() {
            let (a, a) = comp.redeem(100);
        }
    "#;
    let err = parse_manifest(dup_tuple, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("duplicate identifier in tuple pattern should fail");
    assert!(
        err.to_string()
            .contains("identifier `a` is bound more than once in the same pattern"),
        "{err}"
    );
}

#[test]
fn zero_arg_macros_reject_arguments() {
    let cases = [
        "fn main() { let a = new_component_addr!(1); }",
        "fn main() { let r = new_resource_addr!(1); }",
        "fn main() { drop_all_proofs!(1); }",
    ];
    for manifest in cases {
        let err = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default())
            .err()
            .expect("zero-arg macro with arguments should fail");
        assert!(err.to_string().contains("takes no arguments"), "{err}");
    }
}

#[test]
fn main_bindings_do_not_leak_into_fee_main() {
    let manifest = r#"
        fn main() {
            let account = new_component_addr!();
            let main_only = new_component_addr!();
            account.deposit(main_only);
        }

        fn fee_main() {
            let fee_comp = new_component_addr!();
            account.pay_fee(fee_comp);
        }
    "#;
    let globals = HashMap::from([("account".to_string(), caller_component())]);
    let ManifestInstructions {
        instructions,
        fee_instructions,
        ..
    } = parse_manifest(manifest, globals.clone(), Default::default(), Default::default()).unwrap();

    // In `main()`, `account` is bound to workspace 0 and `main_only` to workspace 1.
    assert_eq!(instructions[0], Instruction::AllocateAddress {
        allocatable_type: AllocatableAddressType::Component,
        workspace_id: 0,
    });
    assert_eq!(instructions[1], Instruction::AllocateAddress {
        allocatable_type: AllocatableAddressType::Component,
        workspace_id: 1,
    });
    let Instruction::CallMethod { call, .. } = &instructions[2] else {
        panic!("expected a method call in main");
    };
    assert_eq!(*call, ComponentReference::Workspace(0));

    // In `fee_main()`, `account` must resolve to the caller-supplied global (not `main()`'s workspace 0),
    // and `fee_comp` starts at workspace 0 (since the runtime clears the workspace at the fee checkpoint).
    assert_eq!(fee_instructions[0], Instruction::AllocateAddress {
        allocatable_type: AllocatableAddressType::Component,
        workspace_id: 0,
    });
    let Instruction::CallMethod { call, args, .. } = &fee_instructions[1] else {
        panic!("expected a method call in fee_main");
    };
    assert_eq!(
        *call,
        ComponentReference::Address(ComponentAddress::new([9u8; ObjectKey::LENGTH].into()))
    );
    assert_eq!(*args, vec![InstructionArg::Workspace(WorkspaceOffsetId::new(0))]);

    // Referencing a binding defined only in `main()` from `fee_main()` must fail as undefined.
    let leaked_manifest = r#"
        fn main() {
            let main_only = new_component_addr!();
        }

        fn fee_main() {
            main_only.pay_fee(100);
        }
    "#;
    let err = parse_manifest(leaked_manifest, globals, Default::default(), Default::default())
        .err()
        .expect("a binding from main() must not be visible in fee_main()");
    assert_eq!(err.to_string(), "Variable 'main_only' is not defined");
}

#[test]
fn nested_cbor_and_metadata_macros_enforce_cumulative_depth() {
    fn nest(levels: usize, inner: &str) -> String {
        format!("{}{inner}{}", "[".repeat(levels), "]".repeat(levels))
    }

    let max = tari_bor::MAX_DECODE_DEPTH;
    let address = r#"address!("component_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")"#;
    let metadata = r#"metadata!({"k": 1})"#;
    // Each pair puts the innermost item at depth MAX_DECODE_DEPTH - 1, which decodes, and at
    // MAX_DECODE_DEPTH, which does not. A nested `cbor!` adds its own brackets, `metadata!` adds a tag
    // and a map level, and `address!` adds a tag level.
    let cases = [
        ("plain arrays", nest(max - 1, "1"), nest(max, "1")),
        (
            "nested cbor!",
            nest(31, &format!("cbor!({})", nest(32, "1"))),
            nest(32, &format!("cbor!({})", nest(32, "1"))),
        ),
        ("nested metadata!", nest(max - 3, metadata), nest(max - 2, metadata)),
        ("tagged address!", nest(max - 2, address), nest(max - 1, address)),
    ];

    for (name, deepest_valid, too_deep) in cases {
        let manifest = |arg: &str| {
            format!(
                r#"
                use template_{LIST_TEMPLATE} as MyTemplate;
                fn main() {{
                    MyTemplate::create(cbor!({arg}));
                }}
            "#
            )
        };
        parse_manifest(
            &manifest(&deepest_valid),
            HashMap::new(),
            Default::default(),
            Default::default(),
        )
        .unwrap_or_else(|e| panic!("{name}: depth MAX_DECODE_DEPTH - 1 must parse: {e}"));
        let err = parse_manifest(
            &manifest(&too_deep),
            HashMap::new(),
            Default::default(),
            Default::default(),
        )
        .err()
        .unwrap_or_else(|| panic!("{name}: depth MAX_DECODE_DEPTH must be rejected"));
        assert!(err.to_string().contains("nested deeper than"), "{name}: {err}");
    }
}

#[test]
fn duplicate_keyword_args_in_create_account_and_publish_template_are_rejected() {
    let cases = [
        (
            "fn main() { create_account!(pk, owner_rule = r1, owner_rule = r2); }",
            "duplicate `owner_rule` argument in create_account!",
        ),
        (
            "fn main() { create_account!(pk, access_rules = a1, access_rules = a2); }",
            "duplicate `access_rules` argument in create_account!",
        ),
        (
            "fn main() { create_account!(pk, bucket = b1, bucket = b2); }",
            "duplicate `bucket` argument in create_account!",
        ),
        (
            r#"fn main() { publish_template!(wasm, metadata = "00", metadata = "11"); }"#,
            "duplicate `metadata` argument in publish_template!",
        ),
    ];

    for (manifest, expected) in cases {
        let err = parse_manifest(manifest, HashMap::new(), Default::default(), Default::default())
            .err()
            .unwrap_or_else(|| panic!("expected duplicate keyword error for {manifest}"));
        assert!(err.to_string().contains(expected), "unexpected error: {err}");
    }
}

#[test]
fn top_level_intents_and_empty_function_calls_are_capped() {
    let globals = HashMap::from([("a".to_string(), caller_component())]);

    let direct_main = format!("fn main() {{ {} }}", "a.b();".repeat(10_001));
    let err = parse_manifest(&direct_main, globals.clone(), Default::default(), Default::default())
        .err()
        .expect("Expected TooManyInstructions error for >10,000 top-level intents, but got Ok");
    assert!(
        err.to_string().contains("expands to more than"),
        "Expected TooManyInstructions error, got: {err}"
    );

    let empty_calls = format!("fn e() {{}} fn main() {{ {} }}", "e();".repeat(10_001));
    let err = parse_manifest(&empty_calls, HashMap::new(), Default::default(), Default::default())
        .err()
        .expect("Expected TooManyInstructions error for >10,000 empty function calls, but got Ok");
    assert!(
        err.to_string().contains("expands to more than"),
        "Expected TooManyInstructions error, got: {err}"
    );
}

#[test]
fn workspace_only_positions_reject_unaliased_globals_and_let_blob_validates_input() {
    let globals = HashMap::from([("pk".to_string(), PK1.parse().unwrap())]);
    for stmt in [
        "authorize!(pk);",
        "drop_authorize!(pk);",
        "create_account!(pk, bucket = pk);",
    ] {
        let manifest = format!("fn main() {{ {stmt} }}");
        let err = parse_manifest(&manifest, globals.clone(), Default::default(), HashMap::new())
            .err()
            .unwrap_or_else(|| panic!("expected error for `{stmt}`"));
        assert!(
            err.to_string().contains("workspace value"),
            "expected workspace value error for `{stmt}`, got: {err}"
        );
    }

    let unused_missing_blob = r#"fn main() { let x = blob!("missing"); }"#;
    let err = parse_manifest(unused_missing_blob, HashMap::new(), Default::default(), HashMap::new())
        .err()
        .expect("let binding to a missing blob must error");
    assert!(
        err.to_string().contains("blob!('missing')"),
        "unexpected error for missing blob binding: {err}"
    );
}

#[test]
fn non_fungible_id_macro_enforces_u8_and_u16_bounds() {
    let valid = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;
        fn main() {{
            MyTemplate::create(non_fungible_id!(255u8), non_fungible_id!(65535u16));
        }}
    "#
    );
    parse_manifest(&valid, HashMap::new(), Default::default(), Default::default()).unwrap();

    for invalid_lit in ["256u8", "65536u16"] {
        let invalid = format!(
            r#"
            use template_{LIST_TEMPLATE} as MyTemplate;
            fn main() {{
                MyTemplate::create(non_fungible_id!({invalid_lit}));
            }}
        "#
        );
        assert!(
            parse_manifest(&invalid, HashMap::new(), Default::default(), Default::default()).is_err(),
            "expected non_fungible_id!({invalid_lit}) to be rejected"
        );
    }
}

mod component_rules {
    use tari_template_lib_types::{
        NonFungibleAddress,
        NonFungibleId,
        OwnerRule,
        access_rules::{AccessRule, ComponentAccessRules},
        rule,
    };

    use super::*;

    const NFT: &str = "nft_7cbfe29101c24924b1b6ccefbfff98986d648622272ae24f7585dab5ffffffff_str_SpecialNft";

    fn component() -> ComponentAddress {
        ComponentAddress::new([7u8; ObjectKey::LENGTH].into())
    }

    fn badge() -> ResourceAddress {
        ResourceAddress::new([9u8; ObjectKey::LENGTH].into())
    }

    fn globals() -> HashMap<String, ManifestValue> {
        HashMap::from([
            ("component".to_string(), SubstateId::Component(component()).into()),
            ("badge".to_string(), SubstateId::Resource(badge()).into()),
            (
                "pk".to_string(),
                ManifestValue::Value(tari_bor::Value::Bytes([42u8; 32].to_vec())),
            ),
        ])
    }

    fn generate(manifest: &str, globals: HashMap<String, ManifestValue>) -> Result<Vec<Instruction>, String> {
        parse_manifest(manifest, globals, Default::default(), Default::default())
            .map(|m| m.instructions)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn rules_are_written_in_rule_syntax() {
        let manifest = r#"
            fn main() {
                let c = var!["component"];
                let badge = var!["badge"];
                let pk = var!["pk"];
                set_access_rules!(
                    c,
                    default = deny_all,
                    balance = allow_all,
                    mint = any_of(resource(badge), public_key(pk)),
                    burn = m_of_n(1, public_key(pk), resource(TARI)),
                );
                set_owner_rule!(c, public_key(pk));
            }
        "#;

        let pk = RistrettoPublicKeyBytes::from([42u8; 32]);
        let badge = badge();
        let expected = vec![
            Instruction::SetComponentAccessRules {
                component: component().into(),
                access_rules: ComponentAccessRules::new()
                    .default(AccessRule::DenyAll)
                    .add_method_rule("balance", AccessRule::AllowAll)
                    .add_method_rule("mint", rule!(any_of(resource(badge), public_key(pk))))
                    .add_method_rule("burn", rule!(m_of_n(1, public_key(pk), resource(TARI_TOKEN)))),
            },
            Instruction::SetComponentOwnerRule {
                component: component().into(),
                owner_rule: OwnerRule::ByPublicKey(pk),
            },
        ];
        assert_eq!(generate(manifest, globals()).unwrap(), expected);
    }

    #[test]
    fn rules_may_name_a_workspace_component_and_literal_addresses() {
        let manifest = format!(
            r#"
            use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as Counter;
            fn main() {{
                let c = Counter::new();
                set_owner_rule!(c, access_rule(non_fungible("{NFT}")));
                set_access_rules!(c, mint = resource("{badge}"));
                set_owner_rule!(c, no_owner);
                set_owner_rule!(c, owned_by_signer);
            }}
        "#,
            badge = SubstateId::Resource(badge())
        );

        let nft = NonFungibleAddress::new(
            ResourceAddress::from_hex("7cbfe29101c24924b1b6ccefbfff98986d648622272ae24f7585dab5ffffffff").unwrap(),
            NonFungibleId::from_string("SpecialNft"),
        );
        let instructions = generate(&manifest, HashMap::new()).unwrap();
        assert_eq!(instructions[2..], [
            Instruction::SetComponentOwnerRule {
                component: ComponentReference::Workspace(0),
                owner_rule: OwnerRule::ByAccessRule(rule!(non_fungible(nft))),
            },
            Instruction::SetComponentAccessRules {
                component: ComponentReference::Workspace(0),
                access_rules: ComponentAccessRules::new().add_method_rule("mint", rule!(resource(badge()))),
            },
            Instruction::SetComponentOwnerRule {
                component: ComponentReference::Workspace(0),
                owner_rule: OwnerRule::None,
            },
            Instruction::SetComponentOwnerRule {
                component: ComponentReference::Workspace(0),
                owner_rule: OwnerRule::OwnedBySigner,
            },
        ]);
    }

    #[test]
    fn rules_may_come_from_encoded_variables() {
        let access_rules = ComponentAccessRules::new().add_method_rule("mint", AccessRule::AllowAll);
        let mut globals = globals();
        globals.insert("rules".to_string(), ManifestValue::new_value(&access_rules).unwrap());
        globals.insert("owner".to_string(), ManifestValue::new_value(&OwnerRule::None).unwrap());
        let manifest = r#"
            fn main() {
                let c = var!["component"];
                set_access_rules!(c, rules);
                set_owner_rule!(c, owner);
            }
        "#;

        assert_eq!(generate(manifest, globals).unwrap(), vec![
            Instruction::SetComponentAccessRules {
                component: component().into(),
                access_rules,
            },
            Instruction::SetComponentOwnerRule {
                component: component().into(),
                owner_rule: OwnerRule::None,
            },
        ]);
    }

    #[test]
    fn a_rule_of_the_wrong_kind_is_rejected() {
        for (body, expected) in [
            ("set_access_rules!(component, mint = resource(pk));", "not an address"),
            (
                "set_access_rules!(component, mint = caller_component(badge));",
                "needs a component address",
            ),
            (
                "set_access_rules!(component, mint = component(component));",
                "scopes a rule to running code",
            ),
            (
                "set_owner_rule!(component, access_rule(template(badge)));",
                "scopes a rule to running code",
            ),
            ("set_access_rules!(component, mint = public_key(badge));", "not bytes"),
            (
                "set_access_rules!(component, mint = admin(badge));",
                "unknown rule `admin`",
            ),
            (
                "set_access_rules!(component, mint = any_of());",
                "needs at least one rule",
            ),
            ("set_access_rules!(component,);", "expected access rules"),
            ("set_owner_rule!(component, owner(pk));", "unknown owner rule `owner`"),
            ("set_owner_rule!(badge, no_owner);", "Expected component variable"),
        ] {
            let manifest = format!("fn main() {{ {body} }}");
            let err = generate(&manifest, globals()).unwrap_err();
            assert!(err.contains(expected), "{body}: {err}");
        }
    }

    #[test]
    fn a_tuple_element_cannot_name_the_component() {
        let manifest = r#"
            use template_c2b621869ec2929d3b9503ea41054f01b468ce99e50254b58e460f608ae377f7 as Counter;
            fn main() {
                let (c, d) = Counter::new();
                set_owner_rule!(c, no_owner);
            }
        "#;
        let err = generate(manifest, HashMap::new()).unwrap_err();
        assert!(err.contains("Tuple-destructured"), "{err}");
    }
}

#[test]
fn substate_id_and_address_variable_forms_match_literal_encoding() {
    const COMP_STR: &str = "component_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const TMPL_STR: &str = "template_1111111111111111111111111111111111111111111111111111111111111111";

    let manifest = format!(
        r#"
        use template_{LIST_TEMPLATE} as MyTemplate;

        fn main() {{
            let comp = var!["comp"];
            let alloc = new_component_addr!();
            MyTemplate::create(
                substate_id!("{COMP_STR}"),
                substate_id!(comp),
                substate_id!(tmpl),
                [substate_id!("{COMP_STR}")],
                [substate_id!(comp)],
                address!("{COMP_STR}"),
                address!(comp),
                address!("{TMPL_STR}"),
                address!(tmpl),
                substate_id!(alloc),
                address!(alloc),
            );
        }}
    "#
    );

    let comp_id: SubstateId = COMP_STR.parse().unwrap();
    let tmpl_id: SubstateId = TMPL_STR.parse().unwrap();
    let globals = HashMap::from([
        ("comp".to_string(), comp_id.clone().into()),
        ("tmpl".to_string(), tmpl_id.clone().into()),
    ]);

    let ManifestInstructions { instructions, .. } =
        parse_manifest(&manifest, globals, Default::default(), Default::default()).unwrap();

    let Instruction::CallFunction { args, .. } = &instructions[1] else {
        panic!("expected a function call");
    };

    // substate_id!(var) must encode SubstateId just like substate_id!("...")
    assert_eq!(args[1], args[0], "substate_id!(comp) must match literal");
    assert_eq!(args[1], call_arg!(comp_id));
    assert_eq!(args[2], call_arg!(tmpl_id));
    // List elements containing substate_id!(var) must also encode SubstateId
    assert_eq!(args[4], args[3], "[substate_id!(comp)] must match literal");
    // address!(var) must keep encoding the inner typed address
    assert_eq!(args[6], args[5], "address!(comp) must match literal");
    assert_eq!(args[8], args[7], "address!(tmpl) must match literal");
    // Workspace variables remain workspace references
    assert_eq!(args[9], InstructionArg::Workspace(WorkspaceOffsetId::new(0)));
    assert_eq!(args[10], InstructionArg::Workspace(WorkspaceOffsetId::new(0)));
}

#[test]
fn substate_id_and_address_macros_reject_non_substate_variables() {
    let globals = HashMap::from([("num".to_string(), "42u64".parse().unwrap())]);
    let blobs = HashMap::from([("wasm".to_string(), tari_ootle_transaction::Blob::from(vec![1u8]))]);

    for expr in [
        "substate_id!(num)",
        "address!(num)",
        "[substate_id!(num)]",
        "[address!(num)]",
    ] {
        let manifest = format!(
            r#"
            use template_{LIST_TEMPLATE} as MyTemplate;
            fn main() {{
                let num = var!["num"];
                MyTemplate::create({expr});
            }}
        "#
        );
        let err = parse_manifest(&manifest, globals.clone(), Default::default(), Default::default())
            .err()
            .unwrap_or_else(|| panic!("expected {expr} with integer variable to fail"));
        assert!(err.to_string().contains("Invalid variable type"), "{expr}: {err}");
    }

    for expr in ["substate_id!(b)", "address!(b)"] {
        let manifest = format!(
            r#"
            use template_{LIST_TEMPLATE} as MyTemplate;
            fn main() {{
                let b = blob!("wasm");
                MyTemplate::create({expr});
            }}
        "#
        );
        let err = parse_manifest(&manifest, HashMap::new(), Default::default(), blobs.clone())
            .err()
            .unwrap_or_else(|| panic!("expected {expr} with blob binding to fail"));
        assert!(err.to_string().contains("Invalid variable type"), "{expr}: {err}");
    }
}

#[test]
fn publish_template_in_fee_main_is_rejected() {
    use tari_ootle_transaction::Blob;

    let blobs = HashMap::from([("wasm".to_string(), Blob::from(vec![0u8, 0x61, 0x73, 0x6d]))]);
    let err = parse_manifest(
        "fn fee_main() { publish_template!(wasm); } fn main() {}",
        HashMap::new(),
        Default::default(),
        blobs,
    )
    .err()
    .expect("publish_template! in fee_main() must be rejected");
    assert!(err.to_string().contains("not permitted in fee_main()"), "{err}");
}

#[test]
fn use_import_rejects_non_template_address_prefixes() {
    for prefix in ["component", "resource", "vault", "foo"] {
        let manifest = format!("use {prefix}_{LIST_TEMPLATE} as T; fn main() {{}}");
        let err = parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default())
            .err()
            .unwrap_or_else(|| panic!("expected prefix {prefix}_ to be rejected"));
        assert!(err.to_string().contains("Invalid template address"), "{prefix}: {err}");
    }

    let valid = format!("use template_{LIST_TEMPLATE} as T; fn main() {{}}");
    parse_manifest(&valid, HashMap::new(), Default::default(), Default::default()).unwrap();
}

#[test]
fn amount_macro_rejects_integer_suffixes() {
    for expr in ["amount!(256u8)", "amount!(100i8)", "amount!(100foo)"] {
        let manifest = format!(
            "use template_{LIST_TEMPLATE} as T; fn main() {{ T::create({expr}); }}"
        );
        let err = parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default())
            .err()
            .unwrap_or_else(|| panic!("expected {expr} to be rejected"));
        assert!(err.to_string().contains("Unexpected integer suffix"), "{expr}: {err}");
    }

    let valid = format!("use template_{LIST_TEMPLATE} as T; fn main() {{ T::create(amount!(100)); }}");
    parse_manifest(&valid, HashMap::new(), Default::default(), Default::default()).unwrap();
}

#[test]
fn calls_reject_leading_colon_and_generic_arguments() {
    let globals = HashMap::from([(
        "acc".to_string(),
        "component_0000000000000000000000000000000000000000000000000000000000000000"
            .parse()
            .unwrap(),
    )]);
    for call in [
        "::acc.deposit(amount!(1));",
        "acc::<u32>.deposit(amount!(1));",
        "acc.deposit::<u32>(amount!(1));",
        "let x = acc.deposit::<u32>(amount!(1));",
    ] {
        let manifest = format!("fn main() {{ let acc = var!(\"acc\"); {call} }}");
        let err = parse_manifest(&manifest, globals.clone(), Default::default(), Default::default())
            .err()
            .unwrap_or_else(|| panic!("expected {call} to be rejected"));
        assert!(err.to_string().contains("Invalid method call"), "{call}: {err}");
    }

    for call in [
        "T::<u8>::create();",
        "T::create::<u8>();",
        "let x = T::<u8>::create();",
        "let x = T::create::<u8>();",
    ] {
        let manifest = format!("use template_{LIST_TEMPLATE} as T; fn main() {{ {call} }}");
        let err = parse_manifest(&manifest, HashMap::new(), Default::default(), Default::default())
            .err()
            .unwrap_or_else(|| panic!("expected {call} to be rejected"));
        assert!(err.to_string().contains("Invalid function call"), "{call}: {err}");
    }
}
