//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use diesel::{Identifiable, Queryable};
use time::PrimitiveDateTime;

use crate::schema::config;

#[derive(Debug, Clone, Identifiable, Queryable)]
#[diesel(table_name = config)]
pub struct Config {
    pub id: i32,
    pub key: String,
    pub value: String,
    pub is_encrypted: bool,
    pub created_at: PrimitiveDateTime,
    pub updated_at: PrimitiveDateTime,
}

#[cfg(test)]
mod tests {
    use diesel::{Connection, RunQueryDsl, SqliteConnection};
    use tari_ootle_wallet_sdk::storage::{
        CommittableStore,
        ReadableWalletStore,
        WalletStoreReader,
        WalletStoreWriter,
        WriteableWalletStore,
    };
    use time::{Date, Month, Time};

    use super::*;
    use crate::SqliteWalletStore;

    #[test]
    fn config_reads_created_at_and_updated_at_in_column_order() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let store = SqliteWalletStore::try_open(tmp.path()).unwrap();
        store.run_migrations().unwrap();

        let mut tx = store.create_write_tx().unwrap();
        tx.config_set("dummy", &123u32, false).unwrap();
        tx.commit().unwrap();

        let mut conn = SqliteConnection::establish(tmp.path().to_str().unwrap()).unwrap();
        diesel::sql_query(
            "UPDATE config SET created_at = '2026-01-01 00:00:00', updated_at = '2026-01-02 00:00:00' WHERE key = \
             'dummy'",
        )
        .execute(&mut conn)
        .unwrap();

        let mut tx = store.create_read_tx().unwrap();
        let rec = tx.config_get::<u32>("dummy").unwrap();
        assert_eq!(
            rec.created_at,
            PrimitiveDateTime::new(Date::from_calendar_date(2026, Month::January, 1).unwrap(), Time::MIDNIGHT)
        );
        assert_eq!(
            rec.updated_at,
            PrimitiveDateTime::new(Date::from_calendar_date(2026, Month::January, 2).unwrap(), Time::MIDNIGHT)
        );
    }
}
