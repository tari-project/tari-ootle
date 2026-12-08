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

use std::{
    fs::create_dir_all,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use diesel::{Connection, RunQueryDsl, SqliteConnection, sql_query};
use tari_ootle_common_types::NodeAddressable;
use tari_ootle_storage::{
    StorageError,
    global::{DbFactory, GlobalDb},
};

use crate::{error::SqliteStorageError, global::SqliteGlobalDbAdapter};

const _LOG_TARGET: &str = "tari::ootle::sqlite_storage";

#[derive(Debug, Clone)]
pub struct SqliteDbFactory<TAddr> {
    db_path: PathBuf,
    _addr: PhantomData<TAddr>,
}

impl<TAddr> SqliteDbFactory<TAddr> {
    pub fn new<P: AsRef<Path>>(db_path: P) -> Self {
        Self {
            db_path: db_path.as_ref().to_path_buf(),
            _addr: PhantomData,
        }
    }

    fn connect(&self) -> Result<SqliteConnection, StorageError> {
        if let Some(parent) = self.db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            create_dir_all(parent).map_err(|e| StorageError::General {
                details: format!("Failed to create parent directory for database file: {}", e),
            })?;
        }
        let database_url = self.db_path.to_str().ok_or_else(|| StorageError::General {
            details: "Database path is not valid UTF-8".to_string(),
        })?;
        let connection = SqliteConnection::establish(database_url).map_err(SqliteStorageError::from)?;
        Ok(connection)
    }
}

impl<TAddr: NodeAddressable + 'static> DbFactory for SqliteDbFactory<TAddr> {
    type GlobalDbAdapter = SqliteGlobalDbAdapter<TAddr>;

    fn get_or_create_global_db(&self) -> Result<GlobalDb<Self::GlobalDbAdapter>, StorageError> {
        let mut connection = self.connect()?;
        sql_query("PRAGMA foreign_keys = ON;")
            .execute(&mut connection)
            .map_err(|source| SqliteStorageError::DieselError {
                source,
                operation: "set pragma",
            })?;
        Ok(GlobalDb::new(SqliteGlobalDbAdapter::new(connection)))
    }

    fn migrate(&self) -> Result<(), StorageError> {
        let connection = self.get_or_create_global_db()?;
        connection.adapter().migrate()?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tari_ootle_p2p::PeerAddress;

    use super::*;

    #[test]
    fn get_or_create_global_db_accepts_memory_path() {
        let factory = SqliteDbFactory::<PeerAddress>::new(":memory:");
        assert!(factory.get_or_create_global_db().is_ok());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn get_or_create_global_db_rejects_non_utf8_path_without_panicking() {
        #[cfg(unix)]
        let path = {
            use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
            PathBuf::from(OsStr::from_bytes(b"\xff"))
        };
        #[cfg(windows)]
        let path = {
            use std::{ffi::OsString, os::windows::ffi::OsStringExt};
            PathBuf::from(OsString::from_wide(&[0xD800]))
        };

        let factory = SqliteDbFactory::<PeerAddress>::new(path);
        let err = factory.get_or_create_global_db().err().expect("expected error");
        assert!(matches!(err, StorageError::General { .. }), "unexpected error: {err}");
    }
}
