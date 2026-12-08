//  Copyright 2021. The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use std::ops::DerefMut;

use diesel::{RunQueryDsl, SqliteConnection, sql_query};

use crate::error::SqliteStorageError;

const _LOG_TARGET: &str = "tari::ootle::storage::sqlite::transaction";

pub struct SqliteTransaction<C: DerefMut<Target = SqliteConnection>> {
    connection: C,
    is_done: bool,
}

impl<C> SqliteTransaction<C>
where C: DerefMut<Target = SqliteConnection>
{
    /// Begins a deferred transaction. Locks are acquired lazily on first read/write.
    pub fn begin(connection: C) -> Result<Self, SqliteStorageError> {
        Self::begin_with(connection, "BEGIN DEFERRED")
    }

    /// Begins an immediate transaction, acquiring the write lock up front. Use this for writers
    /// when multiple connections share the database to avoid deadlock on lock upgrade.
    pub fn begin_immediate(connection: C) -> Result<Self, SqliteStorageError> {
        Self::begin_with(connection, "BEGIN IMMEDIATE")
    }

    fn begin_with(connection: C, sql: &str) -> Result<Self, SqliteStorageError> {
        let mut this = Self {
            connection,
            is_done: true,
        };
        this.execute_sql(sql)?;
        this.is_done = false;
        Ok(this)
    }

    pub fn connection(&mut self) -> &mut SqliteConnection {
        &mut self.connection
    }

    pub fn commit(mut self) -> Result<(), SqliteStorageError> {
        self.execute_sql("COMMIT")?;
        self.is_done = true;
        Ok(())
    }

    pub fn rollback(mut self) -> Result<(), SqliteStorageError> {
        self.rollback_inner()
    }

    pub fn execute_sql(&mut self, sql: &str) -> Result<(), SqliteStorageError> {
        sql_query(sql)
            .execute(self.connection())
            .map_err(|source| SqliteStorageError::DieselError {
                source,
                operation: "execute sql",
            })?;

        Ok(())
    }

    fn rollback_inner(&mut self) -> Result<(), SqliteStorageError> {
        self.execute_sql("ROLLBACK")?;
        self.is_done = true;
        Ok(())
    }
}

impl<C> Drop for SqliteTransaction<C>
where C: DerefMut<Target = SqliteConnection>
{
    fn drop(&mut self) {
        if !self.is_done {
            let _ignore = self.rollback_inner();
        }
    }
}

#[cfg(test)]
mod tests {
    use diesel::{Connection, QueryableByName, sql_types::BigInt};

    use super::*;

    #[derive(QueryableByName)]
    struct RowCount {
        #[diesel(sql_type = BigInt)]
        cnt: i64,
    }

    #[test]
    fn failed_begin_does_not_rollback_active_outer_transaction() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        sql_query("CREATE TABLE items (id INTEGER NOT NULL)")
            .execute(&mut conn)
            .unwrap();

        sql_query("BEGIN").execute(&mut conn).unwrap();
        sql_query("INSERT INTO items (id) VALUES (1)").execute(&mut conn).unwrap();

        assert!(SqliteTransaction::begin(&mut conn).is_err());
        assert!(SqliteTransaction::begin_immediate(&mut conn).is_err());

        sql_query("COMMIT").execute(&mut conn).unwrap();

        let row = sql_query("SELECT COUNT(*) AS cnt FROM items")
            .get_result::<RowCount>(&mut conn)
            .unwrap();
        assert_eq!(row.cnt, 1);
    }
}
