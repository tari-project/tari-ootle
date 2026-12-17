//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{collections::HashSet, str::FromStr};

use ootle_byte_type::ToByteType;
use tari_crypto::{
    keys::PublicKey,
    ristretto::{RistrettoPublicKey, RistrettoSecretKey},
};
use tari_engine_types::substate::SubstateDiff;
use tari_ootle_common_types::{Epoch, optional::Optional};
use tari_ootle_transaction::{Transaction, TransactionId, args};
use tari_ootle_wallet_sdk::{
    crypto::memo::Memo,
    models::{KeyBranch, KeyId, LockOwner, OutgoingOutputMemo, TransactionStatus},
    storage::{CommittableStore, ReadableWalletStore, WalletStoreReader, WalletStoreWriter, WriteableWalletStore},
};
use tari_ootle_wallet_storage_sqlite::SqliteWalletStore;
use tari_template_lib_types::{ComponentAddress, ResourceAddress, crypto::PedersenCommitmentBytes};

fn build_transaction() -> Transaction {
    let key = RistrettoSecretKey::from(123u64);
    Transaction::builder_localnet(Epoch(1))
        .allocate_component_address("component")
        .put_last_instruction_output_on_workspace("bucket")
        .call_method("component", "new", args!["bucket"])
        .with_dry_run(true)
        .build_and_seal(&key)
}

/// Builds a distinct, non-dry-run transaction. Varying `seed` varies the seal signer and therefore the
/// transaction id, so multiple transactions can be inserted in one test.
fn build_linked_transaction(seed: u64) -> Transaction {
    let key = RistrettoSecretKey::from(seed);
    Transaction::builder_localnet(Epoch(1))
        .allocate_component_address("component")
        .put_last_instruction_output_on_workspace("bucket")
        .call_method("component", "new", args!["bucket"])
        .build_and_seal(&key)
}

fn insert_account(tx: &mut impl WalletStoreWriter, name: &str, address: &ComponentAddress, key_index: u64) {
    // accounts.owner_public_key is unique, so derive a distinct key per account.
    let owner_public_key =
        RistrettoPublicKey::from_secret_key(&RistrettoSecretKey::from(key_index + 1000)).to_byte_type();
    tx.accounts_insert(
        Some(name),
        address,
        KeyId::derived(KeyBranch::Account, key_index),
        Some(KeyId::derived(KeyBranch::Account, key_index)),
        &owner_public_key,
        &Default::default(),
        Epoch::zero(),
        false,
        false,
    )
    .unwrap();
}

#[test]
fn get_and_insert_transaction() {
    let db = SqliteWalletStore::try_open(":memory:").unwrap();
    db.run_migrations().unwrap();
    let mut tx = db.create_write_tx().unwrap();
    let transaction = tx.transactions_get(TransactionId::default()).optional().unwrap();
    assert!(transaction.is_none());

    let transaction = build_transaction();
    assert!(transaction.verify_all_signatures());
    let tx_id = transaction.calculate_id();
    tx.transactions_insert(&transaction, None, &[], false).unwrap();
    tx.commit().unwrap();

    let mut tx = db.create_read_tx().unwrap();

    let returned = tx.transactions_get(tx_id).unwrap();
    // Transaction was not malleated in the database
    assert!(returned.transaction.verify_all_signatures());
    assert_eq!(returned.transaction.calculate_id(), tx_id);
    assert_eq!(returned.status, TransactionStatus::default());
}

#[test]
fn fetch_all_filters_by_linked_account() {
    let db = SqliteWalletStore::try_open(":memory:").unwrap();
    db.run_migrations().unwrap();

    let account_a =
        ComponentAddress::from_str("component_91bef6af37bfb39b20260275c37a9e8acfc0517127284cd8f05944c8aaaaaaaa")
            .unwrap();
    let account_b =
        ComponentAddress::from_str("component_91bef6af37bfb39b20260275c37a9e8acfc0517127284cd8f05944c8bbbbbbbb")
            .unwrap();
    let unknown_account =
        ComponentAddress::from_str("component_91bef6af37bfb39b20260275c37a9e8acfc0517127284cd8f05944c8cccccccc")
            .unwrap();

    let mut tx = db.create_write_tx().unwrap();
    insert_account(&mut tx, "a", &account_a, 0);
    insert_account(&mut tx, "b", &account_b, 1);

    // tx1 -> A, tx2 -> A & B (self-transfer), tx3 -> B
    let tx1 = build_linked_transaction(1);
    let tx1_id = tx1.calculate_id();
    tx.transactions_insert(&tx1, None, &[account_a], false).unwrap();

    let tx2 = build_linked_transaction(2);
    let tx2_id = tx2.calculate_id();
    tx.transactions_insert(&tx2, None, &[account_a, account_b], false)
        .unwrap();

    let tx3 = build_linked_transaction(3);
    let tx3_id = tx3.calculate_id();
    tx.transactions_insert(&tx3, None, &[account_b], false).unwrap();

    tx.commit().unwrap();

    let mut tx = db.create_read_tx().unwrap();

    // No account filter -> all transactions.
    let all = tx.transactions_fetch_all(None, None).unwrap();
    assert_eq!(all.len(), 3);

    // Filter by account A -> tx1 and tx2.
    let by_a: HashSet<TransactionId> = tx
        .transactions_fetch_all(None, Some(account_a))
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(by_a, HashSet::from([tx1_id, tx2_id]));

    // Filter by account B -> tx2 and tx3.
    let by_b: HashSet<TransactionId> = tx
        .transactions_fetch_all(None, Some(account_b))
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(by_b, HashSet::from([tx2_id, tx3_id]));

    // Filter by an account the wallet does not know -> no transactions.
    let by_unknown = tx.transactions_fetch_all(None, Some(unknown_account)).unwrap();
    assert!(by_unknown.is_empty());
}

#[test]
fn unknown_linked_accounts_are_ignored() {
    let db = SqliteWalletStore::try_open(":memory:").unwrap();
    db.run_migrations().unwrap();

    let known =
        ComponentAddress::from_str("component_91bef6af37bfb39b20260275c37a9e8acfc0517127284cd8f05944c8aaaaaaaa")
            .unwrap();
    let unknown =
        ComponentAddress::from_str("component_91bef6af37bfb39b20260275c37a9e8acfc0517127284cd8f05944c8cccccccc")
            .unwrap();

    let mut tx = db.create_write_tx().unwrap();
    insert_account(&mut tx, "known", &known, 0);

    // Link to both a known and an unknown account. The unknown one is silently skipped (no FK violation).
    let transaction = build_linked_transaction(7);
    let tx_id = transaction.calculate_id();
    tx.transactions_insert(&transaction, None, &[known, unknown], false)
        .unwrap();
    tx.commit().unwrap();

    let mut tx = db.create_read_tx().unwrap();

    let by_known: Vec<_> = tx.transactions_fetch_all(None, Some(known)).unwrap();
    assert_eq!(by_known.len(), 1);
    assert_eq!(by_known[0].id, tx_id);
}

fn sample_outgoing_memo(seed: u8, tag: &str) -> OutgoingOutputMemo {
    OutgoingOutputMemo {
        resource_address: ResourceAddress::new([seed; 32].into()),
        commitment: PedersenCommitmentBytes::from_array([seed.wrapping_add(1); 32]),
        memo: Memo::new_message(tag).unwrap(),
    }
}

#[test]
fn outgoing_memos_survive_lock_finalization_and_load_in_fetch_all() {
    let db = SqliteWalletStore::try_open(":memory:").unwrap();
    db.run_migrations().unwrap();

    let tx_model = build_linked_transaction(11);
    let tx_id = tx_model.calculate_id();
    let memo_a = sample_outgoing_memo(1, "bridge-wrap-1");
    let memo_b = sample_outgoing_memo(2, "bridge-wrap-2");

    let mut tx = db.create_write_tx().unwrap();
    let lock_a = tx.locks_create(None, LockOwner::Wallet).unwrap();
    let lock_b = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.outgoing_output_memos_insert(lock_a, std::slice::from_ref(&memo_a))
        .unwrap();
    tx.outgoing_output_memos_insert(lock_b, std::slice::from_ref(&memo_b))
        .unwrap();
    tx.locks_link_transaction(lock_a, tx_id).unwrap();
    tx.locks_link_transaction(lock_b, tx_id).unwrap();
    tx.transactions_insert(&tx_model, None, &[], false).unwrap();
    tx.locks_unlock_finalized(lock_a, &SubstateDiff::new()).unwrap();
    tx.locks_unlock_finalized(lock_b, &SubstateDiff::new()).unwrap();
    tx.commit().unwrap();

    let mut rtx = db.create_read_tx().unwrap();
    let fetched = rtx.transactions_get(tx_id).unwrap();
    assert_eq!(fetched.outgoing_memos, vec![memo_a.clone(), memo_b.clone()]);

    let all = rtx.transactions_fetch_all(None, None).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].outgoing_memos, vec![memo_a, memo_b]);
}

#[test]
fn outgoing_memos_cleanup_on_release_and_follow_lock_relink() {
    let db = SqliteWalletStore::try_open(":memory:").unwrap();
    db.run_migrations().unwrap();

    let tx1 = build_linked_transaction(21);
    let tx1_id = tx1.calculate_id();
    let tx2 = build_linked_transaction(22);
    let tx2_id = tx2.calculate_id();
    let unstored_tx_id = build_linked_transaction(23).calculate_id();
    let memo_abandoned = sample_outgoing_memo(3, "abandoned");
    let memo_unstored = sample_outgoing_memo(5, "unstored-tx");
    let memo_moved = sample_outgoing_memo(4, "relinked");

    let mut tx = db.create_write_tx().unwrap();
    // Unlinked lock released -> outgoing memos are deleted.
    let abandoned_lock = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.outgoing_output_memos_insert(abandoned_lock, std::slice::from_ref(&memo_abandoned))
        .unwrap();
    tx.locks_release(abandoned_lock).unwrap();

    // Lock linked to a transaction that was never stored -> releasing deletes its outgoing memos.
    let unstored_lock = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.outgoing_output_memos_insert(unstored_lock, std::slice::from_ref(&memo_unstored))
        .unwrap();
    tx.locks_link_transaction(unstored_lock, unstored_tx_id).unwrap();
    tx.locks_release(unstored_lock).unwrap();

    // Unlinking a lock clears transaction_id; re-linking moves memos to the new transaction.
    let lock = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.outgoing_output_memos_insert(lock, std::slice::from_ref(&memo_moved))
        .unwrap();
    tx.locks_link_transaction(lock, tx1_id).unwrap();
    tx.locks_unlink_transaction(lock, tx1_id).unwrap();
    tx.locks_link_transaction(lock, tx2_id).unwrap();
    tx.transactions_insert(&tx1, None, &[], false).unwrap();
    tx.transactions_insert(&tx2, None, &[], false).unwrap();
    // Inserting the previously unstored tx afterwards must see no orphaned memos from unstored_lock.
    let unstored_tx = build_linked_transaction(23);
    tx.transactions_insert(&unstored_tx, None, &[], false).unwrap();
    // Releasing a lock attached to a stored transaction (e.g. rejected tx) preserves its memos.
    tx.locks_release(lock).unwrap();
    tx.commit().unwrap();

    let mut rtx = db.create_read_tx().unwrap();
    assert!(rtx.transactions_get(tx1_id).unwrap().outgoing_memos.is_empty());
    assert!(rtx.transactions_get(unstored_tx_id).unwrap().outgoing_memos.is_empty());
    assert_eq!(rtx.transactions_get(tx2_id).unwrap().outgoing_memos, vec![memo_moved]);
}
