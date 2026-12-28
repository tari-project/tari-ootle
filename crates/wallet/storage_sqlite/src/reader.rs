//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::MutexGuard,
};

use diesel::{
    BoolExpressionMethods,
    ExpressionMethods,
    JoinOnDsl,
    NullableExpressionMethods,
    OptionalExtension,
    QueryDsl,
    RunQueryDsl,
    SelectableHelper,
    SqliteConnection,
    TextExpressionMethods,
    sql_query,
};
use log::{error, warn};
use serde::de::DeserializeOwned;
use tari_engine_types::substate::SubstateId;
use tari_ootle_common_types::{Epoch, StateVersion, shard::Shard, sql_to_u64, substate_type::SubstateType, u64_to_sql};
use tari_ootle_transaction::TransactionId;
use tari_ootle_wallet_sdk::{
    models::{
        Account,
        AddressBookEntry,
        AnchoredValidatorSet,
        ApiKey,
        AuthoredTemplateModel,
        BalanceChange,
        BalanceChangePage,
        BalanceChangeSourceType,
        ClaimedStateVersion,
        ConfidentialOutputModel,
        Config,
        ImportedKeyId,
        KeyType,
        NonFungibleToken,
        OutgoingOutputMemo,
        OutputStatus,
        ResourceModel,
        SigningRequestId,
        SigningRequestModel,
        SigningRequestStatus,
        StealthBalance,
        StealthOutputInfo,
        StealthOutputModel,
        SubstateModel,
        TransactionRequestId,
        TransactionRequestModel,
        TransactionStatus,
        TrustedValidatorSetHash,
        ValidatorSetAnchor,
        ValidatorSetReanchor,
        VaultModel,
        WalletEventType,
        WalletLock,
        WalletLockId,
        WalletTransaction,
        WebauthnRegistrationPasskeyModel,
    },
    storage::{
        QueuedEntry,
        QueuedPair,
        QueuedUtxo,
        UtxoProcessQueueBatch,
        UtxoProcessQueueCursor,
        WalletStorageError,
        WalletStoreReader,
    },
};
use tari_template_lib_types::{
    Amount,
    ComponentAddress,
    NonFungibleId,
    ResourceAddress,
    ResourceType,
    TemplateAddress,
    VaultId,
    crypto::{PedersenCommitmentBytes, RistrettoPublicKeyBytes, UtxoTag},
};
use webauthn_rs::prelude::Passkey;

use crate::{
    models,
    models::{AuthoredTemplate, WebauthnRegistrationPasskey},
    schema::accounts,
    serialization::{deserialize_hex_try_from, deserialize_json, serialize_hex},
    writer::{signing_request_from_row, transaction_request_from_row},
};

const LOG_TARGET: &str = "tari::ootle::wallet_sdk::storage_sqlite::reader";

pub struct ReadTransaction<'a> {
    connection: MutexGuard<'a, SqliteConnection>,
    is_done: bool,
}

impl<'a> ReadTransaction<'a> {
    pub fn new(connection: MutexGuard<'a, SqliteConnection>) -> Self {
        Self {
            connection,
            is_done: false,
        }
    }

    pub(super) fn is_done(&self) -> bool {
        self.is_done
    }

    pub(super) fn connection(&mut self) -> &mut SqliteConnection {
        &mut self.connection
    }

    /// Internal commit
    pub(super) fn commit_internal(&mut self) -> Result<(), WalletStorageError> {
        sql_query("COMMIT")
            .execute(self.connection())
            .map_err(|e| WalletStorageError::general("commit", e))?;
        self.is_done = true;
        Ok(())
    }

    /// Internal rollback
    pub(super) fn rollback_internal(&mut self) -> Result<(), WalletStorageError> {
        sql_query("ROLLBACK")
            .execute(self.connection())
            .map_err(|e| WalletStorageError::general("rollback", e))?;
        self.is_done = true;
        Ok(())
    }

    fn load_outgoing_output_memos_for_transactions(
        &mut self,
        tx_ids: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<OutgoingOutputMemo>>, WalletStorageError> {
        const OPERATION: &str = "load_outgoing_output_memos_for_transactions";
        const CHUNK_SIZE: usize = 500;
        use crate::schema::outgoing_output_memos;

        let mut by_tx: std::collections::HashMap<String, Vec<OutgoingOutputMemo>> = std::collections::HashMap::new();
        if tx_ids.is_empty() {
            return Ok(by_tx);
        }

        for chunk in tx_ids.chunks(CHUNK_SIZE) {
            let rows = outgoing_output_memos::table
                .select((
                    outgoing_output_memos::transaction_id,
                    outgoing_output_memos::resource_address,
                    outgoing_output_memos::commitment,
                    outgoing_output_memos::memo_json,
                ))
                .filter(outgoing_output_memos::transaction_id.eq_any(chunk))
                .order(outgoing_output_memos::id.asc())
                .load::<(Option<String>, String, String, String)>(self.connection())
                .map_err(|e| WalletStorageError::general(OPERATION, e))?;

            for (tx_id, resource_address, commitment, memo_json) in rows {
                let Some(tx_id) = tx_id else {
                    continue;
                };
                let resource_address = resource_address.parse().map_err(|e| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "resource_address",
                    details: format!("Failed to parse resource address: {e}"),
                })?;
                let commitment = deserialize_hex_try_from(&commitment)?;
                let memo = deserialize_json(&memo_json)?;
                by_tx.entry(tx_id).or_default().push(OutgoingOutputMemo {
                    resource_address,
                    commitment,
                    memo,
                });
            }
        }

        Ok(by_tx)
    }
}

impl WalletStoreReader for ReadTransaction<'_> {
    // -------------------------------- KeyManager -------------------------------- //

    fn key_manager_get_all(&mut self, branch: &str) -> Result<Vec<(u64, bool)>, WalletStorageError> {
        use crate::schema::key_manager_states;

        let results = key_manager_states::table
            .select((key_manager_states::index, key_manager_states::is_active))
            .filter(key_manager_states::branch_seed.eq(branch))
            .get_results::<(i64, bool)>(self.connection())
            .map_err(|e| WalletStorageError::general("key_manager_get_all", e))?;

        Ok(results
            .into_iter()
            .map(|(index, is_active)| (sql_to_u64(index), is_active))
            .collect())
    }

    fn key_manager_get_last_index(&mut self, branch: &str) -> Result<u64, WalletStorageError> {
        use crate::schema::key_manager_states;

        key_manager_states::table
            .select(key_manager_states::index)
            .filter(key_manager_states::branch_seed.eq(branch))
            .order(key_manager_states::index.desc())
            .first(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("key_manager_get_last_index", e))?
            .map(sql_to_u64)
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "key_manager_get_last_index",
                entity: "key_manager_state".to_string(),
                key: branch.to_string(),
            })
    }

    fn key_manager_get_raw_imported_key(&mut self, id: u64) -> Result<(KeyType, Box<[u8]>), WalletStorageError> {
        const OPERATION: &str = "key_manager_get_raw_imported_key";
        use crate::schema::key_manager_imported_keys;

        let not_found = || WalletStorageError::NotFound {
            operation: OPERATION,
            entity: "imported_key".to_string(),
            key: id.to_string(),
        };
        let row_id = i32::try_from(id).map_err(|_| not_found())?;

        let (key_type, data) = key_manager_imported_keys::table
            .select((
                key_manager_imported_keys::key_type,
                key_manager_imported_keys::encrypted_secret,
            ))
            .filter(key_manager_imported_keys::id.eq(row_id))
            .first::<(String, Vec<u8>)>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(not_found)?;

        Ok((
            key_type
                .parse::<KeyType>()
                .map_err(|_| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "imported_key",
                    details: format!("Failed to parse key type: {}", key_type),
                })?,
            data.into_boxed_slice(),
        ))
    }

    fn key_manager_get_imported_public_key(&mut self, id: u64) -> Result<String, WalletStorageError> {
        const OPERATION: &str = "key_manager_get_imported_public_key";
        use crate::schema::key_manager_imported_keys;

        let not_found = || WalletStorageError::NotFound {
            operation: OPERATION,
            entity: "imported_key".to_string(),
            key: id.to_string(),
        };
        let row_id = i32::try_from(id).map_err(|_| not_found())?;

        key_manager_imported_keys::table
            .select(key_manager_imported_keys::public_key)
            .filter(key_manager_imported_keys::id.eq(row_id))
            .first::<String>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(not_found)
    }

    fn key_manager_get_imported_key_by_public_key(
        &mut self,
        public_key: &str,
    ) -> Result<(ImportedKeyId, KeyType), WalletStorageError> {
        const OPERATION: &str = "key_manager_get_imported_key_by_public_key";
        use crate::schema::key_manager_imported_keys;

        let (id, key_type) = key_manager_imported_keys::table
            .select((key_manager_imported_keys::id, key_manager_imported_keys::key_type))
            .filter(key_manager_imported_keys::public_key.eq(public_key))
            .first::<(i32, String)>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "imported_key".to_string(),
                key: public_key.to_string(),
            })?;
        let key_type = key_type
            .parse::<KeyType>()
            .map_err(|_| WalletStorageError::DecodingError {
                operation: OPERATION,
                item: "imported_key",
                details: format!("Failed to parse key type: {}", key_type),
            })?;
        Ok((id as ImportedKeyId, key_type))
    }

    // -------------------------------- Config -------------------------------- //
    fn config_get<T: DeserializeOwned>(&mut self, key: &str) -> Result<Config<T>, WalletStorageError> {
        let config = self.config_get_string(key)?;

        Ok(Config {
            key: config.key,
            value: deserialize_json(&config.value)?,
            is_encrypted: config.is_encrypted,
            created_at: config.created_at,
            updated_at: config.updated_at,
        })
    }

    fn config_get_string(&mut self, key: &str) -> Result<Config<String>, WalletStorageError> {
        use crate::schema::config;

        let config = config::table
            .filter(config::key.eq(key))
            .first::<models::Config>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("config_get", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "config_get",
                entity: "config".to_string(),
                key: key.to_string(),
            })?;

        Ok(Config {
            key: config.key,
            value: config.value,
            is_encrypted: config.is_encrypted,
            created_at: config.created_at,
            updated_at: config.updated_at,
        })
    }

    fn config_exists(&mut self, key: &str) -> Result<bool, WalletStorageError> {
        use crate::schema::config;

        let exists = config::table
            .filter(config::key.eq(key))
            .count()
            .first::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general("config_exists", e))?;

        Ok(exists > 0)
    }

    // -------------------------------- Transactions -------------------------------- //
    fn transactions_get(&mut self, transaction_id: TransactionId) -> Result<WalletTransaction, WalletStorageError> {
        use crate::schema::transactions;
        let tx_id_hex = serialize_hex(transaction_id);
        let row = transactions::table
            .filter(transactions::transaction_id.eq(&tx_id_hex))
            .first::<models::TransactionRecord>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("transaction_get", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "transaction_get",
                entity: "transaction".to_string(),
                key: transaction_id.to_string(),
            })?;

        let outgoing_memos = self.load_outgoing_output_memos_for_transactions(&[tx_id_hex])?;
        let memos = outgoing_memos.into_values().next().unwrap_or_default();
        let transaction = row.try_into_wallet_transaction(memos)?;
        Ok(transaction)
    }

    fn transactions_get_full(
        &mut self,
        transaction_id: TransactionId,
    ) -> Result<tari_ootle_transaction::Transaction, WalletStorageError> {
        use crate::schema::transactions;
        let row = transactions::table
            .filter(transactions::transaction_id.eq(serialize_hex(transaction_id)))
            .first::<models::TransactionRecord>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("transactions_get_full", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "transactions_get_full",
                entity: "transaction".to_string(),
                key: transaction_id.to_string(),
            })?;

        deserialize_json::<tari_ootle_transaction::Transaction, _>(&row.transaction_json)
    }

    fn transactions_fetch_all(
        &mut self,
        status: Option<TransactionStatus>,
        account: Option<ComponentAddress>,
    ) -> Result<Vec<WalletTransaction>, WalletStorageError> {
        use crate::schema::{accounts, transaction_accounts, transactions};

        let mut query = transactions::table.into_boxed().filter(transactions::dry_run.eq(false));
        if let Some(status) = status {
            query = query.filter(transactions::status.eq(status.as_key_str()));
        }
        if let Some(account) = account {
            // Transactions are linked to the account(s) they involve at submission time. Restrict the
            // result to transactions linked to this account using a subquery, so the filtering stays in
            // the database and avoids SQLite's bound-parameter limit for accounts with many transactions.
            // An unknown or unlinked account simply yields no transactions.
            let linked_tx_ids = transaction_accounts::table
                .inner_join(accounts::table)
                .select(transaction_accounts::transaction_id)
                .filter(accounts::address.eq(account.to_string()));
            query = query.filter(transactions::transaction_id.eq_any(linked_tx_ids));
        }
        let rows = query
            .order(transactions::created_at.desc())
            .load::<models::TransactionRecord>(self.connection())
            .map_err(|e| WalletStorageError::general("transactions_fetch_all", e))?;

        let tx_ids = rows.iter().map(|r| r.transaction_id.clone()).collect::<Vec<_>>();
        let mut memos_by_tx = self.load_outgoing_output_memos_for_transactions(&tx_ids)?;

        rows.into_iter()
            .map(|row| {
                let memos = memos_by_tx.remove(&row.transaction_id).unwrap_or_default();
                row.try_into_wallet_transaction(memos)
            })
            .collect()
    }

    // -------------------------------- Substates -------------------------------- //
    fn substates_get(&mut self, address: &SubstateId) -> Result<SubstateModel, WalletStorageError> {
        const OPERATION: &str = "substates_get";
        use crate::schema::substates;

        let rec = substates::table
            .filter(substates::address.eq(address.to_string()))
            .first::<models::Substate>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "substate".to_string(),
                key: address.to_string(),
            })?;

        let rec = rec.try_to_record()?;
        Ok(rec)
    }

    fn substates_get_all(
        &mut self,
        by_type: Option<SubstateType>,
        by_template_address: Option<&TemplateAddress>,
        limit: Option<u64>,
        offset: Option<u64>,
    ) -> Result<Vec<SubstateModel>, WalletStorageError> {
        use crate::schema::substates;

        let mut query = substates::table.into_boxed();
        if let Some(template_address) = by_template_address {
            query = query.filter(substates::template_address.eq(template_address.to_string()));
        }
        if let Some(substate_type) = by_type {
            query = query.filter(substates::address.like(format!("{}_%", substate_type.as_prefix_str())));
        }
        if let Some(limit) = limit {
            query = query.limit(limit as i64);
        }
        if let Some(offset) = offset {
            query = query.offset(offset as i64);
        }

        let rows = query
            .get_results::<models::Substate>(self.connection())
            .map_err(|e| WalletStorageError::general("substates_get_all", e))?;

        rows.into_iter().map(|rec| rec.try_to_record()).collect()
    }

    fn substates_get_children(&mut self, parent: &SubstateId) -> Result<Vec<SubstateModel>, WalletStorageError> {
        use crate::schema::substates;

        let rows = substates::table
            .filter(substates::parent_address.eq(parent.to_string()))
            .get_results::<models::Substate>(self.connection())
            .map_err(|e| WalletStorageError::general("substates_get_children", e))?;

        rows.into_iter().map(|rec| rec.try_to_record()).collect()
    }

    // -------------------------------- Accounts -------------------------------- //
    fn accounts_get(&mut self, address: &ComponentAddress) -> Result<Account, WalletStorageError> {
        use crate::schema::accounts;

        let row = accounts::table
            .filter(accounts::address.eq(address.to_string()))
            .first::<models::Account>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("accounts_get", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "accounts_get",
                entity: "account".to_string(),
                key: address.to_string(),
            })?;

        let account = row.try_convert().map_err(|e| WalletStorageError::DecodingError {
            operation: "accounts_get",
            item: "account",
            details: format!("Failed to convert SQL record to Account: {}", e),
        })?;
        Ok(account)
    }

    fn accounts_get_many(&mut self, offset: usize, limit: usize) -> Result<Vec<Account>, WalletStorageError> {
        use crate::schema::accounts;

        let rows = accounts::table
            .limit(limit as i64)
            .offset(offset as i64)
            .get_results::<models::Account>(self.connection())
            .map_err(|e| WalletStorageError::general("accounts_get_many", e))?;

        let accs = rows
            .into_iter()
            .map(|row| row.try_convert())
            .collect::<Result<_, _>>()?;
        Ok(accs)
    }

    fn accounts_get_default(&mut self) -> Result<Account, WalletStorageError> {
        use crate::schema::accounts;

        let row = accounts::table
            .filter(accounts::is_default.eq(true))
            .first::<models::Account>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("accounts_get_default", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "accounts_get_default",
                entity: "account".to_string(),
                key: "default".to_string(),
            })?;

        row.try_convert()
    }

    fn accounts_count(&mut self) -> Result<u64, WalletStorageError> {
        use crate::schema::accounts;

        let count = accounts::table
            .count()
            .first::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general("account_count", e))?;

        Ok(count as u64)
    }

    fn accounts_get_by_name(&mut self, name: &str) -> Result<Account, WalletStorageError> {
        use crate::schema::accounts;

        let row = accounts::table
            .filter(accounts::name.eq(name))
            .first::<models::Account>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("accounts_get_by_name", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "accounts_get_by_name",
                entity: "account".to_string(),
                key: name.to_string(),
            })?;

        let account = row.try_convert()?;

        Ok(account)
    }

    fn accounts_get_by_vault(&mut self, vault_id: &VaultId) -> Result<Account, WalletStorageError> {
        use crate::schema::{accounts, vaults};

        let account_id = vaults::table
            .select(vaults::account_id)
            .filter(vaults::address.eq(vault_id.to_string()))
            .first::<i32>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("accounts_get_by_vault", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "accounts_get_by_vault",
                entity: "vault".to_string(),
                key: vault_id.to_string(),
            })?;

        let row = accounts::table
            .filter(accounts::id.eq(account_id))
            .first::<models::Account>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("accounts_get_by_vault", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "accounts_get_by_vault",
                entity: "account".to_string(),
                key: vault_id.to_string(),
            })?;

        row.try_convert()
    }

    fn accounts_get_associated_stealth_resources(
        &mut self,
        address: &ComponentAddress,
    ) -> Result<HashSet<ResourceAddress>, WalletStorageError> {
        const OPERATION: &str = "accounts_get_associated_stealth_resources";
        use crate::schema::accounts;

        let stealth_resources = accounts::table
            .filter(accounts::address.eq(address.to_string()))
            .select(accounts::stealth_resources)
            .first::<String>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "account".to_string(),
                key: address.to_string(),
            })?;

        deserialize_json(&stealth_resources)
    }

    fn accounts_has_activity(&mut self, address: &ComponentAddress) -> Result<bool, WalletStorageError> {
        const OPERATION: &str = "accounts_has_activity";
        use diesel::dsl::exists;

        use crate::schema::{
            account_balance_changes,
            accounts,
            confidential_outputs,
            stealth_outputs,
            transaction_accounts,
            utxo_process_queue,
            vaults,
        };

        let account_id = accounts::table
            .select(accounts::id)
            .filter(accounts::address.eq(address.to_string()))
            .first::<i32>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "account".to_string(),
                key: address.to_string(),
            })?;

        let has_activity = diesel::select(
            exists(vaults::table.filter(vaults::account_id.eq(account_id)))
                .or(exists(
                    confidential_outputs::table.filter(confidential_outputs::account_id.eq(account_id)),
                ))
                .or(exists(
                    stealth_outputs::table.filter(stealth_outputs::owner_account_id.eq(account_id)),
                ))
                .or(exists(
                    utxo_process_queue::table.filter(utxo_process_queue::account_id.eq(account_id)),
                ))
                .or(exists(
                    account_balance_changes::table.filter(account_balance_changes::account_id.eq(account_id)),
                ))
                .or(exists(
                    transaction_accounts::table.filter(transaction_accounts::account_id.eq(account_id)),
                )),
        )
        .get_result::<bool>(self.connection())
        .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        Ok(has_activity)
    }

    // -------------------------------- Vaults -------------------------------- //
    fn vaults_get(&mut self, vault_id: &VaultId) -> Result<VaultModel, WalletStorageError> {
        const OPERATION: &str = "vaults_get";
        use crate::schema::{accounts, vault_locks, vaults};

        let row = vaults::table
            .filter(vaults::address.eq(vault_id.to_string()))
            .first::<models::Vault>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "vault".to_string(),
                key: vault_id.to_string(),
            })?;

        let account_address = accounts::table
            .select(accounts::address)
            .filter(accounts::id.eq(row.account_id))
            .first::<String>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        let locked_revealed_balances = vault_locks::table
            .select(vault_locks::amount)
            .filter(vault_locks::vault_id.eq(row.id))
            .get_results::<String>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        let locked_revealed_balance =
            locked_revealed_balances
                .into_iter()
                .try_fold(Amount::default(), |acc, amount_str| {
                    let amount = Amount::from_str(&amount_str).map_err(|e| WalletStorageError::DecodingError {
                        operation: OPERATION,
                        item: "vault lock amount",
                        details: format!("Failed to parse vault lock amount '{}': {}", amount_str, e),
                    })?;
                    acc.checked_add(amount)
                        .ok_or_else(|| WalletStorageError::DecodingError {
                            operation: OPERATION,
                            item: "vault lock amount",
                            details: "Vault lock amount sum overflowed".to_string(),
                        })
                })?;

        let component_addr =
            ComponentAddress::from_str(&account_address).map_err(|e| WalletStorageError::DecodingError {
                operation: OPERATION,
                item: "vault",
                details: e.to_string(),
            })?;
        let vault = row.try_into_vault(component_addr, locked_revealed_balance)?;
        Ok(vault)
    }

    fn vaults_exists(&mut self, vault_id: &VaultId) -> Result<bool, WalletStorageError> {
        use crate::schema::vaults;

        let count = vaults::table
            .filter(vaults::address.eq(vault_id.to_string()))
            .count()
            .first::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general("vaults_exists", e))?;

        Ok(count > 0)
    }

    fn vaults_get_by_resource(
        &mut self,
        account_addr: &ComponentAddress,
        resource_address: &ResourceAddress,
    ) -> Result<VaultModel, WalletStorageError> {
        const OPERATION: &str = "vaults_get_by_resource";
        use crate::schema::{accounts, vault_locks, vaults};

        let row = vaults::table
            .filter(
                vaults::account_id.eq(accounts::table
                    .filter(accounts::address.eq(account_addr.to_string()))
                    .select(accounts::id)
                    .single_value()
                    .assume_not_null()),
            )
            .filter(vaults::resource_address.eq(resource_address.to_string()))
            .first::<models::Vault>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "vault".to_string(),
                key: resource_address.to_string(),
            })?;

        let locked_revealed_balances = vault_locks::table
            .select(vault_locks::amount)
            .filter(vault_locks::vault_id.eq(row.id))
            .get_results::<String>(self.connection())
            .map_err(|e| WalletStorageError::general("vaults_get", e))?;
        let locked_revealed_balance =
            locked_revealed_balances
                .into_iter()
                .try_fold(Amount::default(), |acc, amount_str| {
                    let amount = Amount::from_str(&amount_str).map_err(|e| WalletStorageError::DecodingError {
                        operation: OPERATION,
                        item: "vault lock amount",
                        details: format!("Failed to parse vault lock amount '{}': {}", amount_str, e),
                    })?;
                    acc.checked_add(amount)
                        .ok_or_else(|| WalletStorageError::DecodingError {
                            operation: OPERATION,
                            item: "vault lock amount",
                            details: "Vault lock amount sum overflowed".to_string(),
                        })
                })?;

        let vault = row
            .try_into_vault(*account_addr, locked_revealed_balance)
            .map_err(|e| WalletStorageError::DecodingError {
                operation: OPERATION,
                item: "vault",
                details: format!("Failed to convert record to Vault: {}", e),
            })?;
        Ok(vault)
    }

    fn vaults_get_by_account(
        &mut self,
        account_addr: &ComponentAddress,
    ) -> Result<Vec<VaultModel>, WalletStorageError> {
        const OPERATION: &str = "vaults_get_by_account";
        use crate::schema::{accounts, vault_locks, vaults};

        let account_id = accounts::table
            .filter(accounts::address.eq(account_addr.to_string()))
            .select(accounts::id)
            .first::<i32>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "account".to_string(),
                key: account_addr.to_string(),
            })?;

        let rows = vaults::table
            .filter(vaults::account_id.eq(account_id))
            .load::<models::Vault>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        let vault_ids = rows.iter().map(|r| r.id);
        let lock_rows = vault_locks::table
            .select((vault_locks::vault_id, vault_locks::amount))
            .filter(vault_locks::vault_id.eq_any(vault_ids))
            .load_iter::<(i32, String), _>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        let mut locked_balance_map = HashMap::new();
        for result in lock_rows {
            let (vault_id, amount_str) = result.map_err(|e| WalletStorageError::general(OPERATION, e))?;
            let amount = Amount::from_str(&amount_str).map_err(|e| WalletStorageError::DecodingError {
                operation: OPERATION,
                item: "vault lock amount",
                details: format!("Failed to parse vault lock amount '{}': {}", amount_str, e),
            })?;
            let locked: &mut Amount = locked_balance_map.entry(vault_id).or_default();
            *locked = locked
                .checked_add(amount)
                .ok_or_else(|| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "vault lock amount",
                    details: "Vault lock amount sum overflowed".to_string(),
                })?;
        }

        let vaults = rows
            .into_iter()
            .map(|row| {
                let locked_revealed_balance = locked_balance_map.remove(&row.id).unwrap_or_default();
                row.try_into_vault(*account_addr, locked_revealed_balance)
            })
            .collect::<Result<_, _>>()?;

        Ok(vaults)
    }

    fn vaults_get_ids_by_account(
        &mut self,
        account_addr: &ComponentAddress,
    ) -> Result<Vec<VaultId>, WalletStorageError> {
        const OPERATION: &str = "vaults_get_ids_by_account";
        use crate::schema::{accounts, vaults};

        let account_id = accounts::table
            .filter(accounts::address.eq(account_addr.to_string()))
            .select(accounts::id)
            .first::<i32>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "account".to_string(),
                key: account_addr.to_string(),
            })?;

        let vault_addresses = vaults::table
            .filter(vaults::account_id.eq(account_id))
            .select(vaults::address)
            .get_results::<String>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        vault_addresses
            .into_iter()
            .map(|addr| {
                VaultId::from_str(&addr).map_err(|e| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "vault address",
                    details: e.to_string(),
                })
            })
            .collect()
    }

    // -------------------------------- Balance changes -------------------------------- //
    fn balance_changes_get_page_by_account(
        &mut self,
        account_addr: &ComponentAddress,
        offset: usize,
        limit: usize,
        resource_address: Option<&ResourceAddress>,
        transaction_id: Option<&TransactionId>,
        source_type: Option<BalanceChangeSourceType>,
    ) -> Result<BalanceChangePage, WalletStorageError> {
        const OPERATION: &str = "balance_changes_get_page_by_account";
        use crate::schema::account_balance_changes;

        let mut query = account_balance_changes::table
            .filter(account_balance_changes::account_address.eq(account_addr.to_string()))
            .into_boxed();
        if let Some(resource_address) = resource_address {
            query = query.filter(account_balance_changes::resource_address.eq(resource_address.to_string()));
        }
        if let Some(transaction_id) = transaction_id {
            query = query.filter(account_balance_changes::transaction_id.eq(transaction_id.to_string()));
        }
        if let Some(source_type) = source_type {
            query = query.filter(account_balance_changes::source_type.eq(source_type.as_key_str()));
        }

        let changes = query
            .order((
                account_balance_changes::created_at.desc(),
                account_balance_changes::id.desc(),
            ))
            .offset(offset as i64)
            .limit(limit as i64)
            .load::<models::BalanceChangeRecord>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .into_iter()
            .map(models::BalanceChangeRecord::try_into_balance_change)
            .collect::<Result<Vec<_>, _>>()?;

        let mut count_query = account_balance_changes::table
            .filter(account_balance_changes::account_address.eq(account_addr.to_string()))
            .into_boxed();
        if let Some(resource_address) = resource_address {
            count_query =
                count_query.filter(account_balance_changes::resource_address.eq(resource_address.to_string()));
        }
        if let Some(transaction_id) = transaction_id {
            count_query = count_query.filter(account_balance_changes::transaction_id.eq(transaction_id.to_string()));
        }
        if let Some(source_type) = source_type {
            count_query = count_query.filter(account_balance_changes::source_type.eq(source_type.as_key_str()));
        }

        let total = count_query
            .count()
            .get_result::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;
        Ok(BalanceChangePage {
            changes,
            total: total as u64,
        })
    }

    fn balance_changes_get_latest_by_account_resource(
        &mut self,
        account_addr: &ComponentAddress,
        resource_address: &ResourceAddress,
    ) -> Result<Option<BalanceChange>, WalletStorageError> {
        const OPERATION: &str = "balance_changes_get_latest_by_account_resource";
        use crate::schema::account_balance_changes;

        account_balance_changes::table
            .filter(account_balance_changes::account_address.eq(account_addr.to_string()))
            .filter(account_balance_changes::resource_address.eq(resource_address.to_string()))
            .filter(account_balance_changes::vault_address.is_null())
            .order((
                account_balance_changes::created_at.desc(),
                account_balance_changes::id.desc(),
            ))
            .first::<models::BalanceChangeRecord>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .map(models::BalanceChangeRecord::try_into_balance_change)
            .transpose()
    }

    fn balance_changes_get_latest_recorded(
        &mut self,
        account_addr: &ComponentAddress,
        resource_address: &ResourceAddress,
    ) -> Result<Option<BalanceChange>, WalletStorageError> {
        const OPERATION: &str = "balance_changes_get_latest_recorded";
        use crate::schema::account_balance_changes;

        account_balance_changes::table
            .filter(account_balance_changes::account_address.eq(account_addr.to_string()))
            .filter(account_balance_changes::resource_address.eq(resource_address.to_string()))
            .order((
                account_balance_changes::created_at.desc(),
                account_balance_changes::id.desc(),
            ))
            .first::<models::BalanceChangeRecord>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .map(models::BalanceChangeRecord::try_into_balance_change)
            .transpose()
    }

    // -------------------------------- Resources -------------------------------- //
    fn resources_get(&mut self, resource_address: &ResourceAddress) -> Result<ResourceModel, WalletStorageError> {
        const OPERATION: &str = "resources_get";

        use crate::schema::resources;

        let row = resources::table
            .filter(resources::address.eq(resource_address.to_string()))
            .first::<models::ResourceModel>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "resource".to_string(),
                key: resource_address.to_string(),
            })?;

        row.try_convert()
    }

    fn resources_get_by_type(&mut self, resource_type: ResourceType) -> Result<Vec<ResourceModel>, WalletStorageError> {
        const OPERATION: &str = "resources_get_by_type";

        use crate::schema::resources;

        let rows = resources::table
            .filter(resources::resource_type.eq(resource_type.to_string()))
            .get_results::<models::ResourceModel>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        rows.into_iter().map(|r| r.try_convert()).collect()
    }

    fn resources_get_many<'a, I: IntoIterator<Item = &'a ResourceAddress>>(
        &mut self,
        addresses: I,
    ) -> Result<Vec<ResourceModel>, WalletStorageError> {
        const OPERATION: &str = "resources_get_many";

        use crate::schema::resources;

        let rows = resources::table
            .filter(resources::address.eq_any(addresses.into_iter().map(|addr| addr.to_string())))
            .get_results::<models::ResourceModel>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        rows.into_iter().map(|r| r.try_convert()).collect()
    }

    // -------------------------------- Outputs -------------------------------- //
    fn confidential_outputs_get_unspent_balance(&mut self, vault_address: &VaultId) -> Result<u64, WalletStorageError> {
        use crate::schema::{confidential_outputs, vaults};

        let vault_id = vaults::table
            .filter(vaults::address.eq(vault_address.to_string()))
            .select(vaults::id)
            .first::<i32>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("outputs_get_unspent_balance", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "outputs_get_unspent_balance",
                entity: "vault".to_string(),
                key: vault_address.to_string(),
            })?;

        // `value` is u64 stored in a signed BigInt column; values >= 2^63 wrap to negative.
        // Read each row's bits back with `sql_to_u64` and aggregate in u128 to recover the true total.
        let balance: u128 = confidential_outputs::table
            .select(confidential_outputs::value)
            .filter(confidential_outputs::vault_id.eq(vault_id))
            .filter(confidential_outputs::status.eq(OutputStatus::Unspent.as_key_str()))
            .load::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general("outputs_get_unspent_balance", e))?
            .into_iter()
            .map(|v| u128::from(sql_to_u64(v)))
            .sum();

        u64::try_from(balance).map_err(|_| {
            WalletStorageError::general(
                "outputs_get_unspent_balance",
                format!("balance overflow u64: {balance}"),
            )
        })
    }

    fn confidential_outputs_get_locked_by_lock_id(
        &mut self,
        lock_id: WalletLockId,
    ) -> Result<Vec<ConfidentialOutputModel>, WalletStorageError> {
        const OPERATION: &str = "outputs_get_locked_by_lock_id";
        use crate::schema::{accounts, confidential_outputs, vaults};

        let rows = confidential_outputs::table
            .inner_join(vaults::table.on(vaults::id.eq(confidential_outputs::vault_id)))
            .inner_join(accounts::table.on(accounts::id.eq(confidential_outputs::account_id)))
            .select((confidential_outputs::all_columns, accounts::address, vaults::address))
            .filter(confidential_outputs::lock_id.eq(lock_id))
            .get_results::<(models::ConfidentialOutput, String, String)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        rows.into_iter()
            .map(|(row, account_address, vault_address)| row.try_into_output(&account_address, &vault_address))
            .collect()
    }

    fn confidential_outputs_get_by_commitment(
        &mut self,
        vault_id: &VaultId,
        commitment: &PedersenCommitmentBytes,
    ) -> Result<ConfidentialOutputModel, WalletStorageError> {
        use crate::schema::{accounts, confidential_outputs, vaults};

        let row = confidential_outputs::table
            .filter(
                confidential_outputs::vault_id.eq(vaults::table
                    .select(vaults::id)
                    .filter(vaults::address.eq(vault_id.to_string()))
                    .limit(1)
                    .single_value()
                    .assume_not_null()),
            )
            .filter(confidential_outputs::commitment.eq(serialize_hex(commitment)))
            .first::<models::ConfidentialOutput>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("outputs_get_by_commitment", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "outputs_get_by_commitment",
                entity: "output".to_string(),
                key: serialize_hex(commitment),
            })?;

        let account_addr = accounts::table
            .filter(accounts::id.eq(row.account_id))
            .select(accounts::address)
            .first::<String>(self.connection())
            .map_err(|e| WalletStorageError::general("outputs_get_by_commitment", e))?;

        let vaults_addr = vaults::table
            .filter(vaults::id.eq(row.vault_id))
            .select(vaults::address)
            .first::<String>(self.connection())
            .map_err(|e| WalletStorageError::general("outputs_get_by_commitment", e))?;

        let output = row.try_into_output(&account_addr, &vaults_addr)?;
        Ok(output)
    }

    fn confidential_outputs_get_by_account_and_status(
        &mut self,
        account_addr: &ComponentAddress,
        status: OutputStatus,
    ) -> Result<Vec<ConfidentialOutputModel>, WalletStorageError> {
        use crate::schema::{accounts, confidential_outputs, vaults};

        let account_id = accounts::table
            .filter(accounts::address.eq(account_addr.to_string()))
            .select(accounts::id)
            .first::<i32>(self.connection())
            .map_err(|e| WalletStorageError::general("outputs_get_by_account_and_status", e))?;

        let rows = confidential_outputs::table
            .filter(confidential_outputs::account_id.eq(account_id))
            .filter(confidential_outputs::status.eq(status.as_key_str()))
            .load::<models::ConfidentialOutput>(self.connection())
            .map_err(|e| WalletStorageError::general("outputs_get_by_account_and_status", e))?;

        let vault_addresses = if rows.is_empty() {
            HashMap::new()
        } else {
            let vec = vaults::table
                .filter(vaults::id.eq_any(rows.iter().map(|v| v.vault_id)))
                .select((vaults::id, vaults::address))
                .get_results::<(i32, String)>(self.connection())
                .map_err(|e| WalletStorageError::general("outputs_get_locked_by_proof", e))?;
            vec.into_iter().collect()
        };

        let outputs = rows
            .into_iter()
            .map(|row| {
                let vault_id = row.vault_id;
                row.try_into_output(&account_addr.to_string(), vault_addresses.get(&vault_id).unwrap())
            })
            .collect::<Result<_, _>>()?;
        Ok(outputs)
    }

    fn stealth_outputs_get_unspent_balance(
        &mut self,
        resource_address: &ResourceAddress,
    ) -> Result<StealthBalance, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_unspent_balance";
        use crate::schema::stealth_outputs;

        // `value` is u64 stored in a signed BigInt column; values >= 2^63 wrap to negative.
        // Read each row's bits back with `sql_to_u64` and aggregate in u128 to recover the true total.
        let values = stealth_outputs::table
            .select(stealth_outputs::value)
            .filter(stealth_outputs::resource_address.eq(resource_address.to_string()))
            .filter(stealth_outputs::status.eq(OutputStatus::Unspent.as_key_str()))
            // Rows stored before the Burnt status hold a burnt output as Unspent with is_burnt set.
            .filter(stealth_outputs::is_burnt.eq(false))
            .load::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        let utxo_count = values.len();
        let balance: u128 = values.into_iter().map(|v| u128::from(sql_to_u64(v))).sum();

        Ok(StealthBalance {
            balance: balance.into(),
            utxo_count,
        })
    }

    fn stealth_outputs_count_by_status(
        &mut self,
        account_addr: &ComponentAddress,
        resource_address: &ResourceAddress,
        status: OutputStatus,
    ) -> Result<u64, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_count_by_status";
        use crate::schema::stealth_outputs;

        let count = stealth_outputs::table
            .filter(
                stealth_outputs::owner_account_id.eq(accounts::table
                    .select(accounts::id)
                    .filter(accounts::address.eq(account_addr.to_string()))
                    .limit(1)
                    .single_value()
                    .assume_not_null()),
            )
            .filter(stealth_outputs::resource_address.eq(resource_address.to_string()))
            .filter(stealth_outputs::status.eq(status.as_key_str()))
            .count()
            .first::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        Ok(count as u64)
    }

    fn stealth_outputs_get_unspent_by_account(
        &mut self,
        account_addr: &ComponentAddress,
        resource_address: Option<&ResourceAddress>,
        exclude_locked: bool,
    ) -> Result<Vec<StealthOutputInfo>, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_all_by_account";
        use crate::schema::{accounts, stealth_outputs};

        let mut query = stealth_outputs::table
            .filter(
                stealth_outputs::owner_account_id.eq(accounts::table
                    .select(accounts::id)
                    .filter(accounts::address.eq(account_addr.to_string()))
                    .limit(1)
                    .single_value()
                    .assume_not_null()),
            )
            .filter(stealth_outputs::status.eq(OutputStatus::Unspent.as_key_str()))
            // Rows stored before the Burnt status hold a burnt output as Unspent with is_burnt set.
            .filter(stealth_outputs::is_burnt.eq(false))
            .into_boxed();

        if let Some(resource_address) = resource_address {
            query = query.filter(stealth_outputs::resource_address.eq(resource_address.to_string()));
        }

        if exclude_locked {
            query = query.filter(stealth_outputs::lock_id.is_null());
        }

        let rows = query
            .load_iter::<models::StealthOutput, _>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        rows.map(|row| {
            row.map_err(|e| WalletStorageError::general(OPERATION, e))
                .and_then(|row| row.try_into())
        })
        .collect()
    }

    fn stealth_outputs_get_unspent_for_spending(
        &mut self,
        account_addr: &ComponentAddress,
        resource_address: &ResourceAddress,
        lock_id: WalletLockId,
    ) -> Result<Vec<StealthOutputInfo>, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_unspent_for_spending";
        use crate::schema::{accounts, stealth_outputs};

        let rows = stealth_outputs::table
            .filter(stealth_outputs::resource_address.eq(resource_address.to_string()))
            .filter(
                stealth_outputs::owner_account_id.eq(accounts::table
                    .select(accounts::id)
                    .filter(accounts::address.eq(account_addr.to_string()))
                    .limit(1)
                    .single_value()
                    .assume_not_null()),
            )
            .filter(crate::writer::stealth_output_spendable_predicate(lock_id))
            .load_iter::<models::StealthOutput, _>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        rows.map(|row| {
            row.map_err(|e| WalletStorageError::general(OPERATION, e))
                .and_then(|row| row.try_into())
        })
        .collect()
    }

    fn stealth_outputs_get_locked_by_lock_id(
        &mut self,
        lock_id: WalletLockId,
    ) -> Result<Vec<StealthOutputModel>, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_locked_by_lock_id";
        use crate::schema::{accounts, stealth_outputs};

        let rows = stealth_outputs::table
            .inner_join(accounts::table.on(accounts::id.eq(stealth_outputs::owner_account_id)))
            .select((stealth_outputs::all_columns, accounts::address))
            .filter(stealth_outputs::lock_id.eq(lock_id))
            .get_results::<(models::StealthOutput, String)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        if rows.is_empty() {
            return Err(WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "stealth_output".to_string(),
                key: lock_id.to_string(),
            });
        }

        rows.into_iter()
            .map(|(row, account_address)| {
                let account_address = account_address.parse().map_err(|e| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "account",
                    details: format!("Corrupt db: invalid owner account address '{account_address}': {e}"),
                })?;
                row.try_convert(account_address)
            })
            .collect::<Result<_, _>>()
    }

    fn stealth_outputs_get_by_commitment(
        &mut self,
        resource_address: &ResourceAddress,
        commitment: &PedersenCommitmentBytes,
    ) -> Result<StealthOutputModel, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_by_commitment";
        use crate::schema::stealth_outputs;

        let row = stealth_outputs::table
            .filter(stealth_outputs::resource_address.eq(resource_address.to_string()))
            .filter(stealth_outputs::commitment.eq(serialize_hex(commitment)))
            .first::<models::StealthOutput>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "output".to_string(),
                key: serialize_hex(commitment),
            })?;

        let account_address = accounts::table
            .filter(accounts::id.eq(row.owner_account_id))
            .select(accounts::address)
            .first::<String>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .parse()
            .map_err(|e| WalletStorageError::DecodingError {
                operation: OPERATION,
                item: "account",
                details: format!("Corrupt db: invalid owner account address: {e}"),
            })?;

        row.try_convert(account_address)
    }

    fn stealth_outputs_get_by_commitments(
        &mut self,
        commitments: &[PedersenCommitmentBytes],
    ) -> Result<Vec<StealthOutputModel>, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_by_commitments";
        // Stays well under SQLite's bound-parameter limit however many commitments the caller passes.
        const CHUNK_SIZE: usize = 500;
        use crate::schema::{accounts, stealth_outputs};

        let mut outputs = Vec::new();
        for chunk in commitments.chunks(CHUNK_SIZE) {
            let rows = stealth_outputs::table
                .inner_join(accounts::table.on(accounts::id.eq(stealth_outputs::owner_account_id)))
                .select((stealth_outputs::all_columns, accounts::address))
                .filter(stealth_outputs::commitment.eq_any(chunk.iter().map(serialize_hex)))
                .get_results::<(models::StealthOutput, String)>(self.connection())
                .map_err(|e| WalletStorageError::general(OPERATION, e))?;

            for (row, address) in rows {
                let address = address.parse().map_err(|e| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "account",
                    details: format!("Corrupt db: invalid owner account address '{address}': {e}"),
                })?;
                outputs.push(row.try_convert(address)?);
            }
        }
        Ok(outputs)
    }

    fn confidential_outputs_get_many(
        &mut self,
        resource_address: &ResourceAddress,
        by_account: Option<&ComponentAddress>,
        by_status: Option<OutputStatus>,
    ) -> Result<Vec<ConfidentialOutputModel>, WalletStorageError> {
        const OPERATION: &str = "confidential_outputs_get_many";
        use crate::schema::{accounts, confidential_outputs, vaults};

        // A confidential output has no resource of its own: it takes it from the vault holding it.
        let mut query = confidential_outputs::table
            .inner_join(vaults::table.on(vaults::id.eq(confidential_outputs::vault_id)))
            .inner_join(accounts::table.on(accounts::id.eq(confidential_outputs::account_id)))
            .select((confidential_outputs::all_columns, accounts::address, vaults::address))
            .filter(vaults::resource_address.eq(resource_address.to_string()))
            .into_boxed();

        if let Some(account_addr) = by_account {
            let account_id = accounts::table
                .select(accounts::id)
                .filter(accounts::address.eq(account_addr.to_string()))
                .limit(1)
                .get_result::<i32>(self.connection())
                .optional()
                .map_err(|e| WalletStorageError::general(OPERATION, e))?
                .ok_or_else(|| WalletStorageError::NotFound {
                    operation: OPERATION,
                    entity: "account".to_string(),
                    key: account_addr.to_string(),
                })?;
            query = query.filter(confidential_outputs::account_id.eq(account_id));
        }

        if let Some(status) = by_status {
            query = query.filter(confidential_outputs::status.eq(status.as_key_str()));
        }

        let rows = query
            .order_by(confidential_outputs::id.desc())
            .get_results::<(models::ConfidentialOutput, String, String)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        rows.into_iter()
            .map(|(row, account_address, vault_address)| row.try_into_output(&account_address, &vault_address))
            .collect()
    }

    fn stealth_outputs_get_many(
        &mut self,
        resource_address: &ResourceAddress,
        by_account: Option<&ComponentAddress>,
        by_status: Option<OutputStatus>,
    ) -> Result<Vec<StealthOutputModel>, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_many";
        use crate::schema::{accounts, stealth_outputs};

        let mut query = stealth_outputs::table
            .inner_join(accounts::table.on(accounts::id.eq(stealth_outputs::owner_account_id)))
            .select((stealth_outputs::all_columns, accounts::address))
            .filter(stealth_outputs::resource_address.eq(resource_address.to_string()))
            .into_boxed();

        if let Some(account_addr) = by_account {
            // NOTE: because we also join on accounts table, we cannot use it in the filter directly due to a diesel
            // limitation. Also tried aliases, but didn't immediately work and decided this is fine.
            let account_id = accounts::table
                .select(accounts::id)
                .filter(accounts::address.eq(account_addr.to_string()))
                .limit(1)
                .get_result::<i32>(self.connection())
                .optional()
                .map_err(|e| WalletStorageError::general(OPERATION, e))?
                .ok_or_else(|| WalletStorageError::NotFound {
                    operation: OPERATION,
                    entity: "account".to_string(),
                    key: account_addr.to_string(),
                })?;
            query = query.filter(stealth_outputs::owner_account_id.eq(account_id));
        }

        if let Some(status) = by_status {
            query = query.filter(stealth_outputs::status.eq(status.as_key_str()));
        }

        let rows = query
            .order_by(stealth_outputs::id.desc())
            .get_results::<(models::StealthOutput, String)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        rows.into_iter()
            .map(|(row, address)| {
                let address = address.parse().map_err(|e| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "account",
                    details: format!("Corrupt db: invalid owner account address '{address}': {e}"),
                })?;
                row.try_convert(address)
            })
            .collect()
    }

    fn stealth_outputs_get_unproven_held(&mut self) -> Result<Vec<StealthOutputModel>, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_unproven_held";
        use crate::schema::{accounts, stealth_outputs};

        let rows = stealth_outputs::table
            .inner_join(accounts::table.on(accounts::id.eq(stealth_outputs::owner_account_id)))
            .select((stealth_outputs::all_columns, accounts::address))
            .filter(stealth_outputs::status.eq_any([
                OutputStatus::Unspent.as_key_str(),
                OutputStatus::LockedForSpend.as_key_str(),
            ]))
            .filter(stealth_outputs::is_on_chain.eq(true))
            .filter(stealth_outputs::proven_version.is_null())
            .order_by(stealth_outputs::id.asc())
            .get_results::<(models::StealthOutput, String)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        rows.into_iter()
            .map(|(row, address)| {
                let address = address.parse().map_err(|e| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "account",
                    details: format!("Corrupt db: invalid owner account address '{address}': {e}"),
                })?;
                row.try_convert(address)
            })
            .collect()
    }

    fn stealth_outputs_get_live_resources(
        &mut self,
        account: &ComponentAddress,
    ) -> Result<HashSet<ResourceAddress>, WalletStorageError> {
        const OPERATION: &str = "stealth_outputs_get_live_resources";
        use crate::schema::{accounts, stealth_outputs};

        let resources = stealth_outputs::table
            .inner_join(accounts::table.on(accounts::id.eq(stealth_outputs::owner_account_id)))
            .select(stealth_outputs::resource_address)
            .distinct()
            .filter(accounts::address.eq(account.to_string()))
            .filter(stealth_outputs::status.eq_any([
                OutputStatus::Unspent.as_key_str(),
                OutputStatus::LockedForSpend.as_key_str(),
                OutputStatus::LockedUnconfirmed.as_key_str(),
            ]))
            .load_iter::<String, _>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        resources
            .map(|row| {
                row.map_err(|e| WalletStorageError::general(OPERATION, e))
                    .and_then(|resource| {
                        resource.parse().map_err(|e| WalletStorageError::DecodingError {
                            operation: OPERATION,
                            item: "resource_address",
                            details: format!("Corrupt db: invalid resource address '{resource}': {e}"),
                        })
                    })
            })
            .collect()
    }

    fn transaction_request_get(
        &mut self,
        id: TransactionRequestId,
    ) -> Result<TransactionRequestModel, WalletStorageError> {
        const OPERATION: &str = "transaction_request_get";
        use crate::schema::transaction_requests;

        let row = transaction_requests::table
            .filter(transaction_requests::id.eq(id))
            .first::<models::TransactionRequest>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "transaction_requests".to_string(),
                key: id.to_string(),
            })?;

        transaction_request_from_row(OPERATION, row)
    }

    fn transaction_requests_list(&mut self) -> Result<Vec<TransactionRequestModel>, WalletStorageError> {
        const OPERATION: &str = "transaction_requests_list";
        use crate::schema::transaction_requests;

        transaction_requests::table
            .order_by(transaction_requests::id.desc())
            .get_results::<models::TransactionRequest>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .into_iter()
            .map(|row| transaction_request_from_row(OPERATION, row))
            .collect()
    }

    fn signing_request_get(&mut self, id: SigningRequestId) -> Result<SigningRequestModel, WalletStorageError> {
        const OPERATION: &str = "signing_request_get";
        use crate::schema::signing_requests;

        let row = signing_requests::table
            .filter(signing_requests::id.eq(id))
            .first::<models::SigningRequest>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "signing_requests".to_string(),
                key: id.to_string(),
            })?;

        signing_request_from_row(OPERATION, row)
    }

    fn signing_requests_list(&mut self) -> Result<Vec<SigningRequestModel>, WalletStorageError> {
        const OPERATION: &str = "signing_requests_list";
        use crate::schema::signing_requests;

        signing_requests::table
            .order_by(signing_requests::id.desc())
            .get_results::<models::SigningRequest>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .into_iter()
            .map(|row| signing_request_from_row(OPERATION, row))
            .collect()
    }

    fn signing_requests_count_pending(&mut self) -> Result<u64, WalletStorageError> {
        const OPERATION: &str = "signing_requests_count_pending";
        use crate::schema::signing_requests;

        let now = time::OffsetDateTime::now_utc();
        let now = time::PrimitiveDateTime::new(now.date(), now.time());
        let count = signing_requests::table
            .filter(signing_requests::status.eq(SigningRequestStatus::Pending.as_key_str()))
            .filter(signing_requests::expires_at.ge(now))
            .count()
            .get_result::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        Ok(count.try_into().unwrap_or(0))
    }

    fn locks_get_by_transaction_id(
        &mut self,
        transaction_id: TransactionId,
    ) -> Result<Vec<WalletLockId>, WalletStorageError> {
        use crate::schema::locks;

        locks::table
            .filter(locks::transaction_id.eq(serialize_hex(transaction_id)))
            .select(locks::id)
            .order_by(locks::id.asc())
            .get_results::<i32>(self.connection())
            .map_err(|e| WalletStorageError::general("locks_get_by_transaction_id", e))
    }

    fn locks_get(&mut self, lock_id: WalletLockId) -> Result<WalletLock, WalletStorageError> {
        const OPERATION: &str = "locks_get";
        use crate::schema::locks;

        locks::table
            .filter(locks::id.eq(lock_id))
            .first::<models::Lock>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "locks".to_string(),
                key: lock_id.to_string(),
            })?
            .try_into_wallet_lock()
    }

    fn non_fungible_token_get_by_nft_id(
        &mut self,
        resource_address: ResourceAddress,
        nft_id: NonFungibleId,
    ) -> Result<NonFungibleToken, WalletStorageError> {
        use crate::schema::{non_fungible_tokens, vaults};

        let non_fungible_token = non_fungible_tokens::table
            .filter(non_fungible_tokens::resource_id.eq(resource_address.to_string()))
            .filter(non_fungible_tokens::nft_id.eq(nft_id.to_string()))
            .first::<crate::models::NonFungibleToken>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("non_fungible_token_get_by_nft_id", e))?;
        let non_fungible_token = non_fungible_token.ok_or_else(|| WalletStorageError::NotFound {
            operation: "non_fungible_token_get_by_nft_id",
            entity: "non_fungible_tokens".to_string(),
            key: nft_id.to_string(),
        })?;

        let vault_id = non_fungible_token.vault_id;
        let vault_address = vaults::table
            .select(vaults::address)
            .filter(vaults::id.eq(vault_id))
            .first::<String>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("accounts_get_by_vault", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "non_fungible_token_get_by_nft_id",
                entity: "non_fungible_tokens".to_string(),
                key: format!("{}", vault_id),
            })?;
        let vault_address = VaultId::from_str(&vault_address).map_err(|e| WalletStorageError::DecodingError {
            details: e.to_string(),
            item: "non_fungible_tokens",
            operation: "non_fungible_token_get_by_nft_id",
        })?;
        non_fungible_token.try_into_non_fungible_token(vault_address)
    }

    fn non_fungible_token_get_ids_by_vault_id(
        &mut self,
        vault_id: &VaultId,
        limit: u64,
        offset: u64,
    ) -> Result<HashSet<NonFungibleId>, WalletStorageError> {
        const OPERATION: &str = "non_fungible_token_get_ids_by_vault_id";
        use crate::schema::{non_fungible_tokens, vaults};

        let vault_id = vaults::table
            .select(vaults::id)
            .filter(vaults::address.eq(vault_id.to_string()))
            .first::<i32>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        let non_fungibles = non_fungible_tokens::table
            .select(non_fungible_tokens::nft_id)
            .filter(non_fungible_tokens::vault_id.eq(vault_id))
            .limit(limit as i64)
            .offset(offset as i64)
            .get_results::<String>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        non_fungibles
            .into_iter()
            .map(|nft_id| {
                NonFungibleId::try_from_canonical_string(&nft_id).map_err(|e| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "non_fungible_tokens.nft_id",
                    details: format!("{:?}", e),
                })
            })
            .collect()
    }

    fn non_fungible_token_get_all(
        &mut self,
        account: ComponentAddress,
        limit: u64,
        offset: u64,
    ) -> Result<Vec<NonFungibleToken>, WalletStorageError> {
        use crate::schema::{accounts, non_fungible_tokens, vaults};

        let vault_ids = vaults::table
            .select(vaults::id)
            .left_join(accounts::table.on(accounts::id.eq(vaults::account_id)))
            .filter(accounts::address.eq(account.to_string()))
            .get_results::<i32>(self.connection())
            .map_err(|e| WalletStorageError::general("non_fungible_token_get_all", e))?;

        let non_fungibles = non_fungible_tokens::table
            .left_join(vaults::table.on(vaults::id.eq(non_fungible_tokens::vault_id)))
            .select((non_fungible_tokens::all_columns, vaults::all_columns.nullable()))
            .filter(non_fungible_tokens::vault_id.eq_any(vault_ids))
            .limit(limit as i64)
            .offset(offset as i64)
            .load::<(models::NonFungibleToken, Option<models::Vault>)>(self.connection())
            .map_err(|e| WalletStorageError::general("non_fungible_token_get_all", e))?;

        non_fungibles
            .into_iter()
            .map(|(n, vault)| {
                let vault = vault.ok_or_else(|| WalletStorageError::DataInconsistent {
                    operation: "non_fungible_token_get_all",
                    details: format!("Vault not found for nft: {}", n.nft_id),
                })?;
                let vault_id = VaultId::from_str(&vault.address).map_err(|e| WalletStorageError::DecodingError {
                    details: format!("Failed to convert vault address to VaultId: {}", e),
                    item: "vault_id",
                    operation: "non_fungible_token_get_all",
                })?;
                n.try_into_non_fungible_token(vault_id)
            })
            .collect()
    }

    fn non_fungible_token_get_resource_address(
        &mut self,
        nft_id: NonFungibleId,
    ) -> Result<ResourceAddress, WalletStorageError> {
        use crate::schema::{non_fungible_tokens, vaults};

        let vault_id = non_fungible_tokens::table
            .filter(non_fungible_tokens::nft_id.eq(nft_id.to_string()))
            .select(non_fungible_tokens::vault_id)
            .first::<i32>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("non_fungible_token_get_resource_address", e))?;
        let vault_id = vault_id.ok_or_else(|| WalletStorageError::NotFound {
            operation: "non_fungible_token_get_resource_address",
            entity: "non_fungible_tokens".to_string(),
            key: nft_id.to_string(),
        })?;

        let resource_address = vaults::table
            .filter(vaults::id.eq(vault_id))
            .select(vaults::resource_address)
            .first::<String>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("non_fungible_token_get_resource_address", e))?;
        let resource_address = resource_address.ok_or_else(|| WalletStorageError::NotFound {
            operation: "non_fungible_token_get_resource_address",
            entity: "non_fungible_tokens".to_string(),
            key: nft_id.to_string(),
        })?;

        ResourceAddress::from_str(&resource_address).map_err(|e| WalletStorageError::DecodingError {
            item: "non_fungible_tokens",
            operation: "non_fungible_token_get_resource_address",
            details: e.to_string(),
        })
    }

    fn webauthn_has_any_registration(&mut self) -> Result<bool, WalletStorageError> {
        use crate::schema::webauthn_registration_passkeys;
        diesel::select(diesel::dsl::exists(
            webauthn_registration_passkeys::table.select(webauthn_registration_passkeys::id),
        ))
        .get_result(self.connection())
        .map_err(|e| WalletStorageError::general("webauthn_has_any_registration", e))
    }

    fn webauthn_reg_fetch_all_passkeys(&mut self) -> Result<Vec<Passkey>, WalletStorageError> {
        Ok(self
            .webauthn_reg_list_passkeys()?
            .into_iter()
            .map(|value| value.passkey)
            .collect())
    }

    fn webauthn_reg_list_passkeys(&mut self) -> Result<Vec<WebauthnRegistrationPasskeyModel>, WalletStorageError> {
        use crate::schema::webauthn_registration_passkeys;
        webauthn_registration_passkeys::table
            .order(webauthn_registration_passkeys::id.asc())
            .select(WebauthnRegistrationPasskey::as_select())
            .load::<WebauthnRegistrationPasskey>(self.connection())
            .map_err(|e| WalletStorageError::general("webauthn_reg_list_passkeys", e))?
            .iter()
            .map(|model| {
                WebauthnRegistrationPasskeyModel::try_from(model).map_err(|e| WalletStorageError::DecodingError {
                    operation: "webauthn_reg_fetch_all_passkeys",
                    item: "webauthn passkey",
                    details: e.to_string(),
                })
            })
            .collect()
    }

    fn authored_templates_exists_by_address(&mut self, address: &TemplateAddress) -> Result<bool, WalletStorageError> {
        use crate::schema::authored_templates;
        let address_hex = format!("{}", address);
        let address_count = authored_templates::table
            .filter(authored_templates::address.eq(address_hex))
            .count()
            .first::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general("authored_templates_exists_by_address", e))?;
        Ok(address_count > 0)
    }

    fn authored_templates_get_by_address(
        &mut self,
        address: &TemplateAddress,
    ) -> Result<AuthoredTemplateModel, WalletStorageError> {
        const OPERATION: &str = "authored_templates_get_by_address";
        use crate::schema::authored_templates;
        let address_hex = format!("{}", address);
        let model = authored_templates::table
            .filter(authored_templates::address.eq(address_hex))
            .first::<AuthoredTemplate>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "authored_template".to_string(),
                key: address.to_string(),
            })?;

        AuthoredTemplateModel::try_from(&model).map_err(|e| WalletStorageError::DecodingError {
            operation: OPERATION,
            item: "authored_template",
            details: format!("Corrupt db: invalid authored template record found: {:?}", e),
        })
    }

    fn authored_templates_get_many(
        &mut self,
        author_public_key: Option<&RistrettoPublicKeyBytes>,
        page: u64,
        page_size: u64,
    ) -> Result<(Vec<AuthoredTemplateModel>, u64), WalletStorageError> {
        use crate::schema::authored_templates;

        let author_public_key_str = author_public_key.map(serialize_hex);

        let mut query = authored_templates::table.into_boxed();
        if let Some(author_public_key_str) = &author_public_key_str {
            query = query.filter(authored_templates::author_public_key.eq(author_public_key_str))
        }

        let total_templates_for_key_index = query
            .count()
            .first::<i64>(self.connection())
            .map_err(|e| WalletStorageError::general("count_authored_templates_fetch_by_key_index", e))?;

        let mut query = authored_templates::table.into_boxed();

        if let Some(author_public_key_str) = &author_public_key_str {
            query = query.filter(authored_templates::author_public_key.eq(author_public_key_str));
        }
        let templates = query
            .limit(i64::try_from(page_size).unwrap_or(i64::MAX))
            .offset(i64::try_from(page.saturating_mul(page_size)).unwrap_or(i64::MAX))
            .select(AuthoredTemplate::as_select())
            .load::<AuthoredTemplate>(self.connection())
            .map_err(|e| WalletStorageError::general("authored_templates_fetch_by_key_index", e))?
            .iter()
            .filter_map(|model| match AuthoredTemplateModel::try_from(model) {
                Ok(model) => Some(model),
                Err(error) => {
                    warn!(target: LOG_TARGET, "Invalid authored template record found: {:?}", error);
                    None
                },
            })
            .collect::<Vec<AuthoredTemplateModel>>();

        Ok((templates, total_templates_for_key_index as u64))
    }

    fn shard_state_version_get(
        &mut self,
        account: &ComponentAddress,
        resource: &ResourceAddress,
    ) -> Result<HashMap<Shard, StateVersion>, WalletStorageError> {
        const OPERATION: &str = "shard_state_version_get";
        use crate::schema::{accounts, resources, shard_state_versions};

        let row = shard_state_versions::table
            .select((shard_state_versions::shard, shard_state_versions::state_version))
            .filter(
                shard_state_versions::account_id.eq(accounts::table
                    .select(accounts::id)
                    .filter(accounts::address.eq(account.to_string()))
                    .limit(1)
                    .single_value()
                    .assume_not_null()),
            )
            .filter(
                shard_state_versions::resource_id.eq(resources::table
                    .select(resources::id)
                    .filter(resources::address.eq(resource.to_string()))
                    .limit(1)
                    .single_value()
                    .assume_not_null()),
            )
            .get_results::<(i32, i64)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        let mut versions = HashMap::with_capacity(row.len());
        for (shard, version) in row {
            versions.insert(Shard::from(shard as u32), StateVersion::new(sql_to_u64(version)));
        }
        Ok(versions)
    }

    fn shard_state_version_claims_get(
        &mut self,
        account: &ComponentAddress,
        resource: &ResourceAddress,
    ) -> Result<HashMap<Shard, ClaimedStateVersion>, WalletStorageError> {
        const OPERATION: &str = "shard_state_version_claims_get";
        use crate::schema::{accounts, resources, shard_state_version_claims};

        let rows = shard_state_version_claims::table
            .select((
                shard_state_version_claims::shard,
                shard_state_version_claims::state_version,
                shard_state_version_claims::first_state_version,
                shard_state_version_claims::verified_epoch,
            ))
            .filter(
                shard_state_version_claims::account_id.eq(accounts::table
                    .select(accounts::id)
                    .filter(accounts::address.eq(account.to_string()))
                    .limit(1)
                    .single_value()
                    .assume_not_null()),
            )
            .filter(
                shard_state_version_claims::resource_id.eq(resources::table
                    .select(resources::id)
                    .filter(resources::address.eq(resource.to_string()))
                    .limit(1)
                    .single_value()
                    .assume_not_null()),
            )
            .get_results::<(i32, i64, i64, Option<i64>)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        Ok(rows
            .into_iter()
            .map(|(shard, state_version, first_state_version, verified_epoch)| {
                (Shard::from(shard as u32), ClaimedStateVersion {
                    state_version: StateVersion::new(sql_to_u64(state_version)),
                    first_state_version: StateVersion::new(sql_to_u64(first_state_version)),
                    verified_epoch: verified_epoch.map(|epoch| Epoch(sql_to_u64(epoch))),
                })
            })
            .collect())
    }

    fn utxo_process_queue_fetch_batch(
        &mut self,
        after: Option<UtxoProcessQueueCursor>,
        batch_size: usize,
    ) -> Result<UtxoProcessQueueBatch, WalletStorageError> {
        const OPERATION: &str = "utxo_process_queue_fetch_batch";
        use crate::schema::{accounts, utxo_process_queue};

        let after_id = after.map_or(i32::MIN, |cursor| i32::try_from(cursor.0).unwrap_or(i32::MAX));
        let rows = utxo_process_queue::table
            .inner_join(accounts::table.on(accounts::id.eq(utxo_process_queue::account_id)))
            .select((utxo_process_queue::all_columns, accounts::address.assume_not_null()))
            .filter(utxo_process_queue::id.gt(after_id))
            .order(utxo_process_queue::id.asc())
            .limit(i64::try_from(batch_size).unwrap_or(i64::MAX))
            .get_results::<(models::UtxoProcessQueue, String)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        // Every queued row of the batch's pairs, of any account and in any batch
        let pair_rows = utxo_process_queue::table
            .inner_join(accounts::table.on(accounts::id.eq(utxo_process_queue::account_id)))
            .select((
                utxo_process_queue::id,
                accounts::address.assume_not_null(),
                utxo_process_queue::generation,
                utxo_process_queue::resource_address,
                utxo_process_queue::utxo_tag,
                utxo_process_queue::public_nonce,
                utxo_process_queue::shard,
                utxo_process_queue::state_version,
            ))
            .filter(utxo_process_queue::public_nonce.eq_any(rows.iter().map(|(row, _)| &row.public_nonce)))
            .order(utxo_process_queue::id.asc())
            .get_results::<(i32, String, i64, String, i32, String, Option<i32>, Option<i64>)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;
        let mut pairs = HashMap::<(String, i32, String), QueuedPair>::new();
        for (id, account_addr, generation, resource_address, tag, public_nonce, shard, state_version) in pair_rows {
            let unspent_at = shard.zip(state_version).map(|(shard, state_version)| {
                (Shard::from(shard as u32), StateVersion::new(sql_to_u64(state_version)))
            });
            let entry = QueuedEntry {
                id: i64::from(id),
                account: parse_queued_account_address(&account_addr)?,
                generation: sql_to_u64(generation),
            };
            pairs
                .entry((resource_address, tag, public_nonce))
                .and_modify(|pair| {
                    pair.unspent_at = QueuedUtxo::merge_unspent_at(pair.unspent_at, unspent_at);
                    pair.entries.push(entry);
                })
                .or_insert_with(|| QueuedPair {
                    entries: vec![entry],
                    unspent_at,
                });
        }

        let mut result = HashMap::new();
        for (row, _) in &rows {
            let resource_address =
                ResourceAddress::from_str(&row.resource_address).map_err(|e| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "resource_address",
                    details: format!("Corrupt db: invalid resource address '{}': {}", row.resource_address, e),
                })?;
            let tag = UtxoTag::new(row.utxo_tag as u32);
            let public_nonce = deserialize_hex_try_from(&row.public_nonce)?;
            let Some(pair) = pairs.get(&(row.resource_address.clone(), row.utxo_tag, row.public_nonce.clone())) else {
                // Read in the same transaction as the row itself
                return Err(WalletStorageError::general(
                    OPERATION,
                    format!("queued row {} is missing from the rows of its pair", row.id),
                ));
            };
            result
                .entry(resource_address)
                .or_insert_with(HashMap::new)
                .insert((tag, public_nonce), pair.clone());
        }

        Ok(UtxoProcessQueueBatch {
            entries: result,
            last: rows.last().map(|(row, _)| UtxoProcessQueueCursor(i64::from(row.id))),
        })
    }

    fn utxo_process_queue_is_current(&mut self, entries: &[QueuedEntry]) -> Result<bool, WalletStorageError> {
        const OPERATION: &str = "utxo_process_queue_is_current";
        use crate::schema::utxo_process_queue;

        for entry in entries {
            let Ok(id) = i32::try_from(entry.id) else {
                return Ok(false);
            };
            let count = utxo_process_queue::table
                .filter(utxo_process_queue::id.eq(id))
                .filter(utxo_process_queue::generation.eq(u64_to_sql(entry.generation)))
                .count()
                .get_result::<i64>(self.connection())
                .map_err(|e| WalletStorageError::general(OPERATION, e))?;
            if count == 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn utxo_unheld_spends_watermark(&mut self) -> Result<u64, WalletStorageError> {
        const OPERATION: &str = "utxo_unheld_spends_watermark";
        use crate::schema::utxo_unheld_spends;

        let max = utxo_unheld_spends::table
            .select(diesel::dsl::max(utxo_unheld_spends::id))
            .get_result::<Option<i32>>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;
        Ok(max.map_or(0, |id| u64::try_from(id).unwrap_or(0)))
    }

    fn utxo_unheld_spends_any_after(
        &mut self,
        resource_address: &ResourceAddress,
        watermark: u64,
        commitments: &[PedersenCommitmentBytes],
    ) -> Result<bool, WalletStorageError> {
        const OPERATION: &str = "utxo_unheld_spends_any_after";
        use crate::schema::utxo_unheld_spends;

        if commitments.is_empty() {
            return Ok(false);
        }
        let watermark = i32::try_from(watermark).unwrap_or(i32::MAX);
        diesel::select(diesel::dsl::exists(
            utxo_unheld_spends::table
                .filter(utxo_unheld_spends::resource_address.eq(resource_address.to_string()))
                .filter(utxo_unheld_spends::id.gt(watermark))
                .filter(utxo_unheld_spends::commitment.eq_any(commitments.iter().map(serialize_hex))),
        ))
        .get_result(self.connection())
        .map_err(|e| WalletStorageError::general(OPERATION, e))
    }

    fn utxo_process_queue_has_entries(
        &mut self,
        account: &ComponentAddress,
        resource: &ResourceAddress,
    ) -> Result<bool, WalletStorageError> {
        const OPERATION: &str = "utxo_process_queue_has_entries";
        use crate::schema::{accounts, utxo_process_queue};

        let exists = diesel::select(diesel::dsl::exists(
            utxo_process_queue::table
                .inner_join(accounts::table.on(accounts::id.eq(utxo_process_queue::account_id)))
                .filter(accounts::address.eq(account.to_string()))
                .filter(utxo_process_queue::resource_address.eq(resource.to_string())),
        ))
        .get_result::<bool>(self.connection())
        .map_err(|e| WalletStorageError::general(OPERATION, e))?;
        Ok(exists)
    }

    fn address_book_get(&mut self, name: &str) -> Result<AddressBookEntry, WalletStorageError> {
        use crate::schema::address_book;

        let row = address_book::table
            .filter(address_book::name.eq(name))
            .first::<models::AddressBookEntry>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("address_book_get", e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: "address_book_get",
                entity: "address_book_entry".to_string(),
                key: name.to_string(),
            })?;

        Ok(AddressBookEntry {
            id: row.id,
            name: row.name,
            address: row.address,
            note: row.note,
        })
    }

    fn address_book_get_all(&mut self) -> Result<Vec<AddressBookEntry>, WalletStorageError> {
        use crate::schema::address_book;

        let rows = address_book::table
            .order(address_book::name.asc())
            .load::<models::AddressBookEntry>(self.connection())
            .map_err(|e| WalletStorageError::general("address_book_get_all", e))?;

        Ok(rows
            .into_iter()
            .map(|row| AddressBookEntry {
                id: row.id,
                name: row.name,
                address: row.address,
                note: row.note,
            })
            .collect())
    }

    fn api_key_find_active_by_hash(&mut self, key_hash: &str) -> Result<Option<ApiKey>, WalletStorageError> {
        use crate::schema::api_keys;

        // Active filter pushed to SQL so the authenticator never sees a
        // row that should be excluded: revoked keys, and keys whose
        // `expires_at` has passed. The auth path returns `None` for both,
        // surfaced as the same `ApiKeyInvalidOrRevoked` error so an
        // attacker can't distinguish "revoked" from "expired" from "never
        // existed" via response shape.
        let now = time::OffsetDateTime::now_utc();
        let now = time::PrimitiveDateTime::new(now.date(), now.time());
        let row = api_keys::table
            .filter(api_keys::key_hash.eq(key_hash))
            .filter(api_keys::revoked_at.is_null())
            .filter(api_keys::expires_at.is_null().or(api_keys::expires_at.gt(Some(now))))
            .first::<models::ApiKey>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general("api_key_find_active_by_hash", e))?;

        Ok(row.map(map_api_key_row))
    }

    fn api_key_list(&mut self, include_revoked: bool) -> Result<Vec<ApiKey>, WalletStorageError> {
        use crate::schema::api_keys;

        // Active first (revoked_at IS NULL ranks before NOT NULL on SQLite
        // because NULL sorts before any value), then most-recently-created.
        // The admin UI typically wants active keys near the top of the
        // list. Revoked rows are filtered out by default — admins opt in
        // via `include_revoked=true` to see historical audit data. Expired
        // keys stay in the list regardless (they're useful audit context).
        let mut query = api_keys::table
            .order((api_keys::revoked_at.asc(), api_keys::created_at.desc()))
            .into_boxed();
        if !include_revoked {
            query = query.filter(api_keys::revoked_at.is_null());
        }
        let rows = query
            .load::<models::ApiKey>(self.connection())
            .map_err(|e| WalletStorageError::general("api_key_list", e))?;

        Ok(rows.into_iter().map(map_api_key_row).collect())
    }

    fn api_key_get_by_id(&mut self, id: i32) -> Result<ApiKey, WalletStorageError> {
        const OPERATION: &str = "api_key_get_by_id";
        use crate::schema::api_keys;

        let row = api_keys::table
            .filter(api_keys::id.eq(id))
            .first::<models::ApiKey>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;

        Ok(map_api_key_row(row))
    }

    fn trusted_validator_sets_get(&mut self, epoch: Epoch) -> Result<TrustedValidatorSetHash, WalletStorageError> {
        const OPERATION: &str = "trusted_validator_sets_get";
        use crate::schema::trusted_validator_sets;

        let validator_set = trusted_validator_sets::table
            .select(trusted_validator_sets::validator_set)
            .filter(trusted_validator_sets::epoch.eq(u64_to_sql(epoch.as_u64())))
            .first::<String>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
            .ok_or_else(|| WalletStorageError::NotFound {
                operation: OPERATION,
                entity: "trusted_validator_set".to_string(),
                key: epoch.to_string(),
            })?;
        deserialize_json(validator_set)
    }

    fn trusted_validator_sets_get_anchor(&mut self) -> Result<Option<AnchoredValidatorSet>, WalletStorageError> {
        const OPERATION: &str = "trusted_validator_sets_get_anchor";
        use crate::schema::trusted_validator_sets;

        let Some(row) = trusted_validator_sets::table
            .filter(trusted_validator_sets::anchor.is_not_null())
            .order(trusted_validator_sets::epoch.desc())
            .first::<models::TrustedValidatorSet>(self.connection())
            .optional()
            .map_err(|e| WalletStorageError::general(OPERATION, e))?
        else {
            return Ok(None);
        };
        let anchor = row.anchor.as_deref().unwrap_or_default();
        Ok(Some(AnchoredValidatorSet {
            validator_set: deserialize_json(&row.validator_set)?,
            anchor: anchor
                .parse::<ValidatorSetAnchor>()
                .map_err(|_| WalletStorageError::DecodingError {
                    operation: OPERATION,
                    item: "trusted_validator_set",
                    details: format!("Failed to parse validator set anchor: {anchor}"),
                })?,
            anchored_at: row.created_at,
        }))
    }

    fn validator_set_reanchors_get_latest(
        &mut self,
        limit: u64,
    ) -> Result<Vec<ValidatorSetReanchor>, WalletStorageError> {
        const OPERATION: &str = "validator_set_reanchors_get_latest";
        use crate::schema::wallet_events;

        let rows = wallet_events::table
            .select((wallet_events::event_data, wallet_events::created_at))
            .filter(wallet_events::event_type.eq(WalletEventType::ValidatorSetReanchored.to_string()))
            .order(wallet_events::id.desc())
            .limit(i64::try_from(limit).unwrap_or(i64::MAX))
            .load::<(String, time::PrimitiveDateTime)>(self.connection())
            .map_err(|e| WalletStorageError::general(OPERATION, e))?;
        rows.into_iter()
            .map(|(event_data, reanchored_at)| {
                Ok(ValidatorSetReanchor {
                    event: deserialize_json(&event_data)?,
                    reanchored_at,
                })
            })
            .collect()
    }
}

/// Convert the storage-layer `models::ApiKey` row into the SDK-level
/// `ApiKey`. Kept as a free fn so the reader module doesn't depend on the
/// writer module (and vice versa).
fn map_api_key_row(row: models::ApiKey) -> ApiKey {
    ApiKey {
        id: row.id,
        name: row.name,
        key_hash: row.key_hash,
        permissions: row.permissions,
        created_at: row.created_at,
        last_used_at: row.last_used_at,
        revoked_at: row.revoked_at,
        expires_at: row.expires_at,
    }
}

impl Drop for ReadTransaction<'_> {
    fn drop(&mut self) {
        if !self.is_done &&
            let Err(err) = self.rollback_internal()
        {
            error!(target: LOG_TARGET, "Failed to rollback transaction: {}", err);
        }
    }
}

fn parse_queued_account_address(address: &str) -> Result<ComponentAddress, WalletStorageError> {
    address.parse().map_err(|e| WalletStorageError::DecodingError {
        operation: "utxo_process_queue_fetch_batch",
        item: "account_address",
        details: format!("Corrupt db: invalid account address '{}': {}", address, e),
    })
}

#[cfg(test)]
mod tests {
    use tari_ootle_wallet_sdk::{
        models::KeyId,
        storage::{CommittableStore, ReadableWalletStore, WalletStoreWriter, WriteableWalletStore},
    };
    use tari_template_lib_types::{EncryptedData, stealth::SpendAuthorization};

    use super::*;
    use crate::SqliteWalletStore;

    fn sample_passkey(cred_id_b64: &str) -> Passkey {
        serde_json::from_value(serde_json::json!({
            "cred": {
                "cred_id": cred_id_b64,
                "cred": {
                    "type_": "ES256",
                    "key": {
                        "EC_EC2": {
                            "curve": "SECP256R1",
                            "x": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
                            "y": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"
                        }
                    }
                },
                "counter": 0,
                "transports": null,
                "user_verified": true,
                "backup_eligible": false,
                "backup_state": false,
                "registration_policy": "required",
                "extensions": {},
                "attestation": { "data": "None", "metadata": "None" },
                "attestation_format": "none"
            }
        }))
        .unwrap()
    }

    #[test]
    fn an_undecodable_passkey_is_an_error() {
        let store = SqliteWalletStore::try_open(":memory:").unwrap();
        store.run_migrations().unwrap();
        let mut tx = store.create_read_tx().unwrap();
        sql_query("INSERT INTO webauthn_registrations (id, username) VALUES (1, 'owner')")
            .execute(tx.connection())
            .unwrap();
        sql_query("INSERT INTO webauthn_registration_passkeys (registration_id, passkey) VALUES (1, x'00')")
            .execute(tx.connection())
            .unwrap();

        assert!(tx.webauthn_has_any_registration().unwrap());
        let err = tx.webauthn_reg_fetch_all_passkeys().unwrap_err();
        assert!(matches!(err, WalletStorageError::DecodingError { .. }), "{err}");
    }

    #[test]
    fn multiple_passkeys_under_same_username_round_trip() {
        let store = SqliteWalletStore::try_open(":memory:").unwrap();
        store.run_migrations().unwrap();

        let pk1 = sample_passkey("AAECAwQFBgcICQoLDA0ODw");
        let pk2 = sample_passkey("EBESExQVFhcYGRobHB0eHw");

        let (id1, id2) = {
            let mut tx = store.create_write_tx().unwrap();
            let id1 = tx
                .webauthn_reg_insert("tari-wallet-webui".to_string(), "Laptop".to_string(), pk1.clone())
                .unwrap();
            let id2 = tx
                .webauthn_reg_insert("tari-wallet-webui".to_string(), "YubiKey".to_string(), pk2.clone())
                .unwrap();
            tx.commit().unwrap();
            (id1, id2)
        };

        {
            let mut tx = store.create_read_tx().unwrap();
            assert!(tx.webauthn_has_any_registration().unwrap());
            let list = tx.webauthn_reg_list_passkeys().unwrap();
            assert_eq!(list.len(), 2);
            assert_eq!(list[0].id, id1);
            assert_eq!(list[0].label, "Laptop");
            assert!(list[0].last_used_at.is_none());
            assert_eq!(list[1].id, id2);
            assert_eq!(list[1].label, "YubiKey");
            assert!(list[1].last_used_at.is_none());
        }

        {
            let mut tx = store.create_write_tx().unwrap();
            tx.webauthn_reg_update_passkey(&pk1).unwrap();
            tx.webauthn_reg_rename_passkey(id2, "YubiKey 5C").unwrap();
            tx.webauthn_reg_delete_passkey(id1).unwrap();
            tx.commit().unwrap();
        }

        {
            let mut tx = store.create_read_tx().unwrap();
            let list = tx.webauthn_reg_list_passkeys().unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].id, id2);
            assert_eq!(list[0].label, "YubiKey 5C");
        }
    }

    fn locked_stealth_output(
        owner_account: ComponentAddress,
        resource_address: ResourceAddress,
        commitment_byte: u8,
        key_ids: (KeyId, Option<KeyId>),
        lock_id: WalletLockId,
    ) -> StealthOutputModel {
        let (view_only_key_id, owner_key_id) = key_ids;
        StealthOutputModel {
            owner_account,
            resource_address,
            commitment: PedersenCommitmentBytes::from_array([commitment_byte; 32]),
            value: 100,
            sender_public_nonce: RistrettoPublicKeyBytes::default(),
            view_only_key_id,
            owner_key_id,
            encrypted_data: EncryptedData::try_from(vec![0u8; EncryptedData::min_size()]).unwrap(),
            tag_byte: UtxoTag::new(0),
            memo: None,
            auth: SpendAuthorization::Key(RistrettoPublicKeyBytes::default()),
            minimum_value_promise: 0,
            status: OutputStatus::LockedForSpend,
            is_burnt: false,
            is_frozen: false,
            is_on_chain: true,
            is_condition_spendable: true,
            lock_id: Some(lock_id),
            proven_up: None,
            spent_version: None,
        }
    }

    fn locked_confidential_output(
        account_address: ComponentAddress,
        vault_id: VaultId,
        commitment_byte: u8,
        key_ids: (KeyId, Option<KeyId>),
        lock_id: WalletLockId,
    ) -> ConfidentialOutputModel {
        let (view_only_key_id, owner_key_id) = key_ids;
        ConfidentialOutputModel {
            account_address,
            vault_id,
            commitment: PedersenCommitmentBytes::from_array([commitment_byte; 32]),
            value: Amount::from(100u64),
            sender_public_nonce: None,
            view_only_key_id,
            owner_key_id,
            encrypted_data: EncryptedData::try_from(vec![0u8; EncryptedData::min_size()]).unwrap(),
            public_asset_tag: None,
            memo: None,
            status: OutputStatus::LockedForSpend,
            lock_id: Some(lock_id),
        }
    }

    #[test]
    fn get_locked_by_lock_id_preserves_each_outputs_account_across_multiple_accounts() {
        use std::collections::HashSet;

        use tari_ootle_common_types::{Epoch, SubstateVersion};
        use tari_ootle_wallet_sdk::models::{KeyBranch, LockOwner};
        use tari_template_lib_types::{ObjectKey, ResourceType};

        let store = SqliteWalletStore::try_open(":memory:").unwrap();
        store.run_migrations().unwrap();

        let acct_a = ComponentAddress::from_array([1u8; 32]);
        let acct_b = ComponentAddress::from_array([2u8; 32]);
        let vault_a = VaultId::new([10u8; 32].into());
        let vault_b = VaultId::new([20u8; 32].into());
        let resource = ResourceAddress::new(ObjectKey::from_array([9u8; ObjectKey::LENGTH]));
        let view_key = KeyId::derived(KeyBranch::ViewOnlyKey, 0);
        let owner_key = Some(KeyId::derived(KeyBranch::Account, 0));

        let lock_id = {
            let mut tx = store.create_write_tx().unwrap();
            for (name, addr, vault, owner_pk) in [("a", acct_a, vault_a, 1u8), ("b", acct_b, vault_b, 2u8)] {
                tx.accounts_insert(
                    Some(name),
                    &addr,
                    view_key,
                    owner_key,
                    &RistrettoPublicKeyBytes::from([owner_pk; 32]),
                    &HashSet::new(),
                    Epoch(0),
                    true,
                    false,
                )
                .unwrap();
                tx.vaults_insert(VaultModel {
                    account_address: addr,
                    id: vault,
                    vault_version: SubstateVersion::new(0),
                    resource_address: resource,
                    resource_type: ResourceType::Confidential,
                    revealed_balance: Amount::ZERO,
                    locked_revealed_balance: Amount::ZERO,
                    confidential_balance: Amount::ZERO,
                    token_symbol: None,
                    divisibility: 0,
                })
                .unwrap();
            }
            let lock_id = tx.locks_create(None, LockOwner::Wallet).unwrap();
            for (byte, addr, vault) in [(1u8, acct_a, vault_a), (2u8, acct_b, vault_b)] {
                tx.stealth_outputs_insert(&locked_stealth_output(
                    addr,
                    resource,
                    byte,
                    (view_key, owner_key),
                    lock_id,
                ))
                .unwrap();
                tx.confidential_outputs_insert(locked_confidential_output(
                    addr,
                    vault,
                    byte + 10,
                    (view_key, owner_key),
                    lock_id,
                ))
                .unwrap();
            }
            tx.commit().unwrap();
            lock_id
        };

        let mut tx = store.create_read_tx().unwrap();
        let stealth = tx.stealth_outputs_get_locked_by_lock_id(lock_id).unwrap();
        let stealth_by_commitment = stealth
            .into_iter()
            .map(|o| (o.commitment, o.owner_account))
            .collect::<HashSet<_>>();
        assert_eq!(
            stealth_by_commitment,
            HashSet::from([
                (PedersenCommitmentBytes::from_array([1u8; 32]), acct_a),
                (PedersenCommitmentBytes::from_array([2u8; 32]), acct_b),
            ])
        );

        let confidential = tx.confidential_outputs_get_locked_by_lock_id(lock_id).unwrap();
        let confidential_by_commitment = confidential
            .into_iter()
            .map(|o| (o.commitment, o.account_address))
            .collect::<HashSet<_>>();
        assert_eq!(
            confidential_by_commitment,
            HashSet::from([
                (PedersenCommitmentBytes::from_array([11u8; 32]), acct_a),
                (PedersenCommitmentBytes::from_array([12u8; 32]), acct_b),
            ])
        );
    }

    #[test]
    fn webauthn_reg_clear_all_removes_all_passkeys_and_preserves_api_keys() {
        let store = SqliteWalletStore::try_open(":memory:").unwrap();
        store.run_migrations().unwrap();

        {
            let mut tx = store.create_write_tx().unwrap();
            tx.webauthn_reg_insert(
                "owner".to_string(),
                "Primary".to_string(),
                sample_passkey("AAECAwQFBgcICQoLDA0ODw"),
            )
            .unwrap();
            tx.api_key_insert("automation", "deadbeef", "admin", None).unwrap();
            tx.commit().unwrap();
        }

        {
            let mut tx = store.create_read_tx().unwrap();
            assert!(tx.webauthn_has_any_registration().unwrap());
            assert_eq!(tx.webauthn_reg_fetch_all_passkeys().unwrap().len(), 1);
            assert!(tx.api_key_find_active_by_hash("deadbeef").unwrap().is_some());
        }

        let deleted = store.with_write_tx(|tx| tx.webauthn_reg_clear_all()).unwrap();
        assert_eq!(deleted, 1);

        {
            let mut tx = store.create_read_tx().unwrap();
            assert!(!tx.webauthn_has_any_registration().unwrap());
            assert!(tx.webauthn_reg_fetch_all_passkeys().unwrap().is_empty());
            // API keys are preserved across passkey resets.
            assert!(tx.api_key_find_active_by_hash("deadbeef").unwrap().is_some());
        }

        // After reset, a new initial registration under the same username succeeds.
        store
            .with_write_tx(|tx| {
                tx.webauthn_reg_insert(
                    "owner".to_string(),
                    "Primary".to_string(),
                    sample_passkey("AAECAwQFBgcICQoLDA0ODw"),
                )
            })
            .unwrap();
        let mut tx = store.create_read_tx().unwrap();
        assert!(tx.webauthn_has_any_registration().unwrap());
    }

    /// A store holding one account and one resource.
    fn store_with_account_and_resource() -> (SqliteWalletStore, ComponentAddress, ResourceAddress) {
        use std::collections::HashSet;

        use tari_ootle_common_types::Epoch;
        use tari_ootle_wallet_sdk::models::KeyBranch;
        use tari_template_lib_types::ObjectKey;

        let store = SqliteWalletStore::try_open(":memory:").unwrap();
        store.run_migrations().unwrap();

        let acct = ComponentAddress::from_array([1u8; 32]);
        let resource = ResourceAddress::new(ObjectKey::from_array([9u8; ObjectKey::LENGTH]));
        {
            let mut tx = store.create_write_tx().unwrap();
            tx.accounts_insert(
                Some("a"),
                &acct,
                KeyId::derived(KeyBranch::ViewOnlyKey, 0),
                Some(KeyId::derived(KeyBranch::Account, 0)),
                &RistrettoPublicKeyBytes::from([1u8; 32]),
                &HashSet::new(),
                Epoch(0),
                true,
                false,
            )
            .unwrap();
            sql_query(format!(
                "INSERT INTO resources (address, resource_type, owner_rule, access_rules, divisibility, metadata) \
                 VALUES ('{resource}', 'Confidential', '{{}}', '{{}}', 0, '{{}}')"
            ))
            .execute(tx.connection())
            .unwrap();
            tx.commit().unwrap();
        }
        (store, acct, resource)
    }

    #[test]
    fn reader_queries_round_trip_u64_max_amounts() {
        use tari_ootle_common_types::SubstateVersion;
        use tari_ootle_wallet_sdk::models::KeyBranch;
        use tari_template_lib_types::ResourceType;

        let (store, acct, resource) = store_with_account_and_resource();
        let vault = VaultId::new([10u8; 32].into());
        let view_key = KeyId::derived(KeyBranch::ViewOnlyKey, 0);
        let owner_key = Some(KeyId::derived(KeyBranch::Account, 0));

        {
            let mut tx = store.create_write_tx().unwrap();
            tx.vaults_insert(VaultModel {
                account_address: acct,
                id: vault,
                vault_version: SubstateVersion::new(0),
                resource_address: resource,
                resource_type: ResourceType::Confidential,
                revealed_balance: Amount::ZERO,
                locked_revealed_balance: Amount::ZERO,
                confidential_balance: Amount::ZERO,
                token_symbol: None,
                divisibility: 0,
            })
            .unwrap();

            let mut stealth = locked_stealth_output(acct, resource, 1, (view_key, owner_key), 1);
            stealth.value = u64::MAX;
            stealth.minimum_value_promise = u64::MAX;
            stealth.status = OutputStatus::Unspent;
            stealth.lock_id = None;
            tx.stealth_outputs_insert(&stealth).unwrap();

            let mut confidential = locked_confidential_output(acct, vault, 2, (view_key, owner_key), 1);
            confidential.value = Amount::from(u64::MAX);
            confidential.status = OutputStatus::Unspent;
            confidential.lock_id = None;
            tx.confidential_outputs_insert(confidential).unwrap();
            tx.commit().unwrap();
        }

        let mut tx = store.create_read_tx().unwrap();
        assert_eq!(tx.confidential_outputs_get_unspent_balance(&vault).unwrap(), u64::MAX);
        assert_eq!(
            tx.stealth_outputs_get_unspent_balance(&resource).unwrap().balance,
            Amount::from(u64::MAX)
        );
        let confidential_outputs = tx
            .confidential_outputs_get_by_account_and_status(&acct, OutputStatus::Unspent)
            .unwrap();
        assert_eq!(confidential_outputs.len(), 1);
        assert_eq!(confidential_outputs[0].value, Amount::from(u64::MAX));
        let stealth_outputs = tx
            .stealth_outputs_get_unspent_by_account(&acct, Some(&resource), false)
            .unwrap();
        assert_eq!(stealth_outputs.len(), 1);
        assert_eq!(stealth_outputs[0].value, u64::MAX);
    }

    #[test]
    fn reader_queries_round_trip_u32_max_shards_and_tags_and_u64_max_versions() {
        use tari_ootle_common_types::Epoch;
        use tari_ootle_wallet_sdk::models::UtxoUnspent;

        let (store, acct, resource) = store_with_account_and_resource();
        // The writer stores u32 as i32 and u64 as i64 by bit reinterpretation, so maxima are stored negative.
        let max_shard = Shard::from(u32::MAX);
        let max_version = StateVersion::new(u64::MAX);
        let max_claim = ClaimedStateVersion {
            state_version: max_version,
            first_state_version: max_version,
            verified_epoch: Some(Epoch(u64::MAX)),
        };

        {
            let mut tx = store.create_write_tx().unwrap();
            tx.shard_state_version_set_many(&acct, &resource, [(max_shard, max_version)])
                .unwrap();
            tx.shard_state_version_claims_set_many(&acct, &resource, [(max_shard, max_claim)])
                .unwrap();
            tx.utxo_process_queue_extend(&resource, [(
                UtxoUnspent {
                    tag: UtxoTag::new(u32::MAX),
                    public_nonce: RistrettoPublicKeyBytes::default(),
                },
                QueuedUtxo {
                    account: acct,
                    unspent_at: Some((max_shard, max_version)),
                },
            )])
            .unwrap();

            tx.commit().unwrap();
        }

        let mut tx = store.create_read_tx().unwrap();
        assert_eq!(
            tx.shard_state_version_get(&acct, &resource).unwrap(),
            HashMap::from([(max_shard, max_version)])
        );
        assert_eq!(
            tx.shard_state_version_claims_get(&acct, &resource).unwrap(),
            HashMap::from([(max_shard, max_claim)])
        );
        let batch = tx.utxo_process_queue_fetch_batch(None, 10).unwrap();
        let queued = batch
            .entries
            .get(&resource)
            .and_then(|entries| entries.get(&(UtxoTag::new(u32::MAX), RistrettoPublicKeyBytes::default())))
            .unwrap();
        assert_eq!(queued.unspent_at, Some((max_shard, max_version)));
    }
}
