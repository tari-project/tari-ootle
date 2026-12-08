//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{io, path::Path, sync::Arc};

use axum::{Extension, Json, extract::Path as ExtractPath};
use serde::Serialize;
use tokio::fs;

use crate::webserver::{context::HandlerContext, error::WebError};

#[derive(Debug, Clone, Serialize)]
pub struct ListColumnFamiliesResponse {
    pub cf_names: Vec<String>,
    pub cfs: Vec<ColumnFamilyInfo>,
    pub dir_size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ColumnFamilyInfo {
    pub name: String,
    pub num_entries: usize,
    pub total_entries_bytes: usize,
}

async fn entry_size(entry: fs::DirEntry) -> io::Result<u64> {
    let metadata = match entry.metadata().await {
        Ok(data) => data,
        // RocksDB compaction and WAL rotation concurrently remove files from live DB directories.
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    if metadata.is_dir() {
        let dir = match fs::read_dir(entry.path()).await {
            Ok(dir) => dir,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(err),
        };
        Box::pin(read_dir_size(dir)).await
    } else {
        Ok(metadata.len())
    }
}

async fn read_dir_size(mut dir: fs::ReadDir) -> io::Result<u64> {
    let mut acc = 0u64;
    while let Some(entry) = dir.next_entry().await? {
        acc = acc.saturating_add(entry_size(entry).await?);
    }
    Ok(acc)
}

async fn dir_size<P: AsRef<Path>>(path: P) -> io::Result<u64> {
    let dir = fs::read_dir(path).await?;
    read_dir_size(dir).await
}

pub async fn list(
    Extension(context): Extension<Arc<HandlerContext>>,
    ExtractPath(db_name): ExtractPath<String>,
) -> Result<Json<ListColumnFamiliesResponse>, WebError> {
    let db_path = context
        .config()
        .get_database(&db_name)
        .map(|db| &db.path)
        .ok_or_else(|| WebError::bad_request(format!("Database {} not found", db_name)))?;
    let dir_size = dir_size(db_path).await.map_err(|e| {
        WebError::internal_server_error(format!(
            "Error reading dir {} for db {}: {}",
            db_path.display(),
            db_name,
            e
        ))
    })?;

    let db = context.open_db(&db_name)?;

    let cf_info = db.column_family_info()?;

    Ok(Json(ListColumnFamiliesResponse {
        cf_names: context.registered_cfs().to_vec(),
        cfs: cf_info
            .into_iter()
            .map(|cf| ColumnFamilyInfo {
                name: cf.name,
                num_entries: cf.num_entries,
                total_entries_bytes: cf.total_entries_bytes,
            })
            .collect(),
        dir_size,
    }))
}
#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::*;

    struct TestTempDir(PathBuf);

    impl TestTempDir {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("db-inspector-cf-{tag}-{}-{seq}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ignore = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn entry_size_ignores_file_deleted_after_enumeration() {
        let dir = TestTempDir::new("deleted-file");
        let file = dir.0.join("000001.sst");
        std::fs::write(&file, vec![0xABu8; 128]).unwrap();

        let mut rd = fs::read_dir(&dir.0).await.unwrap();
        let entry = rd.next_entry().await.unwrap().unwrap();
        std::fs::remove_file(entry.path()).unwrap();

        assert_eq!(entry_size(entry).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn entry_size_ignores_subdir_deleted_after_enumeration() {
        let dir = TestTempDir::new("deleted-subdir");
        let sub = dir.0.join("tmp_sub");
        std::fs::create_dir(&sub).unwrap();

        let mut rd = fs::read_dir(&dir.0).await.unwrap();
        let entry = rd.next_entry().await.unwrap().unwrap();
        std::fs::remove_dir(entry.path()).unwrap();

        assert_eq!(entry_size(entry).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn dir_size_sums_nested_files_and_errors_on_missing_root() {
        let dir = TestTempDir::new("nested");
        std::fs::write(dir.0.join("a.sst"), vec![1u8; 10]).unwrap();
        let nested = dir.0.join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("b.sst"), vec![2u8; 25]).unwrap();

        assert_eq!(dir_size(&dir.0).await.unwrap(), 35);
        assert_eq!(
            dir_size(dir.0.join("does_not_exist")).await.unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
