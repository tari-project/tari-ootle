// Copyright 2022 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause
#[macro_use]
extern crate diesel;

mod database_file;
mod models;
mod reader;
mod schema;
mod serialization;
mod writer;

use std::{
    fmt::{Debug, Formatter},
    fs::create_dir_all,
    path::Path,
    sync::{Arc, Mutex},
};

use diesel::{Connection, RunQueryDsl, SqliteConnection, sql_query};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use tari_ootle_wallet_sdk::storage::{ReadableWalletStore, WalletStorageError, WriteableWalletStore};

pub use crate::database_file::move_database;
use crate::{reader::ReadTransaction, writer::WriteTransaction};

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("./migrations");

#[derive(Clone)]
pub struct SqliteWalletStore {
    // MUTEX: required to make Sync
    connection: Arc<Mutex<SqliteConnection>>,
}

impl SqliteWalletStore {
    pub fn try_open<P: AsRef<Path>>(path: P) -> Result<Self, WalletStorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            create_dir_all(parent).map_err(|e| WalletStorageError::general("create_dir_all", e))?;
        }

        let database_url = path
            .to_str()
            .ok_or_else(|| WalletStorageError::general("try_open", "database path is not valid UTF-8"))?;
        let mut connection =
            SqliteConnection::establish(database_url).map_err(|e| WalletStorageError::general("connect", e))?;

        // WAL with synchronous = FULL keeps every commit durable across power loss at one fsync of the log per commit.
        for pragma in [
            "PRAGMA foreign_keys = ON;",
            "PRAGMA journal_mode = WAL;",
            "PRAGMA synchronous = FULL;",
        ] {
            sql_query(pragma)
                .execute(&mut connection)
                .map_err(|source| WalletStorageError::general("set pragma", source))?;
        }

        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    pub fn run_migrations(&self) -> Result<(), WalletStorageError> {
        let mut conn = self.connection.lock().unwrap();
        conn.run_pending_migrations(MIGRATIONS)
            .map_err(|source| WalletStorageError::general("migrate", source))?;

        Ok(())
    }

    /// Copies every commit in the write-ahead log into the database file and empties the log, so that the database
    /// file alone holds the wallet. Fails if another connection to the database, such as a `sqlite3` shell, keeps the
    /// checkpoint from completing.
    pub fn checkpoint(&self) -> Result<(), WalletStorageError> {
        #[derive(QueryableByName)]
        struct WalCheckpoint {
            #[diesel(sql_type = diesel::sql_types::Integer)]
            busy: i32,
        }

        let mut conn = self.connection.lock().unwrap();
        let result = sql_query("PRAGMA wal_checkpoint(TRUNCATE);")
            .get_result::<WalCheckpoint>(&mut *conn)
            .map_err(|source| WalletStorageError::general("checkpoint", source))?;
        if result.busy != 0 {
            return Err(WalletStorageError::general(
                "checkpoint",
                "another connection to the database kept the checkpoint from completing",
            ));
        }
        Ok(())
    }
}

impl ReadableWalletStore for SqliteWalletStore {
    type ReadTransaction<'a> = ReadTransaction<'a>;

    fn create_read_tx(&self) -> Result<Self::ReadTransaction<'_>, WalletStorageError> {
        let mut lock = self.connection.lock().unwrap();
        sql_query("BEGIN")
            .execute(&mut *lock)
            .map_err(|e| WalletStorageError::general("BEGIN transaction", e))?;
        Ok(ReadTransaction::new(lock))
    }
}

impl WriteableWalletStore for SqliteWalletStore {
    type WriteTransaction<'a> = WriteTransaction<'a>;

    fn create_write_tx(&self) -> Result<Self::WriteTransaction<'_>, WalletStorageError> {
        let mut lock = self.connection.lock().unwrap();
        sql_query("BEGIN")
            .execute(&mut *lock)
            .map_err(|e| WalletStorageError::general("BEGIN transaction", e))?;
        Ok(WriteTransaction::new(lock))
    }
}

impl Debug for SqliteWalletStore {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteWalletStore")
            .field("connection", &"SqliteConnection")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use diesel::{migration::MigrationSource, sqlite::Sqlite};
    use tari_ootle_common_types::Epoch;
    use tari_ootle_wallet_sdk::{
        models::{KeyBranch, KeyId, OutputStatus, StealthOutputModel},
        storage::{CommittableStore, WalletStoreReader, WalletStoreWriter},
    };
    use tari_template_lib_types::{
        ComponentAddress,
        EncryptedData,
        Hash32,
        ObjectKey,
        ResourceAddress,
        crypto::{PedersenCommitmentBytes, RistrettoPublicKeyBytes, UtxoTag},
        stealth::SpendAuthorization,
    };

    use super::*;

    /// Takes the store back to how it was before the migration `name` ran.
    fn revert_migration(store: &SqliteWalletStore, name: &str) {
        let migration = MigrationSource::<Sqlite>::migrations(&MIGRATIONS)
            .unwrap()
            .into_iter()
            .find(|migration| migration.name().to_string() == name)
            .unwrap();
        store.connection.lock().unwrap().revert_migration(&*migration).unwrap();
    }

    #[test]
    fn migrating_invalidates_unspent_outputs_without_a_spend_key() {
        let store = SqliteWalletStore::try_open(":memory:").unwrap();
        store.run_migrations().unwrap();
        revert_migration(&store, "2026-12-29-120000_invalidate_script_only_outputs");

        let account = ComponentAddress::from_array([1; 32]);
        let resource_address = ResourceAddress::new(ObjectKey::from_array([9; ObjectKey::LENGTH]));
        let spend_key = RistrettoPublicKeyBytes::default();
        let condition_root = Hash32::from_array([7; 32]);
        let output = |seed: u8, auth: SpendAuthorization, status: OutputStatus| StealthOutputModel {
            owner_account: account,
            resource_address,
            commitment: PedersenCommitmentBytes::from_array([seed; 32]),
            value: 100,
            sender_public_nonce: RistrettoPublicKeyBytes::default(),
            view_only_key_id: KeyId::derived(KeyBranch::ViewOnlyKey, 0),
            owner_key_id: Some(KeyId::derived(KeyBranch::Account, 0)),
            encrypted_data: EncryptedData::try_from(vec![0; EncryptedData::min_size()]).unwrap(),
            tag_byte: UtxoTag::new(0),
            memo: None,
            is_condition_spendable: auth.spend_key().is_some(),
            auth,
            minimum_value_promise: 0,
            status,
            is_burnt: false,
            is_frozen: false,
            is_on_chain: true,
            lock_id: None,
            proven_up: None,
            spent_version: None,
        };
        let key = SpendAuthorization::Key(spend_key);
        let script = SpendAuthorization::Script(condition_root);
        let key_and_script = SpendAuthorization::KeyAndScript {
            spend_key,
            condition_root,
        };
        let cases = [
            (output(1, key, OutputStatus::Unspent), OutputStatus::Unspent),
            (output(2, key_and_script, OutputStatus::Unspent), OutputStatus::Unspent),
            (output(3, script.clone(), OutputStatus::Unspent), OutputStatus::Invalid),
            (output(4, script, OutputStatus::Spent), OutputStatus::Spent),
        ];
        let mut tx = store.create_write_tx().unwrap();
        tx.accounts_insert(
            Some("test"),
            &account,
            KeyId::derived(KeyBranch::ViewOnlyKey, 0),
            Some(KeyId::derived(KeyBranch::Account, 0)),
            &RistrettoPublicKeyBytes::default(),
            &HashSet::new(),
            Epoch::zero(),
            true,
            true,
        )
        .unwrap();
        for (output, _) in &cases {
            tx.stealth_outputs_insert(output).unwrap();
        }
        tx.commit().unwrap();

        store.run_migrations().unwrap();

        let mut tx = store.create_read_tx().unwrap();
        for (output, expected) in &cases {
            let stored = tx
                .stealth_outputs_get_by_commitment(&resource_address, &output.commitment)
                .unwrap();
            assert_eq!(stored.status, *expected, "{:?}", stored.auth);
        }
        // Only the key-only output counts, though the one with both paths is still held unspent
        assert_eq!(
            tx.stealth_outputs_get_unspent_balance(&resource_address)
                .unwrap()
                .balance,
            100u64
        );
    }

    #[test]
    fn try_open_handles_memory_path_and_invalid_parent_without_panicking() {
        let store = SqliteWalletStore::try_open(":memory:").unwrap();
        store.run_migrations().unwrap();

        let err = SqliteWalletStore::try_open("/dev/null/impossible/wallet.sqlite").unwrap_err();
        assert!(matches!(err, WalletStorageError::GeneralFailure { .. }));
    }
}
