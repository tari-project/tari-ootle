//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    collections::HashSet,
    path::Path,
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};

use diesel::{Connection, QueryableByName, RunQueryDsl, SqliteConnection, sql_query, sql_types::Text};
use ootle_byte_type::ToByteType;
use tari_crypto::{
    keys::PublicKey,
    ristretto::{RistrettoPublicKey, RistrettoSecretKey},
};
use tari_engine_types::{
    Utxo,
    UtxoOutput,
    crypto::OutputBody,
    resource::Resource,
    resource_container::ResourceContainer,
    substate::{Substate, SubstateDiff, SubstateId},
    vault::Vault,
};
use tari_ootle_common_types::{Epoch, SubstateVersion, VersionedSubstateIdRef};
use tari_ootle_transaction::{Transaction, args};
use tari_ootle_wallet_sdk::{
    models::{
        BalanceChangeSnapshot,
        BalanceChangeSource,
        BalanceChangeSourceType,
        KeyBranch,
        KeyId,
        LockOwner,
        OutputStatus,
        StealthOutputModel,
        VaultModel,
        WalletLockId,
    },
    storage::{
        CommittableStore,
        ReadableWalletStore,
        WalletStorageError,
        WalletStoreReader,
        WalletStoreWriter,
        WriteableWalletStore,
    },
};
use tari_ootle_wallet_storage_sqlite::SqliteWalletStore;
use tari_template_lib_types::{
    Amount,
    ComponentAddress,
    EncryptedData,
    Hash32,
    Metadata,
    ResourceAddress,
    ResourceType,
    SubstateOwnerRule,
    VaultId,
    access_rules::ResourceAccessRules,
    constants::TOKEN_SYMBOL,
    crypto::{PedersenCommitmentBytes, RistrettoPublicKeyBytes, UtxoTag},
    stealth::SpendAuthorization,
};

fn build_transaction(seed: u64) -> Transaction {
    Transaction::builder_localnet(Epoch(1))
        .allocate_component_address("component")
        .put_last_instruction_output_on_workspace("bucket")
        .call_method("component", "new", args!["bucket"])
        .build_and_seal(&RistrettoSecretKey::from(seed))
}

fn account_address() -> ComponentAddress {
    ComponentAddress::from_str("component_91bef6af37bfb39b20260275c37a9e8acfc0517127284cd8f05944c8ffffffff").unwrap()
}

fn vault_address(seed: u8) -> VaultId {
    format!("vault_{seed:064x}").parse().unwrap()
}

fn resource_address(seed: u8) -> ResourceAddress {
    format!("resource_{seed:064x}").parse().unwrap()
}

#[derive(QueryableByName)]
struct SqlText {
    #[diesel(sql_type = Text)]
    sql: String,
}

fn setup_store() -> (SqliteWalletStore, VaultId, VaultId, ResourceAddress, ResourceAddress) {
    setup_store_at(":memory:")
}

fn setup_store_at(path: impl AsRef<Path>) -> (SqliteWalletStore, VaultId, VaultId, ResourceAddress, ResourceAddress) {
    let store = SqliteWalletStore::try_open(path).unwrap();
    store.run_migrations().unwrap();

    let account_address = account_address();
    let first_vault = vault_address(1);
    let second_vault = vault_address(2);
    let first_resource = resource_address(1);
    let second_resource = resource_address(2);
    let owner_public_key = RistrettoPublicKey::from_secret_key(&RistrettoSecretKey::from(1000u64)).to_byte_type();
    let mut tx = store.create_write_tx().unwrap();
    tx.accounts_insert(
        Some("test"),
        &account_address,
        KeyId::derived(KeyBranch::ViewOnlyKey, 0),
        Some(KeyId::derived(KeyBranch::Account, 0)),
        &owner_public_key,
        &HashSet::new(),
        Epoch::zero(),
        true,
        true,
    )
    .unwrap();
    for (id, resource_address, resource_type, token_symbol, divisibility) in [
        (
            first_vault,
            first_resource,
            ResourceType::Fungible,
            Some("COIN".to_string()),
            6,
        ),
        (
            second_vault,
            second_resource,
            ResourceType::NonFungible,
            Some("NFT".to_string()),
            0,
        ),
    ] {
        tx.resources_upsert(
            &resource_address,
            &Resource::new(
                resource_type,
                SubstateOwnerRule::None,
                ResourceAccessRules::new(),
                Metadata::from([(TOKEN_SYMBOL, token_symbol.clone().unwrap_or_default())]),
                None,
                None,
                divisibility,
                false,
            ),
        )
        .unwrap();
        tx.vaults_insert(VaultModel {
            account_address,
            id,
            vault_version: SubstateVersion::ZERO,
            resource_address,
            resource_type,
            confidential_balance: Amount::zero(),
            revealed_balance: Amount::zero(),
            locked_revealed_balance: Amount::zero(),
            token_symbol,
            divisibility,
        })
        .unwrap();
    }
    tx.commit().unwrap();

    (store, first_vault, second_vault, first_resource, second_resource)
}

fn balance_change_snapshot(
    current: &VaultModel,
    vault_version: SubstateVersion,
    revealed_after: Amount,
    confidential_after: Amount,
) -> BalanceChangeSnapshot {
    BalanceChangeSnapshot {
        account_address: current.account_address,
        vault_address: Some(current.id),
        vault_version: Some(vault_version),
        resource_address: current.resource_address,
        token_symbol: current.token_symbol.clone(),
        divisibility: current.divisibility,
        revealed_before: current.revealed_balance,
        revealed_after,
        confidential_before: current.confidential_balance,
        confidential_after,
    }
}

fn temporary_database_path() -> std::path::PathBuf {
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!(
        "tari-ootle-balance-changes-{}-{unique}.sqlite",
        std::process::id()
    ))
}

fn record_change(
    store: &SqliteWalletStore,
    vault_address: VaultId,
    vault_version: SubstateVersion,
    revealed_after: Amount,
    confidential_after: Amount,
    source: BalanceChangeSource,
) {
    let mut tx = store.create_write_tx().unwrap();
    let current = tx.vaults_get(&vault_address).unwrap();
    assert!(
        tx.balance_changes_insert(
            balance_change_snapshot(&current, vault_version, revealed_after, confidential_after),
            source,
        )
        .unwrap()
    );
    tx.vaults_update(vault_address, vault_version, revealed_after, confidential_after)
        .unwrap();
    tx.commit().unwrap();
}

#[test]
fn records_signed_deltas_metadata_and_filters() {
    let (store, first_vault, second_vault, first_resource, second_resource) = setup_store();
    let transaction = build_transaction(1);
    let transaction_id = transaction.calculate_id();
    let mut tx = store.create_write_tx().unwrap();
    tx.transactions_insert(&transaction, None, &[account_address()], false)
        .unwrap();
    tx.commit().unwrap();

    record_change(
        &store,
        first_vault,
        SubstateVersion::new(1),
        Amount::from(100u64),
        Amount::from(7u64),
        BalanceChangeSource::Transaction { transaction_id },
    );
    record_change(
        &store,
        first_vault,
        SubstateVersion::new(2),
        Amount::from(40u64),
        Amount::from(2u64),
        BalanceChangeSource::Scan,
    );
    record_change(
        &store,
        second_vault,
        SubstateVersion::new(1),
        Amount::from(1u64),
        Amount::zero(),
        BalanceChangeSource::Recovery,
    );

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.total, 3);
    let changes = page.changes;
    assert_eq!(changes.len(), 3);
    assert!(changes.windows(2).all(|pair| pair[0].id > pair[1].id));

    let nft_change = changes
        .iter()
        .find(|change| change.vault_address == Some(second_vault))
        .unwrap();
    assert_eq!(nft_change.resource_address, second_resource);
    assert_eq!(nft_change.token_symbol.as_deref(), Some("NFT"));
    assert_eq!(nft_change.divisibility, 0);
    assert_eq!(nft_change.revealed_delta, "1");
    assert_eq!(nft_change.source, BalanceChangeSource::Recovery);

    let decrease = changes
        .iter()
        .find(|change| change.vault_address == Some(first_vault) && change.source == BalanceChangeSource::Scan)
        .unwrap();
    assert_eq!(decrease.revealed_delta, "-60");
    assert_eq!(decrease.confidential_delta, "-5");
    assert_eq!(decrease.revealed_after, Amount::from(40u64));

    let by_resource = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, Some(&first_resource), None, None)
        .unwrap();
    assert_eq!(by_resource.changes.len(), 2);
    assert_eq!(by_resource.total, 2);

    let by_transaction = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, Some(&transaction_id), None)
        .unwrap();
    assert_eq!(by_transaction.total, 1);
    assert_eq!(by_transaction.changes[0].revealed_delta, "100");
    assert_eq!(by_transaction.changes[0].confidential_delta, "7");
}

#[test]
fn rejects_zero_changes_deduplicates_transactions_and_paginates_deterministically() {
    let (store, first_vault, _, _, _) = setup_store();
    let transaction = build_transaction(2);
    let transaction_id = transaction.calculate_id();
    let mut tx = store.create_write_tx().unwrap();
    tx.transactions_insert(&transaction, None, &[account_address()], false)
        .unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_write_tx().unwrap();
    let current = tx.vaults_get(&first_vault).unwrap();
    assert!(
        !tx.balance_changes_insert(
            balance_change_snapshot(
                &current,
                SubstateVersion::new(1),
                current.revealed_balance,
                current.confidential_balance,
            ),
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );
    tx.rollback().unwrap();

    record_change(
        &store,
        first_vault,
        SubstateVersion::new(1),
        Amount::from(10u64),
        Amount::zero(),
        BalanceChangeSource::Transaction { transaction_id },
    );
    let mut tx = store.create_write_tx().unwrap();
    let current = tx.vaults_get(&first_vault).unwrap();
    assert!(
        !tx.balance_changes_insert(
            balance_change_snapshot(&current, SubstateVersion::new(2), Amount::from(11u64), Amount::zero()),
            BalanceChangeSource::Transaction { transaction_id },
        )
        .unwrap()
    );
    tx.commit().unwrap();

    record_change(
        &store,
        first_vault,
        SubstateVersion::new(2),
        Amount::from(20u64),
        Amount::zero(),
        BalanceChangeSource::Scan,
    );
    record_change(
        &store,
        first_vault,
        SubstateVersion::new(3),
        Amount::from(30u64),
        Amount::zero(),
        BalanceChangeSource::Recovery,
    );

    let mut tx = store.create_read_tx().unwrap();
    let first_page = tx
        .balance_changes_get_page_by_account(
            &account_address(),
            0,
            2,
            None,
            None,
            Some(BalanceChangeSourceType::Scan),
        )
        .unwrap();
    assert_eq!(first_page.total, 1);
    assert_eq!(first_page.changes.len(), 1);
    let first_page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 2, None, None, None)
        .unwrap();
    let second_page = tx
        .balance_changes_get_page_by_account(&account_address(), 2, 2, None, None, None)
        .unwrap();
    assert_eq!(first_page.total, 3);
    assert_eq!(second_page.total, 3);
    assert_eq!(first_page.changes.len(), 2);
    assert_eq!(second_page.changes.len(), 1);
    assert!(first_page.changes[0].id > first_page.changes[1].id);
    assert!(first_page.changes[1].id > second_page.changes[0].id);
}

#[test]
fn records_account_resource_change_without_vault() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let mut tx = store.create_write_tx().unwrap();
    tx.resources_upsert(
        &stealth_resource,
        &Resource::new(
            ResourceType::Stealth,
            SubstateOwnerRule::None,
            ResourceAccessRules::new(),
            Metadata::from([(TOKEN_SYMBOL, "STEALTH".to_string())]),
            None,
            None,
            6,
            false,
        ),
    )
    .unwrap();
    assert!(
        tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account_address(),
                vault_address: None,
                vault_version: None,
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::zero(),
                confidential_before: Amount::zero(),
                confidential_after: Amount::from(33u64),
            },
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.changes[0].vault_address, None);
    assert_eq!(page.changes[0].confidential_delta, "33");
    assert_eq!(page.changes[0].token_symbol.as_deref(), Some("STEALTH"));
}

#[test]
fn latest_account_resource_history_ignores_vault_backed_rows() {
    let (store, first_vault, _, first_resource, _) = setup_store();
    let mut tx = store.create_write_tx().unwrap();
    assert!(
        tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account_address(),
                vault_address: None,
                vault_version: None,
                resource_address: first_resource,
                token_symbol: Some("COIN".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::zero(),
                confidential_before: Amount::zero(),
                confidential_after: Amount::from(33u64),
            },
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );
    tx.commit().unwrap();

    record_change(
        &store,
        first_vault,
        SubstateVersion::new(1),
        Amount::from(100u64),
        Amount::zero(),
        BalanceChangeSource::Scan,
    );

    let mut tx = store.create_read_tx().unwrap();
    let latest = tx
        .balance_changes_get_latest_by_account_resource(&account_address(), &first_resource)
        .unwrap()
        .unwrap();
    assert_eq!(latest.vault_address, None);
    assert_eq!(latest.confidential_after, Amount::from(33u64));
}

#[test]
fn read_indexes_match_address_scoped_history_queries() {
    let path = temporary_database_path();
    let (store, _, _, _, _) = setup_store_at(&path);
    drop(store);

    let mut connection = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    let indexes = sql_query(
        "SELECT sql FROM sqlite_master WHERE type = 'index' AND name IN ( \
         'account_balance_changes_account_created_idx', 'account_balance_changes_account_resource_created_idx' ) \
         ORDER BY name",
    )
    .load::<SqlText>(&mut connection)
    .unwrap();
    assert_eq!(indexes.len(), 2);
    assert!(indexes[0].sql.contains("(account_address, created_at DESC, id DESC)"));
    assert!(
        indexes[1]
            .sql
            .contains("(account_address, resource_address, created_at DESC, id DESC)")
    );
    drop(connection);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn attributes_only_the_exact_vault_version_across_round_trips_and_recovery() {
    let (store, first_vault, _, _, _) = setup_store();
    let first_transaction = build_transaction(3);
    let first_transaction_id = first_transaction.calculate_id();
    let second_transaction = build_transaction(4);
    let second_transaction_id = second_transaction.calculate_id();
    let mut tx = store.create_write_tx().unwrap();
    tx.transactions_insert(&first_transaction, None, &[account_address()], false)
        .unwrap();
    tx.transactions_insert(&second_transaction, None, &[account_address()], false)
        .unwrap();
    tx.commit().unwrap();

    for (version, amount) in [(1, 10u64), (2, 20), (3, 10)] {
        record_change(
            &store,
            first_vault,
            SubstateVersion::new(version),
            Amount::from(amount),
            Amount::zero(),
            BalanceChangeSource::Scan,
        );
    }

    let mut tx = store.create_write_tx().unwrap();
    assert!(
        tx.balance_changes_attribute_transaction(&first_vault, SubstateVersion::new(1), first_transaction_id)
            .unwrap()
    );
    assert!(
        !tx.balance_changes_attribute_transaction(&first_vault, SubstateVersion::new(99), second_transaction_id)
            .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let first_transaction_page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, Some(&first_transaction_id), None)
        .unwrap();
    assert_eq!(first_transaction_page.total, 1);
    drop(tx);
    record_change(
        &store,
        first_vault,
        SubstateVersion::new(4),
        Amount::from(30u64),
        Amount::zero(),
        BalanceChangeSource::Recovery,
    );

    let mut tx = store.create_write_tx().unwrap();
    assert!(
        tx.balance_changes_attribute_transaction(&first_vault, SubstateVersion::new(4), second_transaction_id)
            .unwrap()
    );
    assert!(
        tx.balance_changes_attribute_transaction(&first_vault, SubstateVersion::new(999), second_transaction_id)
            .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let transaction_page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, Some(&second_transaction_id), None)
        .unwrap();
    assert_eq!(transaction_page.total, 1);
    assert_eq!(transaction_page.changes[0].revealed_delta, "20");
    assert_eq!(transaction_page.changes[0].source, BalanceChangeSource::Transaction {
        transaction_id: second_transaction_id,
    });
}

#[test]
fn same_version_scan_updates_after_balance_and_deletes_net_zero_row() {
    let (store, first_vault, _, _, _) = setup_store();
    record_change(
        &store,
        first_vault,
        SubstateVersion::new(1),
        Amount::zero(),
        Amount::from(10u64),
        BalanceChangeSource::Scan,
    );

    let mut tx = store.create_write_tx().unwrap();
    let current = tx.vaults_get(&first_vault).unwrap();
    assert!(
        tx.balance_changes_insert(
            balance_change_snapshot(&current, SubstateVersion::new(1), Amount::zero(), Amount::from(15u64)),
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );
    tx.vaults_update(
        first_vault,
        SubstateVersion::new(1),
        Amount::zero(),
        Amount::from(15u64),
    )
    .unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.changes[0].confidential_before, Amount::zero());
    assert_eq!(page.changes[0].confidential_after, Amount::from(15u64));
    assert_eq!(page.changes[0].confidential_delta, "15");
    let vault = tx.vaults_get(&first_vault).unwrap();
    assert_eq!(vault.vault_version, SubstateVersion::new(1));
    assert_eq!(vault.confidential_balance, Amount::from(15u64));
    drop(tx);

    let mut tx = store.create_write_tx().unwrap();
    let current = tx.vaults_get(&first_vault).unwrap();
    assert!(
        tx.balance_changes_insert(
            balance_change_snapshot(&current, SubstateVersion::new(1), Amount::zero(), Amount::zero()),
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );
    tx.vaults_update(first_vault, SubstateVersion::new(1), Amount::zero(), Amount::zero())
        .unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.total, 0);
    let vault = tx.vaults_get(&first_vault).unwrap();
    assert_eq!(vault.confidential_balance, Amount::zero());
}

#[test]
fn same_version_scan_does_not_clobber_transaction_row() {
    let (store, first_vault, _, _, _) = setup_store();
    let transaction = build_transaction(5);
    let transaction_id = transaction.calculate_id();
    let mut tx = store.create_write_tx().unwrap();
    tx.transactions_insert(&transaction, None, &[account_address()], false)
        .unwrap();
    tx.commit().unwrap();

    record_change(
        &store,
        first_vault,
        SubstateVersion::new(1),
        Amount::from(10u64),
        Amount::zero(),
        BalanceChangeSource::Transaction { transaction_id },
    );

    let mut tx = store.create_write_tx().unwrap();
    let current = tx.vaults_get(&first_vault).unwrap();
    assert!(
        !tx.balance_changes_insert(
            balance_change_snapshot(&current, SubstateVersion::new(1), Amount::from(20u64), Amount::zero()),
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );
    tx.vaults_update(
        first_vault,
        SubstateVersion::new(1),
        Amount::from(20u64),
        Amount::zero(),
    )
    .unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.changes[0].source, BalanceChangeSource::Transaction {
        transaction_id
    });
    assert_eq!(page.changes[0].revealed_after, Amount::from(10u64));
    let vault = tx.vaults_get(&first_vault).unwrap();
    assert_eq!(vault.revealed_balance, Amount::from(20u64));
}

// A finalized spend records its revealed decrease (at lock-finalize) and the account refresh later records
// the same transaction's confidential effect; both must converge onto one row rather than the second being
// dropped by the "never clobber a transaction row" rule.
#[test]
fn same_transaction_merges_revealed_finalize_and_confidential_refresh() {
    let (store, first_vault, _, _, _) = setup_store();
    let transaction = build_transaction(6);
    let transaction_id = transaction.calculate_id();
    let other = build_transaction(7);
    let other_id = other.calculate_id();
    let mut tx = store.create_write_tx().unwrap();
    tx.transactions_insert(&transaction, None, &[account_address()], false)
        .unwrap();
    tx.transactions_insert(&other, None, &[account_address()], false)
        .unwrap();
    tx.commit().unwrap();

    let snapshot = |revealed_before: u64, revealed_after: u64, confidential_before: u64, confidential_after: u64| {
        BalanceChangeSnapshot {
            account_address: account_address(),
            vault_address: Some(first_vault),
            vault_version: Some(SubstateVersion::new(1)),
            resource_address: resource_address(1),
            token_symbol: Some("COIN".to_string()),
            divisibility: 6,
            revealed_before: Amount::from(revealed_before),
            revealed_after: Amount::from(revealed_after),
            confidential_before: Amount::from(confidential_before),
            confidential_after: Amount::from(confidential_after),
        }
    };

    // Lock-finalize records the revealed spend (100 -> 90), confidential untouched.
    let mut tx = store.create_write_tx().unwrap();
    assert!(
        tx.balance_changes_insert(snapshot(100, 90, 0, 0), BalanceChangeSource::Transaction {
            transaction_id
        })
        .unwrap()
    );
    // The account refresh records the same transaction's confidential effect (0 -> 50) at the same version.
    assert!(
        tx.balance_changes_insert(snapshot(90, 90, 0, 50), BalanceChangeSource::Transaction {
            transaction_id
        })
        .unwrap()
    );
    // A different transaction at the same (vault, version) must not overwrite the row.
    assert!(
        !tx.balance_changes_insert(snapshot(90, 80, 50, 50), BalanceChangeSource::Transaction {
            transaction_id: other_id
        })
        .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    let change = &page.changes[0];
    assert_eq!(change.source, BalanceChangeSource::Transaction { transaction_id });
    assert_eq!(change.revealed_before, Amount::from(100u64));
    assert_eq!(change.revealed_after, Amount::from(90u64));
    assert_eq!(change.revealed_delta, "-10");
    assert_eq!(change.confidential_after, Amount::from(50u64));
    assert_eq!(change.confidential_delta, "50");
}

fn stealth_output(
    account: ComponentAddress,
    resource_address: ResourceAddress,
    value: u64,
    seed: u8,
    status: OutputStatus,
    lock_id: Option<WalletLockId>,
) -> StealthOutputModel {
    StealthOutputModel {
        owner_account: account,
        resource_address,
        commitment: PedersenCommitmentBytes::from_array([seed; PedersenCommitmentBytes::length()]),
        value,
        sender_public_nonce: RistrettoPublicKeyBytes::from_bytes(
            &[seed.wrapping_add(1); RistrettoPublicKeyBytes::length()],
        )
        .unwrap(),
        view_only_key_id: KeyId::derived(KeyBranch::ViewOnlyKey, 0),
        owner_key_id: Some(KeyId::derived(KeyBranch::Account, 0)),
        encrypted_data: EncryptedData::try_from(vec![0; EncryptedData::min_size()]).unwrap(),
        tag_byte: UtxoTag::new(u32::from(seed)),
        memo: None,
        auth: SpendAuthorization::Key(RistrettoPublicKeyBytes::default()),
        minimum_value_promise: 0,
        status,
        is_burnt: false,
        is_frozen: false,
        is_on_chain: !matches!(status, OutputStatus::LockedUnconfirmed),
        is_condition_spendable: true,
        lock_id,
        proven_up: None,
        spent_version: None,
    }
}

/// The version-zero `Utxo` substate a transaction ups for `output`, carrying its output body.
fn live_utxo_substate(output: &StealthOutputModel) -> Substate {
    Substate::new(SubstateVersion::ZERO, Utxo {
        output: Some(UtxoOutput {
            output: OutputBody {
                public_nonce: output.sender_public_nonce,
                encrypted_data: output.encrypted_data.clone(),
                minimum_value_promise: output.minimum_value_promise,
                viewable_balance: None,
            },
            auth: output.auth.clone(),
            tag: output.tag_byte,
        }),
        is_frozen: false,
    })
}

fn upsert_stealth_resource(tx: &mut impl WalletStoreWriter, resource_address: &ResourceAddress) {
    tx.resources_upsert(
        resource_address,
        &Resource::new(
            ResourceType::Stealth,
            SubstateOwnerRule::None,
            ResourceAccessRules::new(),
            Metadata::from([(TOKEN_SYMBOL, "STEALTH".to_string())]),
            None,
            None,
            6,
            false,
        ),
    )
    .unwrap();
}

fn stealth_output_by_commitment(
    tx: &mut impl WalletStoreReader,
    commitment: PedersenCommitmentBytes,
) -> StealthOutputModel {
    tx.stealth_outputs_get_by_commitments(&[commitment])
        .unwrap()
        .into_iter()
        .find(|o| o.commitment == commitment)
        .unwrap()
}

// A confidential spend from a vault-less account must be recorded at lock-finalize as a
// transaction-sourced change so the spend is attributed to its transaction; the scanner's later
// pass over the same balance then has nothing new to record.
#[test]
fn lock_finalize_records_confidential_spend_for_vaultless_account() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let account = account_address();
    let transaction = build_transaction(8);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    // Prior received balance recorded by an earlier scan.
    assert!(
        tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account,
                vault_address: None,
                vault_version: None,
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::zero(),
                confidential_before: Amount::zero(),
                confidential_after: Amount::from(1_000_000u64),
            },
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );

    let spent = stealth_output(account, stealth_resource, 1_000_000, 7, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&spent).unwrap();
    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&spent.commitment], lock_id)
        .unwrap();
    let change = stealth_output(
        account,
        stealth_resource,
        989_343,
        8,
        OutputStatus::LockedUnconfirmed,
        Some(lock_id),
    );
    tx.stealth_outputs_insert(&change).unwrap();

    let mut diff = SubstateDiff::new();
    diff.down(SubstateId::Utxo(spent.to_utxo_address()), SubstateVersion::ZERO);
    diff.up(SubstateId::Utxo(change.to_utxo_address()), live_utxo_substate(&change));
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 2);
    let spend_change = &page.changes[0];
    assert_eq!(spend_change.source, BalanceChangeSource::Transaction { transaction_id });
    assert_eq!(spend_change.vault_address, None);
    assert_eq!(spend_change.confidential_before, Amount::from(1_000_000u64));
    assert_eq!(spend_change.confidential_after, Amount::from(989_343u64));
    assert_eq!(spend_change.confidential_delta, "-10657");
    assert_eq!(spend_change.revealed_delta, "0");
    drop(tx);

    // The scanner later re-derives the same balance from the outputs; that must be a no-op.
    let mut tx = store.create_write_tx().unwrap();
    assert!(
        !tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account,
                vault_address: None,
                vault_version: None,
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::zero(),
                confidential_before: Amount::from(989_343u64),
                confidential_after: Amount::from(989_343u64),
            },
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );
    tx.rollback().unwrap();
}

// An output that commits to a condition root is not balance, so sweeping one to a key-only output is recorded as the
// account receiving the swept value, and one the account still holds adds nothing.
#[test]
fn lock_finalize_counts_a_conditional_output_only_once_it_is_swept() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let account = account_address();
    let transaction = build_transaction(8);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let mut conditional = stealth_output(account, stealth_resource, 1_000, 7, OutputStatus::Unspent, None);
    let mut still_held = stealth_output(account, stealth_resource, 2_000, 9, OutputStatus::Unspent, None);
    for output in [&mut conditional, &mut still_held] {
        output.auth = SpendAuthorization::KeyAndScript {
            spend_key: RistrettoPublicKeyBytes::default(),
            condition_root: Hash32::from_array([7; 32]),
        };
        tx.stealth_outputs_insert(output).unwrap();
    }
    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&conditional.commitment], lock_id)
        .unwrap();
    let swept = stealth_output(
        account,
        stealth_resource,
        1_000,
        8,
        OutputStatus::LockedUnconfirmed,
        Some(lock_id),
    );
    tx.stealth_outputs_insert(&swept).unwrap();

    let mut diff = SubstateDiff::new();
    diff.down(SubstateId::Utxo(conditional.to_utxo_address()), SubstateVersion::ZERO);
    diff.up(SubstateId::Utxo(swept.to_utxo_address()), live_utxo_substate(&swept));
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();

    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.changes[0].source, BalanceChangeSource::Transaction {
        transaction_id
    });
    assert_eq!(page.changes[0].confidential_before, Amount::zero());
    assert_eq!(page.changes[0].confidential_after, Amount::from(1_000u64));
    tx.commit().unwrap();
}

// A confidential spend from an account whose stealth vault is untouched by the transaction records a
// no-vault transaction row against the vault's balance and keeps the vault in sync, so the scanner's
// later pass re-derives an unchanged balance.
#[test]
fn lock_finalize_records_confidential_spend_for_vault_backed_resource() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(3);
    let account = account_address();
    let transaction = build_transaction(9);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::ZERO,
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::from(1_000_000u64),
        revealed_balance: Amount::from(500u64),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let spent = stealth_output(account, stealth_resource, 1_000_000, 9, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&spent).unwrap();
    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&spent.commitment], lock_id)
        .unwrap();
    let change = stealth_output(
        account,
        stealth_resource,
        900_000,
        10,
        OutputStatus::LockedUnconfirmed,
        Some(lock_id),
    );
    tx.stealth_outputs_insert(&change).unwrap();

    let mut diff = SubstateDiff::new();
    diff.down(SubstateId::Utxo(spent.to_utxo_address()), SubstateVersion::ZERO);
    diff.up(SubstateId::Utxo(change.to_utxo_address()), live_utxo_substate(&change));
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    let change_row = &page.changes[0];
    assert_eq!(change_row.source, BalanceChangeSource::Transaction { transaction_id });
    assert_eq!(change_row.vault_address, None);
    assert_eq!(change_row.confidential_before, Amount::from(1_000_000u64));
    assert_eq!(change_row.confidential_after, Amount::from(900_000u64));
    assert_eq!(change_row.revealed_delta, "0");
    let vault = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(vault.confidential_balance, Amount::from(900_000u64));
    assert_eq!(vault.revealed_balance, Amount::from(500u64));
}

// A transaction that creates the account's vault for the resource (e.g. a self-transfer of UTXOs into a
// revealed balance) keys the confidential movement on that vault at its post-transaction version, so the
// account refresh's revealed record merges onto the same row: one row holds the transaction's net effect.
#[allow(clippy::too_many_lines)]
#[test]
fn lock_finalize_records_on_vault_created_by_transaction() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let new_vault = vault_address(4);
    let account = account_address();
    let transaction = build_transaction(10);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    // Prior received balance recorded by an earlier scan.
    assert!(
        tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account,
                vault_address: None,
                vault_version: None,
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::zero(),
                confidential_before: Amount::zero(),
                confidential_after: Amount::from(1_000_000u64),
            },
            BalanceChangeSource::Scan,
        )
        .unwrap()
    );

    let spent = stealth_output(account, stealth_resource, 1_000_000, 11, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&spent).unwrap();
    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&spent.commitment], lock_id)
        .unwrap();
    let change = stealth_output(
        account,
        stealth_resource,
        989_343,
        12,
        OutputStatus::LockedUnconfirmed,
        Some(lock_id),
    );
    tx.stealth_outputs_insert(&change).unwrap();

    // The diff commit links the transaction's new vault to the account before locks are finalized.
    tx.substates_upsert_root(
        VersionedSubstateIdRef::new(&SubstateId::Component(account), SubstateVersion::new(1)),
        HashSet::new(),
        None,
        None,
    )
    .unwrap();
    tx.substates_upsert_child(
        &SubstateId::Component(account),
        VersionedSubstateIdRef::new(&SubstateId::Vault(new_vault), SubstateVersion::ZERO),
        HashSet::new(),
    )
    .unwrap();

    let mut diff = SubstateDiff::new();
    diff.down(SubstateId::Utxo(spent.to_utxo_address()), SubstateVersion::ZERO);
    diff.up(SubstateId::Utxo(change.to_utxo_address()), live_utxo_substate(&change));
    diff.up(
        SubstateId::Vault(new_vault),
        Substate::new(
            SubstateVersion::ZERO,
            Vault::new(ResourceContainer::stealth(stealth_resource, Amount::from(10_000u64))),
        ),
    );
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();

    // The account refresh later records the same transaction's revealed effect at the same vault version;
    // it must merge onto the finalize row.
    assert!(
        tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account,
                vault_address: Some(new_vault),
                vault_version: Some(SubstateVersion::ZERO),
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::from(10_000u64),
                confidential_before: Amount::from(989_343u64),
                confidential_after: Amount::from(989_343u64),
            },
            BalanceChangeSource::Transaction { transaction_id },
        )
        .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 2);
    let spend_change = &page.changes[0];
    assert_eq!(spend_change.source, BalanceChangeSource::Transaction { transaction_id });
    assert_eq!(spend_change.vault_address, Some(new_vault));
    assert_eq!(spend_change.confidential_before, Amount::from(1_000_000u64));
    assert_eq!(spend_change.confidential_after, Amount::from(989_343u64));
    assert_eq!(spend_change.confidential_delta, "-10657");
    assert_eq!(spend_change.revealed_before, Amount::zero());
    assert_eq!(spend_change.revealed_after, Amount::from(10_000u64));
    assert_eq!(spend_change.revealed_delta, "10000");
}

// The vault substate in the finalized diff is the authoritative post-transaction revealed balance: the
// wallet's revealed lock is only a reservation, and a transaction may withdraw less than was locked (e.g.
// only the fee). The finalize record and the wallet vault must both follow the substate, or the wallet
// balance diverges from chain and the next transaction's row absorbs the difference.
#[test]
fn lock_finalize_records_revealed_movement_from_diff_not_lock_amount() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(6);
    let account = account_address();
    let transaction = build_transaction(13);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::new(1),
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::from(5_000_000u64),
        revealed_balance: Amount::from(2_000_000u64),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.vaults_lock_revealed_funds(lock_id, &stealth_vault, Amount::from(1_000_255u64))
        .unwrap();

    // The transaction only moves the fee out of the vault's revealed balance.
    let mut diff = SubstateDiff::new();
    diff.up(
        SubstateId::Vault(stealth_vault),
        Substate::new(
            SubstateVersion::new(2),
            Vault::new(ResourceContainer::stealth(stealth_resource, Amount::from(1_999_745u64))),
        ),
    );
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    let change = &page.changes[0];
    assert_eq!(change.source, BalanceChangeSource::Transaction { transaction_id });
    assert_eq!(change.vault_address, Some(stealth_vault));
    assert_eq!(change.revealed_before, Amount::from(2_000_000u64));
    assert_eq!(change.revealed_after, Amount::from(1_999_745u64));
    assert_eq!(change.revealed_delta, "-255");
    let vault = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(vault.revealed_balance, Amount::from(1_999_745u64));
    assert_eq!(vault.vault_version, SubstateVersion::new(2));
}

// The unique (account, resource, transaction) index spans both key shapes: when a transaction's effect is
// first recorded as a vault-less row, a later vault-keyed record of the same transaction (the account
// refresh after the vault appears) must fill its untouched balance dimension on that row rather than being
// dropped — while a re-statement of an already-recorded dimension is a replay and must not modify it.
#[test]
fn same_transaction_vault_record_fills_dimension_on_no_vault_row() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let new_vault = vault_address(5);
    let account = account_address();
    let transaction = build_transaction(12);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    // Finalize records the confidential spend before the wallet knows the transaction created a vault.
    assert!(
        tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account,
                vault_address: None,
                vault_version: None,
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::zero(),
                confidential_before: Amount::from(1_000_000u64),
                confidential_after: Amount::from(989_000u64),
            },
            BalanceChangeSource::Transaction { transaction_id },
        )
        .unwrap()
    );
    // The account refresh then records the revealed deposit against the new vault.
    assert!(
        tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account,
                vault_address: Some(new_vault),
                vault_version: Some(SubstateVersion::ZERO),
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::from(10_000u64),
                confidential_before: Amount::from(989_000u64),
                confidential_after: Amount::from(989_000u64),
            },
            BalanceChangeSource::Transaction { transaction_id },
        )
        .unwrap()
    );
    // A replayed vault-keyed re-statement of the confidential dimension must not modify the row.
    assert!(
        !tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account,
                vault_address: Some(new_vault),
                vault_version: Some(SubstateVersion::new(1)),
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::zero(),
                revealed_after: Amount::zero(),
                confidential_before: Amount::from(1_000_000u64),
                confidential_after: Amount::from(500u64),
            },
            BalanceChangeSource::Transaction { transaction_id },
        )
        .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    let change = &page.changes[0];
    assert_eq!(change.vault_address, None);
    assert_eq!(change.confidential_delta, "-11000");
    assert_eq!(change.revealed_delta, "10000");
}

// A transaction output for the sender that is only discovered after the finalize record (it is not held by
// the lock) extends the same transaction row's after-balances, so the row holds the transaction's net
// effect and the scanner has nothing left to record.
#[test]
fn same_transaction_no_vault_records_merge_into_net_effect() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let account = account_address();
    let transaction = build_transaction(11);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let snapshot = |revealed: (u64, u64), confidential: (u64, u64)| BalanceChangeSnapshot {
        account_address: account,
        vault_address: None,
        vault_version: None,
        resource_address: stealth_resource,
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
        revealed_before: Amount::from(revealed.0),
        revealed_after: Amount::from(revealed.1),
        confidential_before: Amount::from(confidential.0),
        confidential_after: Amount::from(confidential.1),
    };

    // Lock-finalize records the spend before the transaction's output to self is discovered.
    assert!(
        tx.balance_changes_insert(
            snapshot((0, 0), (1_000_000, 900_000)),
            BalanceChangeSource::Transaction { transaction_id }
        )
        .unwrap()
    );
    // The discovered output extends the row to the transaction's net effect.
    assert!(
        tx.balance_changes_insert(snapshot((0, 0), (900_000, 989_343)), BalanceChangeSource::Transaction {
            transaction_id
        })
        .unwrap()
    );
    // A re-derivation of the same balances is a no-op.
    assert!(
        !tx.balance_changes_insert(snapshot((0, 0), (989_343, 989_343)), BalanceChangeSource::Transaction {
            transaction_id
        })
        .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    let change = &page.changes[0];
    assert_eq!(change.confidential_before, Amount::from(1_000_000u64));
    assert_eq!(change.confidential_after, Amount::from(989_343u64));
    assert_eq!(change.confidential_delta, "-10657");
    drop(tx);

    // A record that returns the balance to its starting point nets the row to zero and removes it.
    let mut tx = store.create_write_tx().unwrap();
    assert!(
        tx.balance_changes_insert(
            snapshot((0, 0), (989_343, 1_000_000)),
            BalanceChangeSource::Transaction { transaction_id }
        )
        .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 0);
}

#[test]
fn history_keeps_snapshot_metadata_after_live_rows_are_changed_or_deleted() {
    let path = temporary_database_path();
    let (store, first_vault, _, _, _) = setup_store_at(&path);
    record_change(
        &store,
        first_vault,
        SubstateVersion::new(1),
        Amount::from(100u64),
        Amount::zero(),
        BalanceChangeSource::Scan,
    );
    drop(store);

    let mut connection = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    sql_query("UPDATE vaults SET token_symbol = 'CHANGED', divisibility = 9")
        .execute(&mut connection)
        .unwrap();
    drop(connection);

    let store = SqliteWalletStore::try_open(&path).unwrap();
    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.changes[0].token_symbol.as_deref(), Some("COIN"));
    assert_eq!(page.changes[0].divisibility, 6);
    drop(tx);
    drop(store);

    let mut connection = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    sql_query("PRAGMA foreign_keys = ON").execute(&mut connection).unwrap();
    sql_query("DELETE FROM vaults").execute(&mut connection).unwrap();
    sql_query("DELETE FROM accounts").execute(&mut connection).unwrap();
    drop(connection);

    let store = SqliteWalletStore::try_open(&path).unwrap();
    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account_address(), 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.changes[0].vault_address, Some(first_vault));
    drop(tx);
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_stealth_spend_records_the_latest_version_it_took_down() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let account = account_address();
    let transaction = build_transaction(9);

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();
    let spent = stealth_output(account, stealth_resource, 1_000, 7, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&spent).unwrap();
    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction.calculate_id()).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&spent.commitment], lock_id)
        .unwrap();
    let mut diff = SubstateDiff::new();
    diff.down(SubstateId::Utxo(spent.to_utxo_address()), SubstateVersion::new(2));
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();

    let stored = tx
        .stealth_outputs_get_by_commitment(&stealth_resource, &spent.commitment)
        .unwrap();
    assert_eq!(stored.status, OutputStatus::Spent);
    assert_eq!(stored.spent_version, Some(SubstateVersion::new(2)));

    tx.stealth_outputs_record_spent_version(&spent.to_utxo_address(), SubstateVersion::new(1))
        .unwrap();
    let stored = tx
        .stealth_outputs_get_by_commitment(&stealth_resource, &spent.commitment)
        .unwrap();
    assert_eq!(
        stored.spent_version,
        Some(SubstateVersion::new(2)),
        "an earlier version does not replace it"
    );
}

#[test]
fn lock_finalize_records_revealed_spends_across_multiple_vaults() {
    let (store, first_vault, _, first_resource, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(6);
    let account = account_address();
    let transaction = build_transaction(14);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_update(
        first_vault,
        SubstateVersion::new(1),
        Amount::from(10_000u64),
        Amount::zero(),
    )
    .unwrap();
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::new(1),
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::zero(),
        revealed_balance: Amount::from(50_000u64),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.vaults_lock_revealed_funds(lock_id, &first_vault, Amount::from(500u64))
        .unwrap();
    tx.vaults_lock_revealed_funds(lock_id, &stealth_vault, Amount::from(12_000u64))
        .unwrap();

    let mut diff = SubstateDiff::new();
    diff.up(
        SubstateId::Vault(first_vault),
        Substate::new(
            SubstateVersion::new(2),
            Vault::new(ResourceContainer::public_fungible(
                first_resource,
                Amount::from(9_750u64),
            )),
        ),
    );
    diff.up(
        SubstateId::Vault(stealth_vault),
        Substate::new(
            SubstateVersion::new(2),
            Vault::new(ResourceContainer::stealth(stealth_resource, Amount::from(38_000u64))),
        ),
    );
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let first_vault_after = tx.vaults_get(&first_vault).unwrap();
    assert_eq!(first_vault_after.revealed_balance, Amount::from(9_750u64));
    assert_eq!(first_vault_after.locked_revealed_balance, Amount::zero());

    let stealth_vault_after = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(stealth_vault_after.revealed_balance, Amount::from(38_000u64));
    assert_eq!(stealth_vault_after.locked_revealed_balance, Amount::zero());

    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, None, Some(&transaction_id), None)
        .unwrap();
    assert_eq!(page.total, 2);
    let first_change = page
        .changes
        .iter()
        .find(|c| c.vault_address == Some(first_vault))
        .unwrap();
    assert_eq!(first_change.revealed_before, Amount::from(10_000u64));
    assert_eq!(first_change.revealed_after, Amount::from(9_750u64));
    let stealth_change = page
        .changes
        .iter()
        .find(|c| c.vault_address == Some(stealth_vault))
        .unwrap();
    assert_eq!(stealth_change.revealed_before, Amount::from(50_000u64));
    assert_eq!(stealth_change.revealed_after, Amount::from(38_000u64));
    drop(tx);

    // An unlinked lock (no transaction_id or diff entry) relies solely on the per-vault deduction loop in
    // `vaults_finalized_locked_revealed_funds`.
    let mut tx = store.create_write_tx().unwrap();
    let unlinked_lock = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.vaults_lock_revealed_funds(unlinked_lock, &first_vault, Amount::from(750u64))
        .unwrap();
    tx.vaults_lock_revealed_funds(unlinked_lock, &stealth_vault, Amount::from(8_000u64))
        .unwrap();
    tx.locks_unlock_finalized(unlinked_lock, &SubstateDiff::new()).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let first_vault_unlinked = tx.vaults_get(&first_vault).unwrap();
    assert_eq!(first_vault_unlinked.revealed_balance, Amount::from(9_000u64));
    assert_eq!(first_vault_unlinked.locked_revealed_balance, Amount::zero());

    let stealth_vault_unlinked = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(stealth_vault_unlinked.revealed_balance, Amount::from(30_000u64));
    assert_eq!(stealth_vault_unlinked.locked_revealed_balance, Amount::zero());
}

#[test]
fn stealth_outputs_lock_many_and_smallest_enforce_lock_existence_spendability_and_no_partial_mutation() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let account = account_address();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);

    let valid_on_chain = stealth_output(account, stealth_resource, 50, 10, OutputStatus::Unspent, None);
    let mut unspent_off_chain = stealth_output(account, stealth_resource, 10, 11, OutputStatus::Unspent, None);
    unspent_off_chain.is_on_chain = false;
    let spent_output = stealth_output(account, stealth_resource, 20, 12, OutputStatus::Spent, None);
    let mut frozen_output = stealth_output(account, stealth_resource, 30, 13, OutputStatus::Unspent, None);
    frozen_output.is_frozen = true;
    let mut view_only_output = stealth_output(account, stealth_resource, 40, 14, OutputStatus::Unspent, None);
    view_only_output.owner_key_id = None;

    let other_lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();

    let same_lock_unconfirmed = stealth_output(
        account,
        stealth_resource,
        60,
        15,
        OutputStatus::LockedUnconfirmed,
        Some(lock_id),
    );
    let other_lock_unconfirmed = stealth_output(
        account,
        stealth_resource,
        70,
        16,
        OutputStatus::LockedUnconfirmed,
        Some(other_lock_id),
    );

    for output in [
        &valid_on_chain,
        &unspent_off_chain,
        &spent_output,
        &frozen_output,
        &view_only_output,
        &same_lock_unconfirmed,
        &other_lock_unconfirmed,
    ] {
        tx.stealth_outputs_insert(output).unwrap();
    }

    // Non-existent lock_id must fail with NotFound("lock")
    let bogus_lock: WalletLockId = 999_999;
    assert!(matches!(
        tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&valid_on_chain.commitment], bogus_lock),
        Err(WalletStorageError::NotFound { entity, .. }) if entity == "lock"
    ));

    // Unspent off-chain outputs must be excluded from get_unspent_for_spending
    let spendable = tx
        .stealth_outputs_get_unspent_for_spending(&account, &stealth_resource, lock_id)
        .unwrap();
    let spendable_commitments: HashSet<_> = spendable.iter().map(|o| o.commitment).collect();
    assert_eq!(
        spendable_commitments,
        HashSet::from([valid_on_chain.commitment, same_lock_unconfirmed.commitment])
    );

    // Rejecting a batch containing an ineligible output must not partially lock the valid output in the batch
    for ineligible in [
        &unspent_off_chain.commitment,
        &spent_output.commitment,
        &frozen_output.commitment,
        &view_only_output.commitment,
        &other_lock_unconfirmed.commitment,
    ] {
        assert!(matches!(
            tx.stealth_outputs_lock_many_for_account(
                &account,
                &stealth_resource,
                &[&valid_on_chain.commitment, ineligible],
                lock_id,
            ),
            Err(WalletStorageError::NotFound { entity, .. }) if entity == "stealth_output"
        ));
    }

    let valid_after = stealth_output_by_commitment(&mut *tx, valid_on_chain.commitment);
    let spent_after = stealth_output_by_commitment(&mut *tx, spent_output.commitment);
    assert_eq!(valid_after.status, OutputStatus::Unspent);
    assert_eq!(valid_after.lock_id, None);
    assert_eq!(spent_after.status, OutputStatus::Spent);

    // stealth_outputs_lock_smallest_amount skips the smaller (value=10) off-chain Unspent output and locks value=50
    let smallest = tx
        .stealth_outputs_lock_smallest_amount(&account, &stealth_resource, other_lock_id)
        .unwrap();
    assert_eq!(smallest.commitment, valid_on_chain.commitment);
    tx.locks_release(other_lock_id).unwrap();

    // Locking both eligible outputs (on-chain Unspent + same-lock LockedUnconfirmed) succeeds
    tx.stealth_outputs_lock_many_for_account(
        &account,
        &stealth_resource,
        &[&valid_on_chain.commitment, &same_lock_unconfirmed.commitment],
        lock_id,
    )
    .unwrap();
    let locked = tx.stealth_outputs_get_locked_by_lock_id(lock_id).unwrap();
    assert_eq!(locked.len(), 2);
    assert!(locked.iter().all(|o| o.status == OutputStatus::LockedForSpend));
    tx.commit().unwrap();
}

#[test]
fn vaults_insert_update_and_get_round_trip_high_bit_substate_version_and_reject_negative_divisibility() {
    let path = temporary_database_path();
    let (store, _, _, first_resource, _) = setup_store_at(&path);
    let account = account_address();
    let high_vault = vault_address(99);
    let high_version = SubstateVersion::new(u64::MAX - 1);

    let mut tx = store.create_write_tx().unwrap();
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: high_vault,
        vault_version: high_version,
        resource_address: first_resource,
        resource_type: ResourceType::Fungible,
        revealed_balance: Amount::from(100u64),
        locked_revealed_balance: Amount::ZERO,
        confidential_balance: Amount::ZERO,
        token_symbol: Some("COIN".to_string()),
        divisibility: 6,
    })
    .unwrap();

    let loaded = tx.vaults_get(&high_vault).unwrap();
    assert_eq!(loaded.vault_version, high_version);
    assert_eq!(loaded.divisibility, 6);

    let max_version = SubstateVersion::new(u64::MAX);
    tx.vaults_update(high_vault, max_version, Amount::from(250u64), Amount::ZERO)
        .unwrap();
    let updated = tx.vaults_get(&high_vault).unwrap();
    assert_eq!(updated.vault_version, max_version);
    assert_eq!(updated.revealed_balance, Amount::from(250u64));
    tx.commit().unwrap();
    drop(store);

    // Negative divisibility in the database must fail decoding rather than wrapping via `as u32`
    let mut connection = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    sql_query("UPDATE vaults SET divisibility = -1")
        .execute(&mut connection)
        .unwrap();
    drop(connection);

    let store = SqliteWalletStore::try_open(&path).unwrap();
    let mut tx = store.create_read_tx().unwrap();
    assert!(matches!(
        tx.vaults_get(&high_vault),
        Err(WalletStorageError::DecodingError {
            item: "vault.divisibility",
            ..
        })
    ));
    drop(tx);
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn finalize_confirms_unconfirmed_output_relocked_for_spend_via_lock_many() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(3);
    let account = account_address();
    let transaction = build_transaction(41);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::ZERO,
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::from(1_000u64),
        revealed_balance: Amount::zero(),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let fee_input = stealth_output(account, stealth_resource, 1_000, 41, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&fee_input).unwrap();
    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&fee_input.commitment], lock_id)
        .unwrap();

    // Fee statement creates change as LockedUnconfirmed, then main statement locks it under the same lock_id.
    let fee_change = stealth_output(
        account,
        stealth_resource,
        900,
        42,
        OutputStatus::LockedUnconfirmed,
        Some(lock_id),
    );
    tx.stealth_outputs_insert(&fee_change).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&fee_change.commitment], lock_id)
        .unwrap();

    // Main intent fails (`AcceptFeeRejectRest`): fee_diff downs fee_input and ups fee_change only.
    let mut fee_diff = SubstateDiff::new();
    fee_diff.down(SubstateId::Utxo(fee_input.to_utxo_address()), SubstateVersion::ZERO);
    fee_diff.up(
        SubstateId::Utxo(fee_change.to_utxo_address()),
        live_utxo_substate(&fee_change),
    );

    tx.locks_unlock_finalized(lock_id, &fee_diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let unspent = tx
        .stealth_outputs_get_unspent_by_account(&account, Some(&stealth_resource), true)
        .unwrap();
    assert_eq!(unspent.len(), 1);
    assert_eq!(unspent[0].commitment, fee_change.commitment);
    assert_eq!(unspent[0].value, 900);
    let vault = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(vault.confidential_balance, Amount::from(900u64));
}

#[test]
fn finalize_confirms_unconfirmed_output_relocked_via_lock_smallest_amount() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(3);
    let account = account_address();
    let transaction = build_transaction(43);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::ZERO,
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::from(1_000u64),
        revealed_balance: Amount::zero(),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let fee_input = stealth_output(account, stealth_resource, 1_000, 43, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&fee_input).unwrap();
    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&fee_input.commitment], lock_id)
        .unwrap();

    let fee_change = stealth_output(
        account,
        stealth_resource,
        850,
        44,
        OutputStatus::LockedUnconfirmed,
        Some(lock_id),
    );
    tx.stealth_outputs_insert(&fee_change).unwrap();
    let locked = tx
        .stealth_outputs_lock_smallest_amount(&account, &stealth_resource, lock_id)
        .unwrap();
    assert_eq!(locked.commitment, fee_change.commitment);

    let mut fee_diff = SubstateDiff::new();
    fee_diff.down(SubstateId::Utxo(fee_input.to_utxo_address()), SubstateVersion::ZERO);
    fee_diff.up(
        SubstateId::Utxo(fee_change.to_utxo_address()),
        live_utxo_substate(&fee_change),
    );

    tx.locks_unlock_finalized(lock_id, &fee_diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let unspent = tx
        .stealth_outputs_get_unspent_by_account(&account, Some(&stealth_resource), true)
        .unwrap();
    assert_eq!(unspent.len(), 1);
    assert_eq!(unspent[0].commitment, fee_change.commitment);
    assert_eq!(unspent[0].value, 850);
    let vault = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(vault.confidential_balance, Amount::from(850u64));
}

#[test]
fn lock_finalize_restores_revealed_balance_when_diff_has_net_zero_change() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(6);
    let account = account_address();
    let transaction = build_transaction(15);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::new(1),
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::from(5_000_000u64),
        revealed_balance: Amount::from(2_000_000u64),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.vaults_lock_revealed_funds(lock_id, &stealth_vault, Amount::from(500_000u64))
        .unwrap();

    let mut diff = SubstateDiff::new();
    diff.up(
        SubstateId::Vault(stealth_vault),
        Substate::new(
            SubstateVersion::new(2),
            Vault::new(ResourceContainer::stealth(stealth_resource, Amount::from(2_000_000u64))),
        ),
    );
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 0);
    let vault = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(vault.revealed_balance, Amount::from(2_000_000u64));
    assert_eq!(vault.locked_revealed_balance, Amount::zero());
    assert_eq!(vault.vault_version, SubstateVersion::new(2));
}

#[test]
fn lock_finalize_restores_revealed_balance_when_locked_vault_is_absent_from_diff() {
    let (store, first_vault, _, first_resource, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(6);
    let account = account_address();
    let transaction = build_transaction(16);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_update(
        first_vault,
        SubstateVersion::new(1),
        Amount::from(10_000u64),
        Amount::zero(),
    )
    .unwrap();
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::new(1),
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::zero(),
        revealed_balance: Amount::from(2_000_000u64),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_id, transaction_id).unwrap();
    tx.vaults_lock_revealed_funds(lock_id, &first_vault, Amount::from(1_000u64))
        .unwrap();
    tx.vaults_lock_revealed_funds(lock_id, &stealth_vault, Amount::from(500_000u64))
        .unwrap();

    // Only `first_vault` is mutated on-chain (e.g. OnlyFeeAccepted); `stealth_vault` is untouched.
    let mut diff = SubstateDiff::new();
    diff.up(
        SubstateId::Vault(first_vault),
        Substate::new(
            SubstateVersion::new(2),
            Vault::new(ResourceContainer::stealth(first_resource, Amount::from(9_750u64))),
        ),
    );
    tx.locks_unlock_finalized(lock_id, &diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.changes[0].vault_address, Some(first_vault));
    assert_eq!(page.changes[0].revealed_delta, "-250");

    let stealth_after = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(stealth_after.revealed_balance, Amount::from(2_000_000u64));
    assert_eq!(stealth_after.locked_revealed_balance, Amount::zero());
    assert_eq!(stealth_after.vault_version, SubstateVersion::new(1));
}

#[test]
fn multi_lock_finalize_merges_vault_backed_stealth_spends() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(3);
    let account = account_address();
    let transaction = build_transaction(31);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::ZERO,
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::from(1_000u64),
        revealed_balance: Amount::from(100u64),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();
    tx.substates_upsert_root(
        VersionedSubstateIdRef::new(&SubstateId::Component(account), SubstateVersion::new(1)),
        HashSet::new(),
        None,
        None,
    )
    .unwrap();
    tx.substates_upsert_child(
        &SubstateId::Component(account),
        VersionedSubstateIdRef::new(&SubstateId::Vault(stealth_vault), SubstateVersion::new(1)),
        HashSet::new(),
    )
    .unwrap();

    let spent = stealth_output(account, stealth_resource, 1_000, 31, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&spent).unwrap();
    let lock_1 = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_1, transaction_id).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&spent.commitment], lock_1)
        .unwrap();

    let lock_2 = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_2, transaction_id).unwrap();
    let change = stealth_output(
        account,
        stealth_resource,
        400,
        32,
        OutputStatus::LockedUnconfirmed,
        Some(lock_2),
    );
    tx.stealth_outputs_insert(&change).unwrap();

    let mut diff = SubstateDiff::new();
    diff.down(SubstateId::Utxo(spent.to_utxo_address()), SubstateVersion::ZERO);
    diff.up(SubstateId::Utxo(change.to_utxo_address()), live_utxo_substate(&change));
    diff.up(
        SubstateId::Vault(stealth_vault),
        Substate::new(
            SubstateVersion::new(1),
            Vault::new(ResourceContainer::stealth(stealth_resource, Amount::from(100u64))),
        ),
    );

    tx.locks_unlock_finalized(lock_1, &diff).unwrap();
    tx.locks_unlock_finalized(lock_2, &diff).unwrap();

    // A stale replay on the same (vault, version, transaction) starting from the old balance must remain a no-op.
    assert!(
        !tx.balance_changes_insert(
            BalanceChangeSnapshot {
                account_address: account,
                vault_address: Some(stealth_vault),
                vault_version: Some(SubstateVersion::new(1)),
                resource_address: stealth_resource,
                token_symbol: Some("STEALTH".to_string()),
                divisibility: 6,
                revealed_before: Amount::from(100u64),
                revealed_after: Amount::from(100u64),
                confidential_before: Amount::from(1_000u64),
                confidential_after: Amount::zero(),
            },
            BalanceChangeSource::Transaction { transaction_id },
        )
        .unwrap()
    );
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    let row = &page.changes[0];
    assert_eq!(row.vault_address, Some(stealth_vault));
    assert_eq!(row.confidential_before, Amount::from(1_000u64));
    assert_eq!(row.confidential_after, Amount::from(400u64));
    assert_eq!(row.confidential_delta, "-600");
    let vault = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(vault.confidential_balance, Amount::from(400u64));
}

#[test]
fn multi_lock_finalize_deletes_net_zero_vault_backed_stealth_row() {
    let (store, _, _, _, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(3);
    let account = account_address();
    let transaction = build_transaction(33);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::ZERO,
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::from(1_000u64),
        revealed_balance: Amount::from(100u64),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();
    tx.substates_upsert_root(
        VersionedSubstateIdRef::new(&SubstateId::Component(account), SubstateVersion::new(1)),
        HashSet::new(),
        None,
        None,
    )
    .unwrap();
    tx.substates_upsert_child(
        &SubstateId::Component(account),
        VersionedSubstateIdRef::new(&SubstateId::Vault(stealth_vault), SubstateVersion::new(1)),
        HashSet::new(),
    )
    .unwrap();

    let spent = stealth_output(account, stealth_resource, 1_000, 33, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&spent).unwrap();
    let lock_1 = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_1, transaction_id).unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&spent.commitment], lock_1)
        .unwrap();

    let lock_2 = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_2, transaction_id).unwrap();
    let change = stealth_output(
        account,
        stealth_resource,
        1_000,
        34,
        OutputStatus::LockedUnconfirmed,
        Some(lock_2),
    );
    tx.stealth_outputs_insert(&change).unwrap();

    let mut diff = SubstateDiff::new();
    diff.down(SubstateId::Utxo(spent.to_utxo_address()), SubstateVersion::ZERO);
    diff.up(SubstateId::Utxo(change.to_utxo_address()), live_utxo_substate(&change));
    diff.up(
        SubstateId::Vault(stealth_vault),
        Substate::new(
            SubstateVersion::new(1),
            Vault::new(ResourceContainer::stealth(stealth_resource, Amount::from(100u64))),
        ),
    );

    tx.locks_unlock_finalized(lock_1, &diff).unwrap();
    tx.locks_unlock_finalized(lock_2, &diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&stealth_resource), None, None)
        .unwrap();
    assert_eq!(page.total, 0);
    let vault = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(vault.confidential_balance, Amount::from(1_000u64));
}

#[test]
fn multi_lock_finalize_merges_revealed_spends_on_same_vault_without_underflow() {
    let (store, first_vault, second_vault, first_resource, _) = setup_store();
    let account = account_address();
    let transaction = build_transaction(35);
    let transaction_id = transaction.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    tx.vaults_update(
        first_vault,
        SubstateVersion::new(1),
        Amount::from(1_000u64),
        Amount::zero(),
    )
    .unwrap();
    tx.vaults_update(
        second_vault,
        SubstateVersion::new(1),
        Amount::from(1_000u64),
        Amount::zero(),
    )
    .unwrap();
    tx.transactions_insert(&transaction, None, &[account], false).unwrap();

    let lock_1 = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_1, transaction_id).unwrap();
    tx.vaults_lock_revealed_funds(lock_1, &first_vault, Amount::from(300u64))
        .unwrap();
    tx.vaults_lock_revealed_funds(lock_1, &second_vault, Amount::from(200u64))
        .unwrap();

    let lock_2 = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_2, transaction_id).unwrap();
    tx.vaults_lock_revealed_funds(lock_2, &first_vault, Amount::from(600u64))
        .unwrap();
    tx.vaults_lock_revealed_funds(lock_2, &second_vault, Amount::from(700u64))
        .unwrap();

    // `first_vault` ends at 150 (< lock_2's 600 reservation), while `second_vault` is omitted from the diff.
    let mut diff = SubstateDiff::new();
    diff.up(
        SubstateId::Vault(first_vault),
        Substate::new(
            SubstateVersion::new(2),
            Vault::new(ResourceContainer::public_fungible(first_resource, Amount::from(150u64))),
        ),
    );

    tx.locks_unlock_finalized(lock_1, &diff).unwrap();
    tx.locks_unlock_finalized(lock_2, &diff).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let first_after = tx.vaults_get(&first_vault).unwrap();
    assert_eq!(first_after.revealed_balance, Amount::from(150u64));
    assert_eq!(first_after.locked_revealed_balance, Amount::zero());
    assert_eq!(first_after.vault_version, SubstateVersion::new(2));

    let second_after = tx.vaults_get(&second_vault).unwrap();
    assert_eq!(second_after.revealed_balance, Amount::from(1_000u64));
    assert_eq!(second_after.locked_revealed_balance, Amount::zero());
    assert_eq!(second_after.vault_version, SubstateVersion::new(1));

    let page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, None, None, None)
        .unwrap();
    assert_eq!(page.total, 1);
    let row = &page.changes[0];
    assert_eq!(row.source, BalanceChangeSource::Transaction { transaction_id });
    assert_eq!(row.vault_address, Some(first_vault));
    assert_eq!(row.revealed_before, Amount::from(1_000u64));
    assert_eq!(row.revealed_after, Amount::from(150u64));
    assert_eq!(row.revealed_delta, "-850");
}

#[test]
#[allow(clippy::too_many_lines)]
fn lock_finalize_after_account_refresh_attributes_scan_and_preserves_newer_vault_version() {
    let (store, first_vault, _, first_resource, _) = setup_store();
    let stealth_resource = resource_address(3);
    let stealth_vault = vault_address(6);
    let account = account_address();
    let tx_1 = build_transaction(36);
    let tx_1_id = tx_1.calculate_id();
    let tx_2 = build_transaction(37);
    let tx_2_id = tx_2.calculate_id();

    let mut tx = store.create_write_tx().unwrap();
    upsert_stealth_resource(&mut tx, &stealth_resource);
    tx.vaults_update(
        first_vault,
        SubstateVersion::new(1),
        Amount::from(1_000u64),
        Amount::zero(),
    )
    .unwrap();
    tx.vaults_insert(VaultModel {
        account_address: account,
        id: stealth_vault,
        vault_version: SubstateVersion::new(1),
        resource_address: stealth_resource,
        resource_type: ResourceType::Stealth,
        confidential_balance: Amount::from(500u64),
        revealed_balance: Amount::from(400u64),
        locked_revealed_balance: Amount::zero(),
        token_symbol: Some("STEALTH".to_string()),
        divisibility: 6,
    })
    .unwrap();
    tx.substates_upsert_root(
        VersionedSubstateIdRef::new(&SubstateId::Component(account), SubstateVersion::new(1)),
        HashSet::new(),
        None,
        None,
    )
    .unwrap();
    tx.substates_upsert_child(
        &SubstateId::Component(account),
        VersionedSubstateIdRef::new(&SubstateId::Vault(stealth_vault), SubstateVersion::new(1)),
        HashSet::new(),
    )
    .unwrap();
    tx.transactions_insert(&tx_1, None, &[account], false).unwrap();
    tx.transactions_insert(&tx_2, None, &[account], false).unwrap();

    let lock_1 = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_1, tx_1_id).unwrap();
    tx.vaults_lock_revealed_funds(lock_1, &first_vault, Amount::from(800u64))
        .unwrap();
    tx.commit().unwrap();

    // Account refresh observes tx_1's post-spend vault (v2, balance = 200 < 800 locked) before lock_1 finalizes.
    record_change(
        &store,
        first_vault,
        SubstateVersion::new(2),
        Amount::from(200u64),
        Amount::zero(),
        BalanceChangeSource::Scan,
    );

    let mut diff_1 = SubstateDiff::new();
    diff_1.up(
        SubstateId::Vault(first_vault),
        Substate::new(
            SubstateVersion::new(2),
            Vault::new(ResourceContainer::public_fungible(first_resource, Amount::from(200u64))),
        ),
    );
    let mut tx = store.create_write_tx().unwrap();
    tx.locks_unlock_finalized(lock_1, &diff_1).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let v2_vault = tx.vaults_get(&first_vault).unwrap();
    assert_eq!(v2_vault.revealed_balance, Amount::from(200u64));
    assert_eq!(v2_vault.locked_revealed_balance, Amount::zero());
    assert_eq!(v2_vault.vault_version, SubstateVersion::new(2));
    let tx_1_page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&first_resource), Some(&tx_1_id), None)
        .unwrap();
    assert_eq!(tx_1_page.total, 1);
    assert_eq!(tx_1_page.changes[0].revealed_delta, "-800");
    drop(tx);

    // Next, tx_2 locks revealed funds on `first_vault` and a stealth output on `stealth_vault`, then scans advance both
    // vaults to v3 (tx_2's version) and v4 (a subsequent deposit) before tx_2 finalizes.
    let mut tx = store.create_write_tx().unwrap();
    let spent = stealth_output(account, stealth_resource, 500, 37, OutputStatus::Unspent, None);
    tx.stealth_outputs_insert(&spent).unwrap();
    let lock_2 = tx.locks_create(None, LockOwner::Wallet).unwrap();
    tx.locks_link_transaction(lock_2, tx_2_id).unwrap();
    tx.vaults_lock_revealed_funds(lock_2, &first_vault, Amount::from(150u64))
        .unwrap();
    tx.stealth_outputs_lock_many_for_account(&account, &stealth_resource, &[&spent.commitment], lock_2)
        .unwrap();
    tx.commit().unwrap();

    record_change(
        &store,
        first_vault,
        SubstateVersion::new(3),
        Amount::from(50u64),
        Amount::zero(),
        BalanceChangeSource::Scan,
    );
    record_change(
        &store,
        first_vault,
        SubstateVersion::new(4),
        Amount::from(1_200u64),
        Amount::zero(),
        BalanceChangeSource::Scan,
    );
    record_change(
        &store,
        stealth_vault,
        SubstateVersion::new(4),
        Amount::from(900u64),
        Amount::from(500u64),
        BalanceChangeSource::Scan,
    );

    let mut diff_2 = SubstateDiff::new();
    diff_2.up(
        SubstateId::Vault(first_vault),
        Substate::new(
            SubstateVersion::new(3),
            Vault::new(ResourceContainer::public_fungible(first_resource, Amount::from(50u64))),
        ),
    );
    diff_2.down(SubstateId::Utxo(spent.to_utxo_address()), SubstateVersion::ZERO);
    diff_2.up(
        SubstateId::Vault(stealth_vault),
        Substate::new(
            SubstateVersion::new(3),
            Vault::new(ResourceContainer::stealth(stealth_resource, Amount::from(400u64))),
        ),
    );

    let mut tx = store.create_write_tx().unwrap();
    tx.locks_unlock_finalized(lock_2, &diff_2).unwrap();
    tx.commit().unwrap();

    let mut tx = store.create_read_tx().unwrap();
    let first_after = tx.vaults_get(&first_vault).unwrap();
    assert_eq!(first_after.vault_version, SubstateVersion::new(4));
    assert_eq!(first_after.revealed_balance, Amount::from(1_200u64));
    assert_eq!(first_after.locked_revealed_balance, Amount::zero());

    let stealth_after = tx.vaults_get(&stealth_vault).unwrap();
    assert_eq!(stealth_after.vault_version, SubstateVersion::new(4));
    assert_eq!(stealth_after.revealed_balance, Amount::from(900u64));
    assert_eq!(stealth_after.confidential_balance, Amount::zero());

    let tx_2_first_page = tx
        .balance_changes_get_page_by_account(&account, 0, 10, Some(&first_resource), Some(&tx_2_id), None)
        .unwrap();
    assert_eq!(tx_2_first_page.total, 1);
    assert_eq!(tx_2_first_page.changes[0].revealed_delta, "-150");
}
