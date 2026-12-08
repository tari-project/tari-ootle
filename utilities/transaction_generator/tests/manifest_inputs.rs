//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! The manifest transaction builder must declare every substate the transaction touches as an
//! input, or the executor fails with SubstateNotFound. Substate-typed `--arg`s (e.g. the fee
//! account, referenced in the manifest) are auto-declared; `--input`s (e.g. a fee vault the manifest
//! debits but never names) are declared explicitly. This guards both paths via the max_compute
//! manifest.

use std::collections::HashMap;

use tari_crypto::{keys::SecretKey, ristretto::RistrettoSecretKey};
use tari_ootle_common_types::InputDeclaration;
use tari_ootle_transaction::{Epoch, Network};
use tari_template_lib_types::TemplateAddress;
use tari_transaction_manifest::ManifestValue;
use transaction_generator::transaction_builders::manifest;

const MANIFEST: &str = "manifests/max_compute.rs";
const ACCOUNT: &str = "component_1111111111111111111111111111111111111111111111111111111111111111";
const VAULT: &str = "vault_2222222222222222222222222222222222222222222222222222222222222222";
const TEMPLATE: &str = "3333333333333333333333333333333333333333333333333333333333333333";

#[test]
fn declares_account_arg_and_explicit_input_as_transaction_inputs() {
    let globals = HashMap::from([("account".to_string(), ACCOUNT.parse::<ManifestValue>().unwrap())]);
    let templates = HashMap::from([("MaxCompute".to_string(), TemplateAddress::from_hex(TEMPLATE).unwrap())]);
    let extra_inputs = vec![VAULT.parse::<InputDeclaration>().unwrap()];

    let build = manifest::builder(
        RistrettoSecretKey::default(),
        Network::LocalNet,
        MANIFEST,
        globals,
        templates,
        extra_inputs,
        HashMap::new(),
        false,
        Epoch(1),
    )
    .unwrap();

    let transaction = build(0);
    let inputs: Vec<String> = transaction
        .inputs()
        .iter()
        .map(|r| r.substate_id().to_string())
        .collect();

    assert!(
        inputs.iter().any(|id| id == ACCOUNT),
        "account arg should be declared as an input, got {inputs:?}",
    );
    assert!(
        inputs.iter().any(|id| id == VAULT),
        "explicit --input vault should be declared as an input, got {inputs:?}",
    );
}

#[test]
fn an_input_declares_the_intent_it_was_given() {
    let write = format!("{VAULT}:write").parse::<InputDeclaration>().unwrap();
    let read = format!("{VAULT}:read").parse::<InputDeclaration>().unwrap();
    let bare = VAULT.parse::<InputDeclaration>().unwrap();

    assert!(write.is_write());
    assert!(read.is_read());
    assert!(bare.is_write(), "an --input with no intent must declare a write");
}

#[test]
fn generates_distinct_valid_transaction_ids_for_batch_indices() {
    let globals = HashMap::from([("account".to_string(), ACCOUNT.parse::<ManifestValue>().unwrap())]);
    let templates = HashMap::from([("MaxCompute".to_string(), TemplateAddress::from_hex(TEMPLATE).unwrap())]);
    let extra_inputs = vec![VAULT.parse::<InputDeclaration>().unwrap()];
    let signer = RistrettoSecretKey::random(&mut rand::rng());

    let build = manifest::builder(
        signer.clone(),
        Network::LocalNet,
        MANIFEST,
        globals.clone(),
        templates.clone(),
        extra_inputs.clone(),
        HashMap::new(),
        false,
        Epoch(1),
    )
    .unwrap();

    let tx0 = build(0);
    let tx1 = build(1);
    let tx2 = build(2);

    assert!(tx0.verify_all_signatures());
    assert!(tx1.verify_all_signatures());
    assert!(tx2.verify_all_signatures());
    assert_ne!(tx0.calculate_id(), tx1.calculate_id());
    assert_ne!(tx1.calculate_id(), tx2.calculate_id());
    assert_ne!(tx0.calculate_id(), tx2.calculate_id());

    let build_other_run = manifest::builder(
        signer,
        Network::LocalNet,
        MANIFEST,
        globals,
        templates,
        extra_inputs,
        HashMap::new(),
        false,
        Epoch(1),
    )
    .unwrap();
    let other_tx0 = build_other_run(0);
    assert!(other_tx0.verify_all_signatures());
    assert_ne!(tx0.calculate_id(), other_tx0.calculate_id());
}
