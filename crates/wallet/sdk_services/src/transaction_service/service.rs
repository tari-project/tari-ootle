//   Copyright 2024 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use log::*;
use tari_engine_types::commit_result::ExecuteResult;
use tari_ootle_common_types::{
    optional::{IsNotFoundError, Optional},
    response_status::TransactionStatusResponseError,
};
use tari_ootle_transaction::{Transaction, TransactionId};
use tari_ootle_wallet_sdk::{
    WalletSdk,
    WalletSdkSpec,
    apis::transaction::Submission,
    models::{
        TransactionContext,
        TransactionContextKind,
        TransactionFinalizedEvent,
        TransactionInvalidEvent,
        TransactionStatus,
        TransactionSubmittedEvent,
        WalletEvent,
        WalletLockId,
        WalletTransaction,
    },
    network::{TransactionFinalizedNotification, WalletNetworkInterface},
};
use tari_shutdown::ShutdownSignal;
use tokio::{
    sync::{Notify as AsyncNotify, Semaphore, broadcast, mpsc, watch},
    time,
    time::MissedTickBehavior,
};

use super::{
    error::TransactionServiceError,
    finalized_watch::{FinalizedWatch, WatchEvent},
    handle::{TransactionServiceHandle, TransactionServiceRequest},
};
use crate::{Reply, notify::Notify};

const LOG_TARGET: &str = "tari::ootle::wallet_services::transaction_service";
const REQUEST_CHANNEL_CAPACITY: usize = 32;

#[derive(Debug, Clone, Copy)]
pub struct TransactionServiceConfig {
    /// Interval of the backstop poll that resubmits new transactions, clears stale locks and queries the result
    /// of transactions the finalization stream has stayed silent about.
    pub poll_interval: Duration,
    /// Delay between a submission and the first direct result query, which beats the finalization stream when the
    /// transaction commits within a block or so of submission.
    pub post_submit_check_delay: Duration,
    /// How long a pending transaction may go without a finalization notification before its result is queried
    /// directly. The stream never notifies about a transaction that aborts, so this bounds how late an abort is
    /// noticed; every poll after it costs one query per still-pending transaction.
    pub silent_transaction_timeout: Duration,
    /// Delay before re-subscribing to the finalization stream after it drops. While disconnected every poll
    /// queries every pending transaction.
    pub stream_reconnect_backoff: Duration,
    /// Interval at which a wallet that verifies its indexer brings its trusted validator set up to date. Syncing while
    /// online keeps the wallet's record of when it last synced honest, which decides whether an indexer's claim that
    /// the wallet fell far behind is believable.
    pub validator_set_sync_interval: Duration,
}

impl Default for TransactionServiceConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(5),
            post_submit_check_delay: Duration::from_millis(750),
            silent_transaction_timeout: Duration::from_secs(10),
            stream_reconnect_backoff: Duration::from_secs(5),
            validator_set_sync_interval: Duration::from_secs(10 * 60),
        }
    }
}

pub struct TransactionService<TSpec: WalletSdkSpec> {
    rx_request: mpsc::Receiver<TransactionServiceRequest>,
    notify: Notify<WalletEvent>,
    wallet_sdk: WalletSdk<TSpec>,
    trigger_poll: watch::Sender<()>,
    rx_trigger: watch::Receiver<()>,
    poll_semaphore: Arc<Semaphore>,
    stream_connected: bool,
    /// Unresolved (`New` or `Pending`) transactions owned by this wallet, so that the network-wide finalization stream
    /// can be filtered without touching the store. Registered before network submission and resynchronized from the
    /// store on startup and after event-channel lag.
    tracked: TrackedTransactions,
    /// Coordinates initial network submissions so background polls do not double-submit an in-flight `New`
    /// transaction and early finalization notifications wait for the submission write to settle.
    submissions: Arc<SubmissionCoordinator>,
    /// Set when the next poll must query every pending transaction; stays set until a `CheckScope::All` poll checks
    /// every pending transaction without error.
    must_check_all: Arc<AtomicBool>,
    /// The submission context of each transaction waiting to be submitted. The store keeps only a transaction's
    /// new-account data, so a poll or initial submission announces the full context from here.
    deferred_contexts: DeferredContexts,
    config: TransactionServiceConfig,
    shutdown_signal: ShutdownSignal,
}

type DeferredContexts = Arc<Mutex<HashMap<TransactionId, TransactionContext>>>;
type TrackedTransactions = Arc<Mutex<HashSet<TransactionId>>>;

#[derive(Default)]
struct SubmissionCoordinator {
    in_flight: Mutex<HashSet<TransactionId>>,
    settled: AsyncNotify,
}

struct InFlightSubmission {
    coordinator: Arc<SubmissionCoordinator>,
    transaction_id: TransactionId,
}

impl SubmissionCoordinator {
    fn try_begin(self: &Arc<Self>, transaction_id: TransactionId) -> Option<InFlightSubmission> {
        let inserted = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(transaction_id);
        inserted.then(|| InFlightSubmission {
            coordinator: Arc::clone(self),
            transaction_id,
        })
    }

    fn is_in_flight(&self, transaction_id: &TransactionId) -> bool {
        self.in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(transaction_id)
    }

    fn snapshot(&self) -> Vec<TransactionId> {
        self.in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .copied()
            .collect()
    }

    async fn wait_until_settled(&self, transaction_id: TransactionId) {
        loop {
            let notified = self.settled.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.is_in_flight(&transaction_id) {
                return;
            }
            notified.await;
        }
    }
}

impl Drop for InFlightSubmission {
    fn drop(&mut self) {
        self.coordinator
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.transaction_id);
        self.coordinator.settled.notify_waiters();
    }
}

/// Which pending transactions a poll queries the network about.
#[derive(Debug, Clone, Copy)]
enum CheckScope {
    All,
    /// Only transactions that have been pending at least this long. Younger ones are expected to be reported by the
    /// finalization stream.
    PendingFor(Duration),
}

impl CheckScope {
    fn includes(&self, transaction: &WalletTransaction) -> bool {
        match self {
            CheckScope::All => true,
            CheckScope::PendingFor(min_age) => time_since(transaction.last_update_time) >= *min_age,
        }
    }
}

fn lock_deferred(contexts: &DeferredContexts) -> std::sync::MutexGuard<'_, HashMap<TransactionId, TransactionContext>> {
    contexts.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_tracked(tracked: &TrackedTransactions) -> std::sync::MutexGuard<'_, HashSet<TransactionId>> {
    tracked.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn time_since(timestamp: ::time::PrimitiveDateTime) -> Duration {
    (::time::OffsetDateTime::now_utc() - timestamp.assume_utc())
        .try_into()
        .unwrap_or(Duration::ZERO)
}

impl<TSpec> TransactionService<TSpec>
where
    TSpec: WalletSdkSpec + Send + 'static,
    TSpec::Store: Clone + Send + Sync + 'static,
    TSpec::NetworkInterface: Clone + Send + Sync + 'static,
    TSpec::KeyStore: Clone + Send + Sync + 'static,
    <TSpec::NetworkInterface as WalletNetworkInterface>::Error: IsNotFoundError + TransactionStatusResponseError,
{
    pub fn new(
        notify: Notify<WalletEvent>,
        wallet_sdk: WalletSdk<TSpec>,
        shutdown_signal: ShutdownSignal,
    ) -> (Self, TransactionServiceHandle) {
        Self::with_config(TransactionServiceConfig::default(), notify, wallet_sdk, shutdown_signal)
    }

    pub fn with_config(
        config: TransactionServiceConfig,
        notify: Notify<WalletEvent>,
        wallet_sdk: WalletSdk<TSpec>,
        shutdown_signal: ShutdownSignal,
    ) -> (Self, TransactionServiceHandle) {
        let (trigger, rx_trigger) = watch::channel(());
        let (tx_request, rx_request) = mpsc::channel(REQUEST_CHANNEL_CAPACITY);
        let actor = Self {
            rx_request,
            notify,
            wallet_sdk,
            trigger_poll: trigger,
            rx_trigger,
            poll_semaphore: Arc::new(Semaphore::new(1)),
            stream_connected: false,
            tracked: Arc::default(),
            submissions: Arc::default(),
            must_check_all: Arc::new(AtomicBool::new(false)),
            deferred_contexts: Arc::default(),
            config,
            shutdown_signal,
        };

        (actor, TransactionServiceHandle::new(tx_request))
    }

    pub async fn run(mut self) -> Result<(), anyhow::Error> {
        let mut events_subscription = self.notify.subscribe();
        let mut poll_interval = time::interval(self.config.poll_interval);
        poll_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut validator_set_sync_interval = time::interval(self.config.validator_set_sync_interval);
        validator_set_sync_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut rx_watch_events = FinalizedWatch::spawn(
            self.wallet_sdk.get_network_interface().clone(),
            self.config.stream_reconnect_backoff,
            self.shutdown_signal.clone(),
        );
        self.refresh_tracked_transactions()?;

        loop {
            tokio::select! {
                _ = self.shutdown_signal.wait() => {
                    break Ok(());
                }
                Some(req) = self.rx_request.recv() => {
                    self.dispatch_request(req);
                },
                result = events_subscription.recv() => {
                    match result {
                        Ok(event) => {
                            if let Err(e) = self.on_event(event) {
                                error!(target: LOG_TARGET, "Error handling event: {}", e);
                            }
                        },
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            warn!(target: LOG_TARGET, "Transaction service lagged behind by {} event(s)", n);
                            if let Err(err) = self.refresh_tracked_transactions() {
                                error!(target: LOG_TARGET, "Error refreshing tracked transactions after lag: {err}");
                            }
                            self.must_check_all.store(true, Ordering::Release);
                            poll_interval.reset_immediately();
                        },
                        Err(broadcast::error::RecvError::Closed) => {
                            break Ok(());
                        },
                    }
                },

                Ok(_) = self.rx_trigger.changed() => {
                    // Querying immediately after submission almost always finds the transaction still pending, so
                    // the first check waits long enough for a fast commit to be visible.
                    self.must_check_all.store(true, Ordering::Release);
                    poll_interval.reset_after(self.config.post_submit_check_delay);
                }

                Some(watch_event) = rx_watch_events.recv() => {
                    match watch_event {
                        WatchEvent::Connected => {
                            info!(target: LOG_TARGET, "Subscribed to transaction finalization stream");
                            self.stream_connected = true;
                            // Anything finalized before the subscription was established was never notified.
                            self.must_check_all.store(true, Ordering::Release);
                            self.on_poll(CheckScope::All);
                        },
                        WatchEvent::Finalized(notification) => {
                            if lock_tracked(&self.tracked).contains(&notification.transaction_id) {
                                self.on_transaction_finalized(notification);
                            } else {
                                trace!(
                                    target: LOG_TARGET,
                                    "Ignoring finalization of transaction {} not pending in this wallet",
                                    notification.transaction_id
                                );
                            }
                        },
                        WatchEvent::Disconnected => {
                            self.stream_connected = false;
                            warn!(
                                target: LOG_TARGET,
                                "Transaction finalization stream disconnected. Polling every {:?} until it reconnects",
                                self.config.poll_interval
                            );
                        },
                    }
                }

                _ = validator_set_sync_interval.tick() => {
                    self.on_validator_set_sync();
                }

                _ = poll_interval.tick() => {
                    let scope = if self.must_check_all.load(Ordering::Acquire) || !self.stream_connected {
                        CheckScope::All
                    } else {
                        CheckScope::PendingFor(self.config.silent_transaction_timeout)
                    };
                    trace!(target: LOG_TARGET, "Polling for transactions ({scope:?})");
                    self.on_poll(scope);
                }
            }
        }
    }

    fn refresh_tracked_transactions(&self) -> Result<(), TransactionServiceError> {
        let pre_in_flight = self.submissions.snapshot();
        let transaction_api = self.wallet_sdk.transaction_api();
        let new_transactions = transaction_api.fetch_all(Some(TransactionStatus::New), None)?;
        let pending_transactions = transaction_api.fetch_all(Some(TransactionStatus::Pending), None)?;
        let mut refreshed: HashSet<TransactionId> = new_transactions
            .into_iter()
            .chain(pending_transactions)
            .map(|t| t.id)
            .collect();
        refreshed.extend(pre_in_flight.into_iter().filter(|id| self.submissions.is_in_flight(id)));
        *lock_tracked(&self.tracked) = refreshed;
        Ok(())
    }

    fn dispatch_request(&self, request: TransactionServiceRequest) {
        match request {
            TransactionServiceRequest::SubmitTransaction {
                transaction,
                context,
                lock_ids,
                reply,
            } => {
                self.start_submit_transaction(transaction, context, lock_ids, reply);
            },
            TransactionServiceRequest::SubmitDryRunTransaction { transaction, reply } => {
                let wallet_sdk = self.wallet_sdk.clone();
                tokio::spawn(async move {
                    let result = Self::execute_dry_run(&wallet_sdk, transaction).await;
                    if reply.send(result).is_err() {
                        debug!(target: LOG_TARGET, "Caller dropped dry-run request before receiving reply");
                    }
                });
            },
        }
    }

    async fn execute_dry_run(
        wallet_sdk: &WalletSdk<TSpec>,
        transaction: Transaction,
    ) -> Result<ExecuteResult, TransactionServiceError> {
        let transaction_id = transaction.calculate_id();
        let transaction_api = wallet_sdk.transaction_api();
        // Unlock all locks related to the transaction immediately since this is a dry run
        transaction_api.release_all_locks_for_transaction(transaction_id)?;
        let finalized_transaction = transaction_api.submit_dry_run_transaction(transaction).await?;
        let finalize = finalized_transaction
            .finalize
            .ok_or_else(|| TransactionServiceError::InvariantError {
                details: format!("Dry run transaction {transaction_id} succeeded but was not finalized"),
            })?;
        Ok(ExecuteResult {
            finalize,
            execution_time: finalized_transaction.execution_time.unwrap_or_default(),
            execute_epoch: None,
            wasm_execution_points: 0,
            native_execution_points: 0,
        })
    }

    fn start_submit_transaction(
        &self,
        transaction: Transaction,
        context: Option<TransactionContext>,
        lock_ids: Vec<WalletLockId>,
        reply: Reply<Result<TransactionId, TransactionServiceError>>,
    ) {
        let candidate_id = transaction.calculate_id();
        let in_flight_guard = self.submissions.try_begin(candidate_id);

        let transaction_api = self.wallet_sdk.transaction_api();
        let new_account_info = context.as_ref().and_then(|c| c.new_account_data()).cloned();
        let linked_accounts = context
            .as_ref()
            .map(|c| c.linked_accounts.as_slice())
            .unwrap_or_default();
        // The poll submits any stored transaction, so the locks are linked in the write that stores it: an error
        // returned from here on means the wallet holds no transaction for the caller's inputs.
        let transaction_id = match transaction_api.insert_new_transaction(
            transaction,
            new_account_info,
            linked_accounts,
            false,
            &lock_ids,
        ) {
            Ok(id) => id,
            Err(err) => {
                drop(in_flight_guard);
                if reply.send(Err(err.into())).is_err() {
                    debug!(target: LOG_TARGET, "Caller dropped submit request before receiving error");
                }
                return;
            },
        };

        lock_tracked(&self.tracked).insert(transaction_id);
        if let Some(ctx) = &context {
            lock_deferred(&self.deferred_contexts).insert(transaction_id, ctx.clone());
        }

        let wallet_sdk = self.wallet_sdk.clone();
        let notify = self.notify.clone();
        let deferred_contexts = self.deferred_contexts.clone();
        let tracked = self.tracked.clone();
        let trigger_poll = self.trigger_poll.clone();
        let must_check_all = self.must_check_all.clone();
        tokio::spawn(async move {
            Self::complete_submit_transaction(
                wallet_sdk,
                notify,
                deferred_contexts,
                tracked,
                trigger_poll,
                must_check_all,
                in_flight_guard,
                transaction_id,
                context,
            )
            .await;
            if reply.send(Ok(transaction_id)).is_err() {
                debug!(target: LOG_TARGET, "Caller dropped submit request for {transaction_id} before reply");
            }
        });
    }

    async fn complete_submit_transaction(
        wallet_sdk: WalletSdk<TSpec>,
        notify: Notify<WalletEvent>,
        deferred_contexts: DeferredContexts,
        tracked: TrackedTransactions,
        trigger_poll: watch::Sender<()>,
        must_check_all: Arc<AtomicBool>,
        in_flight_guard: Option<InFlightSubmission>,
        transaction_id: TransactionId,
        context: Option<TransactionContext>,
    ) {
        let submission = wallet_sdk.transaction_api().submit_transaction(transaction_id).await;
        // Release the in-flight marker once the store update has settled so any waiting finalization check sees the
        // resulting status.
        drop(in_flight_guard);

        match submission {
            Ok(Submission::Submitted) => {
                lock_deferred(&deferred_contexts).remove(&transaction_id);
                must_check_all.store(true, Ordering::Release);
                let _ = trigger_poll.send(());
                notify.notify(TransactionSubmittedEvent {
                    transaction_id,
                    context,
                });
            },
            Ok(Submission::Rejected) => {
                lock_deferred(&deferred_contexts).remove(&transaction_id);
                lock_tracked(&tracked).remove(&transaction_id);
                notify.notify(TransactionInvalidEvent {
                    transaction_id,
                    status: TransactionStatus::InvalidTransaction,
                    finalize: None,
                    final_fee: None,
                });
            },
            Ok(Submission::Deferred) => {
                info!(
                    target: LOG_TARGET,
                    "Transaction {transaction_id} waits to be submitted until the wallet trusts a validator set"
                );
            },
            // The transaction is stored as `New`, so the poll submits it again: the wallet is committed to it and the
            // caller gets its id to follow. A failed call is also ambiguous, since the network may have received the
            // transaction before the error.
            Err(err) => {
                warn!(
                    target: LOG_TARGET,
                    "Submitting transaction {transaction_id} failed, it is queued to be submitted again: {err}"
                );
            },
        }
    }

    /// Starts a poll if none is already in progress.
    fn on_poll(&self, scope: CheckScope) {
        let permit = match self.poll_semaphore.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                debug!(target: LOG_TARGET, "Polling is already in progress");
                return;
            },
        };

        if matches!(scope, CheckScope::All) {
            self.must_check_all.store(false, Ordering::Release);
        }

        let wallet_sdk = self.wallet_sdk.clone();
        let notify = self.notify.clone();
        let deferred_contexts = self.deferred_contexts.clone();
        let tracked = self.tracked.clone();
        let submissions = self.submissions.clone();
        let must_check_all = self.must_check_all.clone();
        let trigger_poll = self.trigger_poll.clone();
        tokio::spawn(async move {
            if let Err(err) = Self::resubmit_new_transactions(
                &wallet_sdk,
                &notify,
                &deferred_contexts,
                &tracked,
                &submissions,
                &must_check_all,
                &trigger_poll,
            )
            .await
            {
                error!(target: LOG_TARGET, "Error resubmitting new transactions: {}", err);
            }
            match Self::check_pending_transactions(&wallet_sdk, &notify, &tracked, scope).await {
                Ok(true) => {},
                Ok(false) => {
                    if matches!(scope, CheckScope::All) {
                        must_check_all.store(true, Ordering::Release);
                    }
                },
                Err(err) => {
                    error!(target: LOG_TARGET, "Error checking pending transactions: {}", err);
                    if matches!(scope, CheckScope::All) {
                        must_check_all.store(true, Ordering::Release);
                    }
                },
            }
            if let Err(err) = Self::clear_stale_locks(&wallet_sdk) {
                error!(target: LOG_TARGET, "Error clearing stale locks: {}", err);
            }

            drop(permit);
        });
    }

    /// Brings the trusted validator set up to date in the background, when the wallet verifies its indexer.
    fn on_validator_set_sync(&self) {
        if !self.wallet_sdk.sdk_config().indexer_trust.is_verify() {
            return;
        }
        let wallet_sdk = self.wallet_sdk.clone();
        tokio::spawn(async move {
            if let Err(err) = wallet_sdk.validator_set_api().sync().await {
                warn!(target: LOG_TARGET, "Failed to bring the trusted validator set up to date: {err}");
            }
        });
    }

    /// Queries the result of a transaction the network reports as finalized and this wallet is waiting on.
    ///
    /// Waits for any in-flight submission of `tx_id` to settle first, then runs under the poll permit and re-reads the
    /// transaction's status so a poll that resolved the transaction in the meantime is not reported a second time.
    fn on_transaction_finalized(&self, notification: TransactionFinalizedNotification) {
        let tx_id = notification.transaction_id;
        let wallet_sdk = self.wallet_sdk.clone();
        let notify = self.notify.clone();
        let tracked = self.tracked.clone();
        let submissions = self.submissions.clone();
        let must_check_all = self.must_check_all.clone();
        let semaphore = self.poll_semaphore.clone();
        tokio::spawn(async move {
            submissions.wait_until_settled(tx_id).await;
            let Ok(_permit) = semaphore.acquire_owned().await else {
                return;
            };
            if !Self::is_pending_in_wallet(&wallet_sdk, tx_id) {
                debug!(target: LOG_TARGET, "Transaction {tx_id} was resolved by a poll");
                return;
            }
            info!(
                target: LOG_TARGET,
                "Transaction {tx_id} finalized with outcome {:?}. Requesting result", notification.outcome
            );
            match Self::check_pending_transaction(&wallet_sdk, &notify, &tracked, tx_id).await {
                Ok(true) => {},
                Ok(false) => {
                    must_check_all.store(true, Ordering::Release);
                },
                Err(err) => {
                    error!(target: LOG_TARGET, "Error checking finalized transaction {tx_id}: {err}");
                    must_check_all.store(true, Ordering::Release);
                },
            }
        });
    }

    fn is_pending_in_wallet(wallet_sdk: &WalletSdk<TSpec>, tx_id: TransactionId) -> bool {
        match wallet_sdk.transaction_api().get(tx_id).optional() {
            Ok(Some(transaction)) => transaction.status == TransactionStatus::Pending,
            Ok(None) => false,
            Err(err) => {
                error!(target: LOG_TARGET, "Error loading transaction {tx_id}: {err}");
                false
            },
        }
    }

    fn clear_stale_locks(wallet_sdk: &WalletSdk<TSpec>) -> Result<(), TransactionServiceError> {
        let transaction_api = wallet_sdk.locks_api();
        let num_cleared = transaction_api.clear_stale_locks()?;
        if num_cleared > 0 {
            info!(
                target: LOG_TARGET,
                "Cleared {} stale wallet lock(s)",
                num_cleared
            );
        } else {
            debug!(
                target: LOG_TARGET,
                "No stale wallet locks to clear",
            );
        }
        Ok(())
    }

    async fn resubmit_new_transactions(
        wallet_sdk: &WalletSdk<TSpec>,
        notify: &Notify<WalletEvent>,
        deferred_contexts: &DeferredContexts,
        tracked: &TrackedTransactions,
        submissions: &SubmissionCoordinator,
        must_check_all: &AtomicBool,
        trigger_poll: &watch::Sender<()>,
    ) -> Result<(), TransactionServiceError> {
        let transaction_api = wallet_sdk.transaction_api();
        let new_transactions = transaction_api.fetch_all(Some(TransactionStatus::New), None)?;
        let log_level = if new_transactions.is_empty() {
            Level::Debug
        } else {
            Level::Info
        };
        log!(
            target: LOG_TARGET,
            log_level,
            "{} new transaction(s)",
            new_transactions.len()
        );
        for transaction in new_transactions {
            let transaction_id = transaction.id;
            if submissions.is_in_flight(&transaction_id) {
                debug!(
                    target: LOG_TARGET,
                    "Skipping resubmit of {transaction_id}: initial submission is still in flight"
                );
                continue;
            }
            lock_tracked(tracked).insert(transaction_id);
            let level = if lock_deferred(deferred_contexts).contains_key(&transaction_id) {
                Level::Debug
            } else {
                Level::Info
            };
            log!(target: LOG_TARGET, level, "Resubmitting transaction {transaction_id}");
            let submission = match transaction_api.submit_transaction(transaction_id).await {
                Ok(submission) => submission,
                // The transaction stays `New` for the next poll, and the ones after it are submitted now.
                Err(err) => {
                    warn!(target: LOG_TARGET, "Resubmitting transaction {transaction_id} failed: {err}");
                    continue;
                },
            };
            match submission {
                // The store keeps only a transaction's new-account data, so that is all the context a transaction
                // inserted before a restart carries.
                Submission::Submitted => {
                    let context = lock_deferred(deferred_contexts).remove(&transaction_id).or_else(|| {
                        transaction.new_account_info.map(|data| {
                            TransactionContext::default().with_kind(TransactionContextKind::NewAccount(data))
                        })
                    });
                    must_check_all.store(true, Ordering::Release);
                    let _ = trigger_poll.send(());
                    notify.notify(TransactionSubmittedEvent {
                        transaction_id,
                        context,
                    });
                },
                Submission::Rejected => {
                    lock_deferred(deferred_contexts).remove(&transaction_id);
                    lock_tracked(tracked).remove(&transaction_id);
                    notify.notify(TransactionInvalidEvent {
                        transaction_id,
                        status: TransactionStatus::InvalidTransaction,
                        finalize: None,
                        final_fee: None,
                    });
                },
                // The rest wait on the same validator set.
                Submission::Deferred => break,
            }
        }
        Ok(())
    }

    async fn check_pending_transactions(
        wallet_sdk: &WalletSdk<TSpec>,
        notify: &Notify<WalletEvent>,
        tracked: &TrackedTransactions,
        scope: CheckScope,
    ) -> Result<bool, TransactionServiceError> {
        let transaction_api = wallet_sdk.transaction_api();
        let pending_transactions = transaction_api.fetch_all(Some(TransactionStatus::Pending), None)?;
        let log_level = if pending_transactions.is_empty() {
            Level::Debug
        } else {
            Level::Info
        };
        log!(
            target: LOG_TARGET,
            log_level,
            "{} pending transaction(s)",
            pending_transactions.len()
        );
        let mut all_checked_cleanly = true;
        for transaction in pending_transactions {
            let tx_id = transaction.id;
            if !scope.includes(&transaction) {
                trace!(
                    target: LOG_TARGET,
                    "Transaction {tx_id} pending for {:?}, waiting for the finalization stream",
                    time_since(transaction.last_update_time)
                );
                continue;
            }
            info!(
                target: LOG_TARGET,
                "Requesting result for transaction {tx_id}",
            );
            // One transaction that fails to check leaves it pending for the next poll, and the rest are still checked.
            if let Err(err) = Self::check_pending_transaction(wallet_sdk, notify, tracked, tx_id).await {
                error!(target: LOG_TARGET, "Error checking pending transaction {tx_id}: {err}");
                all_checked_cleanly = false;
            }
        }
        Ok(all_checked_cleanly)
    }

    /// Queries the network for the result of a pending transaction, storing it and emitting the wallet event if it
    /// has finalized. Returns `true` when the transaction reached a terminal state.
    async fn check_pending_transaction(
        wallet_sdk: &WalletSdk<TSpec>,
        notify: &Notify<WalletEvent>,
        tracked: &TrackedTransactions,
        tx_id: TransactionId,
    ) -> Result<bool, TransactionServiceError> {
        let transaction_api = wallet_sdk.transaction_api();
        let maybe_finalized_transaction = transaction_api.check_and_store_finalized_transaction(tx_id).await?;

        match maybe_finalized_transaction {
            Some(transaction) => {
                lock_tracked(tracked).remove(&tx_id);
                debug!(
                    target: LOG_TARGET,
                    "Transaction {} has been finalized: {}",
                    transaction.id,
                    transaction.status,
                );
                match transaction.finalize {
                    Some(finalize) => {
                        notify.notify(TransactionFinalizedEvent {
                            transaction_id: tx_id,
                            finalize,
                            final_fee: transaction.final_fee.unwrap_or_default(),
                            status: transaction.status,
                        });
                    },
                    None => notify.notify(TransactionInvalidEvent {
                        transaction_id: tx_id,
                        status: transaction.status,
                        finalize: transaction.finalize,
                        final_fee: transaction.final_fee,
                    }),
                }
                Ok(true)
            },
            None => {
                debug!(
                    target: LOG_TARGET,
                    "Transaction {tx_id} is still pending",
                );
                Ok(false)
            },
        }
    }

    fn on_event(&mut self, event: WalletEvent) -> Result<(), TransactionServiceError> {
        match event {
            WalletEvent::TransactionSubmitted(event) => {
                lock_tracked(&self.tracked).insert(event.transaction_id);
                let _ = self.trigger_poll.send(());
            },
            WalletEvent::TransactionInvalid(event) => {
                lock_tracked(&self.tracked).remove(&event.transaction_id);
            },
            WalletEvent::TransactionFinalized(event) => {
                lock_tracked(&self.tracked).remove(&event.transaction_id);
            },
            WalletEvent::AccountChangedOnChain(_) |
            WalletEvent::AuthLoginRequest(_) |
            WalletEvent::AccountCreatedOnChain(_) |
            WalletEvent::UtxoRecoveryStarted(_) |
            WalletEvent::UtxoRecovered(_) |
            WalletEvent::UtxoRecoveryCompleted(_) |
            WalletEvent::UtxoSpent(_) |
            WalletEvent::UtxoBurnt(_) |
            WalletEvent::TransactionRequestCreated(_) |
            WalletEvent::ValidatorSetReanchored(_) => {},
        }
        Ok(())
    }
}
