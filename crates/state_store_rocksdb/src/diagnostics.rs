//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    cell::RefCell,
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::{Duration, Instant},
};

use rocksdb::{ErrorKind, TransactionDB};
use serde::{Serialize, de::DeserializeOwned};
use smallvec::SmallVec;
use tari_ootle_common_types::{
    NodeAddressable,
    diagnostics::{DiagnosticEvent, DiagnosticEventFilter, DiagnosticEventRecord, unix_millis_now},
};
use tari_ootle_storage::{
    DiagnosticEventPage,
    DiagnosticEventStore,
    DiagnosticPruneStats,
    DiagnosticRetention,
    Ordering,
    StateStore,
    StateStoreWriteTransaction,
    StorageError,
};

use crate::{
    column_families::diagnostic_event::DiagnosticEventCf,
    error::RocksDbStorageError,
    store::RocksDbStateStore,
};

thread_local! {
    /// Store-specific append locks currently held by this thread, keyed by `Arc::as_ptr` address.
    static APPENDING_STORES: RefCell<SmallVec<usize, 4>> = const { RefCell::new(SmallVec::new()) };
}

/// How long [`acquire_append_lock`] waits for another thread before appending unserialised.
const APPEND_LOCK_TIMEOUT: Duration = Duration::from_millis(250);
const APPEND_LOCK_POLL: Duration = Duration::from_millis(5);
/// Per-key pessimistic lock timeout (in ms) so a wedged uncommitted transaction cannot stall an append.
const APPEND_KEY_LOCK_TIMEOUT_MS: i64 = 5;
/// Maximum number of consecutive locked/conflicting event IDs probed before giving up.
const MAX_CONTENDED_ID_PROBES: usize = 1024;

pub(crate) struct AppendGuard<'a> {
    lock_id: usize,
    _lock: Option<MutexGuard<'a, ()>>,
}

impl Drop for AppendGuard<'_> {
    fn drop(&mut self) {
        APPENDING_STORES.with(|active| {
            let mut active = active.borrow_mut();
            if let Some(pos) = active.iter().rposition(|id| *id == self.lock_id) {
                active.swap_remove(pos);
            }
        });
    }
}

/// Serialises the read-then-write that assigns event ids for one store instance.
///
/// Returns `None` when this thread already holds `append_lock`. That happens when a thread panics
/// inside an append on the same store: the panic hook runs on the panicking thread before unwinding
/// releases anything, so the hook re-enters here while the outer write transaction is still open and
/// holding rocksdb's own locks on the keys it has written. Waiting cannot help — the holder is this
/// thread — and the write would only contend with that stalled transaction, so the caller skips the
/// append instead.
///
/// Waiting on *another* thread is bounded so that a holder wedged mid-transaction cannot hang the
/// panic hook indefinitely; if the timeout elapses, the caller proceeds unserialised and steps past
/// any keys whose row locks are held by the wedged transaction.
fn acquire_append_lock(append_lock: &Arc<Mutex<()>>) -> Option<AppendGuard<'_>> {
    let lock_id = Arc::as_ptr(append_lock) as usize;
    let already_appending = APPENDING_STORES.with(|active| active.borrow().contains(&lock_id));
    if already_appending {
        return None;
    }

    let deadline = Instant::now() + APPEND_LOCK_TIMEOUT;
    let lock = loop {
        match append_lock.try_lock() {
            Ok(guard) => break Some(guard),
            Err(TryLockError::Poisoned(err)) => break Some(err.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(APPEND_LOCK_POLL);
            },
            Err(TryLockError::WouldBlock) => break None,
        }
    };

    APPENDING_STORES.with(|active| active.borrow_mut().push(lock_id));
    Some(AppendGuard { lock_id, _lock: lock })
}

fn is_key_contended(err: &RocksDbStorageError) -> bool {
    match err {
        RocksDbStorageError::ConflictingInsert { .. } => true,
        RocksDbStorageError::RocksDbError { source, .. } => {
            matches!(
                source.kind(),
                ErrorKind::TimedOut | ErrorKind::Busy | ErrorKind::TryAgain
            )
        },
        _ => false,
    }
}

fn id_exhausted_error() -> StorageError {
    StorageError::QueryError {
        reason: "diagnostic_events_append: diagnostic event id space exhausted".to_string(),
    }
}

impl<TAddr> DiagnosticEventStore for RocksDbStateStore<TAddr, TransactionDB>
where TAddr: NodeAddressable + Serialize + DeserializeOwned + 'static
{
    fn diagnostic_events_append(&self, events: &[DiagnosticEvent]) -> Result<Option<u64>, StorageError> {
        const OPERATION: &str = "diagnostic_events_append";
        if events.is_empty() {
            return Ok(None);
        }

        // The next id is derived from the highest key, and that read is not conflict-tracked, so two
        // appends racing on the same store would pick the same id and contend on its row lock. Appends
        // come from the writer task and from the panic hook, which can run on any thread at any moment,
        // so they are serialised per store here.
        let Some(_guard) = acquire_append_lock(self.diagnostic_append_lock()) else {
            return Err(StorageError::QueryError {
                reason: "diagnostic_events_append re-entered on a thread that is already appending".to_string(),
            });
        };

        let mut tx = self.begin_write_tx_with_lock_timeout(APPEND_KEY_LOCK_TIMEOUT_MS);
        let result = (|| -> Result<Option<u64>, StorageError> {
            let cf = tx.db().cf(DiagnosticEventCf)?;
            let mut next_id = match cf.key_iterator(Ordering::Descending, OPERATION).next().transpose()? {
                Some(last) => last.checked_add(1).ok_or_else(id_exhausted_error)?,
                None => 0,
            };

            let mut last_assigned: Option<u64> = None;
            for event in events {
                if let Some(prev) = last_assigned {
                    next_id = prev.checked_add(1).ok_or_else(id_exhausted_error)?;
                }

                let mut probes = 0usize;
                loop {
                    match cf.insert(&next_id, event, OPERATION) {
                        Ok(()) => {
                            last_assigned = Some(next_id);
                            break;
                        },
                        Err(err) if is_key_contended(&err) && probes < MAX_CONTENDED_ID_PROBES => {
                            probes += 1;
                            next_id = next_id.checked_add(1).ok_or_else(id_exhausted_error)?;
                        },
                        Err(err) => return Err(err.into()),
                    }
                }
            }

            Ok(last_assigned)
        })();

        match result {
            Ok(last_id) => {
                tx.commit()?;
                Ok(last_id)
            },
            Err(err) => {
                let _ignore = tx.rollback();
                Err(err)
            },
        }
    }

    fn diagnostic_events_query(&self, page: &DiagnosticEventPage) -> Result<Vec<DiagnosticEventRecord>, StorageError> {
        const OPERATION: &str = "diagnostic_events_query";
        if page.limit == 0 {
            return Ok(Vec::new());
        }

        let tx = self.create_read_tx()?;
        let cf = tx.db().cf(DiagnosticEventCf)?;

        // Bounding the range on the cursor rather than skipping past it means a deep page seeks
        // straight to its first row instead of decoding every newer event on the way.
        let iter: Box<dyn Iterator<Item = _>> = match page.before_id {
            Some(before) => {
                let start = cf.encode_key(&0).to_vec();
                let end = cf.encode_key(&before).to_vec();
                Box::new(cf.range_iterator(Ordering::Descending, start..end))
            },
            None => Box::new(cf.iterator(Ordering::Descending, OPERATION)),
        };

        let mut records = Vec::new();
        for result in iter {
            let (id, event) = result?;
            if !page.filter.matches(&event) {
                continue;
            }
            records.push(DiagnosticEventRecord { id, event });
            if records.len() >= page.limit {
                break;
            }
        }

        Ok(records)
    }

    fn diagnostic_events_clear(&self, filter: &DiagnosticEventFilter) -> Result<usize, StorageError> {
        const OPERATION: &str = "diagnostic_events_clear";

        self.with_write_tx(|tx| {
            let cf = tx.db().cf(DiagnosticEventCf)?;
            let to_delete = cf
                .iterator(Ordering::Ascending, OPERATION)
                .filter_map(|result| match result {
                    Ok((id, event)) => filter.matches(&event).then_some(Ok(id)),
                    Err(err) => Some(Err(err)),
                })
                .collect::<Result<Vec<_>, _>>()?;

            for id in &to_delete {
                cf.delete(id, OPERATION)?;
            }

            Ok(to_delete.len())
        })
    }

    fn diagnostic_events_prune(&self, retention: DiagnosticRetention) -> Result<DiagnosticPruneStats, StorageError> {
        const OPERATION: &str = "diagnostic_events_prune";

        let now = unix_millis_now();
        let max_age_millis = u64::try_from(retention.max_age.as_millis()).unwrap_or(u64::MAX);

        self.with_write_tx(|tx| {
            let cf = tx.db().cf(DiagnosticEventCf)?;

            let Some(newest_id) = cf.key_iterator(Ordering::Descending, OPERATION).next().transpose()? else {
                return Ok(DiagnosticPruneStats::default());
            };

            // Ids only ever increase, so keeping ids above `newest - max_events` leaves at most
            // `max_events` rows: with no gaps exactly that many, with gaps fewer. `None` means the
            // log is shorter than the bound and nothing is over it.
            let count_cutoff = u64::try_from(retention.max_events)
                .ok()
                .and_then(|max| newest_id.checked_sub(max));

            let mut expired = Vec::new();
            let mut over_count = Vec::new();
            for result in cf.iterator(Ordering::Ascending, OPERATION) {
                let (id, event) = result?;
                if count_cutoff.is_some_and(|cutoff| id <= cutoff) {
                    over_count.push(id);
                    continue;
                }
                // Timestamps rise with the id, so the first event inside the age window ends the
                // walk. A clock stepping backwards can leave an older event behind until the count
                // bound evicts it.
                if now.saturating_sub(event.timestamp) <= max_age_millis {
                    break;
                }
                expired.push(id);
            }

            for id in over_count.iter().chain(expired.iter()) {
                cf.delete(id, OPERATION)?;
            }

            Ok(DiagnosticPruneStats {
                deleted_by_count: over_count.len(),
                deleted_by_age: expired.len(),
            })
        })
    }

    fn diagnostic_events_bounds(&self) -> Result<Option<(u64, u64)>, StorageError> {
        const OPERATION: &str = "diagnostic_events_bounds";

        let tx = self.create_read_tx()?;
        let cf = tx.db().cf(DiagnosticEventCf)?;
        let Some(oldest) = cf.key_iterator(Ordering::Ascending, OPERATION).next().transpose()? else {
            return Ok(None);
        };
        let newest = cf
            .key_iterator(Ordering::Descending, OPERATION)
            .next()
            .transpose()?
            .unwrap_or(oldest);

        Ok(Some((oldest, newest)))
    }
}

#[cfg(test)]
mod tests {
    use tari_ootle_common_types::diagnostics::DiagnosticLevel;

    use super::*;
    use crate::options::DatabaseOptions;

    #[test]
    fn append_lock_and_reentrancy_are_scoped_per_store_instance() {
        let temp_a = tempfile::tempdir().unwrap();
        let temp_b = tempfile::tempdir().unwrap();
        let store_a =
            RocksDbStateStore::<String>::open(temp_a.path().join("db_a"), DatabaseOptions::default()).unwrap();
        let store_b =
            RocksDbStateStore::<String>::open(temp_b.path().join("db_b"), DatabaseOptions::default()).unwrap();

        // Hold store_a's append guard on this thread (as if store_a panicked mid-append).
        let _guard_a = acquire_append_lock(store_a.diagnostic_append_lock()).unwrap();

        // Re-entering store_a on the same thread is refused immediately.
        let event = DiagnosticEvent::new(DiagnosticLevel::Error, "panic.hook", "boom");
        assert!(store_a.diagnostic_events_append(std::slice::from_ref(&event)).is_err());

        // Appending to an independent store_b on the same thread must succeed without false re-entrancy rejection.
        assert_eq!(
            store_b.diagnostic_events_append(std::slice::from_ref(&event)).unwrap(),
            Some(0)
        );

        // Appending to store_b from another thread must not wait on store_a's 250ms APPEND_LOCK_TIMEOUT.
        let start = Instant::now();
        let store_b_clone = store_b.clone();
        let second = std::thread::spawn(move || store_b_clone.diagnostic_events_append(&[event]))
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(second, Some(1));
        assert!(
            start.elapsed() < APPEND_LOCK_TIMEOUT / 2,
            "independent store_b blocked on store_a's append lock: {:?}",
            start.elapsed()
        );
    }
}
