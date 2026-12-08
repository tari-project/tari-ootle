//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! Transactions larger than 64 KiB (such as WASM template publishes) round-trip through
//! `write_transactions` and `read_transactions`, including skipping frames.

use std::{
    collections::HashMap,
    io::{Cursor, Seek, SeekFrom},
};

use tari_crypto::{keys::SecretKey, ristretto::RistrettoSecretKey};
use tari_ootle_transaction::{Blob, Epoch, Network};
use tari_transaction_manifest::ManifestValue;
use transaction_generator::{read_transactions, transaction_builders::manifest, write_transactions};

const MANIFEST: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/manifests/publish_template.rs");
const ACCOUNT: &str = "component_f29021e8945394114b97c4b56c41fdf62a28e35fb8b6c1bff1c574f68ae28a54";

#[test]
fn round_trips_and_skips_transactions_larger_than_64_kib() {
    let owner_secret = RistrettoSecretKey::random(&mut rand::rng());
    let mut globals = HashMap::new();
    globals.insert("account".to_string(), ACCOUNT.parse::<ManifestValue>().unwrap());

    let payload = vec![0xAAu8; 70_000];
    let mut blobs = HashMap::new();
    blobs.insert("template".to_string(), Blob::from(payload.clone()));

    let build = manifest::builder(
        owner_secret,
        Network::LocalNet,
        MANIFEST,
        globals,
        HashMap::new(),
        Vec::new(),
        blobs,
        true,
        Epoch(1),
    )
    .unwrap();

    let mut file = Cursor::new(Vec::new());
    write_transactions(2, Box::new(build), &|_| {}, &mut file).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();

    let all: Vec<_> = read_transactions(file.clone(), 0).unwrap().into_iter().collect();
    assert_eq!(all.len(), 2);
    for tx in &all {
        assert_eq!(tx.blobs().as_slice().len(), 1);
        assert_eq!(tx.blobs().as_slice()[0].as_bytes(), payload.as_slice());
    }

    let skipped: Vec<_> = read_transactions(file, 1).unwrap().into_iter().collect();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].calculate_id(), all[1].calculate_id());
}
