//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

mod support;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use futures::StreamExt;
use tari_consensus_types::Decision;
use tari_crypto::ristretto::RistrettoSecretKey;
use tari_engine_types::{
    Epoch,
    commit_result::{AbortReason, ExecuteResult, FinalizeResult, TransactionResult},
    fees::FeeReceipt,
    substate::{SubstateDiff, SubstateId},
    transaction_receipt::FinalizeOutcome,
};
use tari_indexer_client::types::{EpochCheckpointEntry, ValidatorSetCommittee, WatchedSubstateItem};
use tari_ootle_common_types::{
    StateVersion,
    SubstateVersion,
    optional::IsNotFoundError,
    response_status::{ResponseErrorStatus, TransactionStatusResponseError},
    shard::Shard,
};
use tari_ootle_transaction::{Transaction, TransactionEnvelope, TransactionId, args};
use tari_ootle_wallet_sdk::{
    models::{AuthLoginRequestEvent, TransactionContext, TransactionContextKind, TransactionStatus, WalletEvent},
    network::{
        FetchedSubstates,
        FetchedUtxos,
        PlacedTagAndNoncePair,
        SubstateQueryResult,
        TransactionFinalizedNotification,
        TransactionFinalizedResult,
        TransactionFinalizedStream,
        TransactionQueryResult,
        UtxoUpdateStream,
        WalletNetworkInterface,
    },
    storage::{ReadableWalletStore, WalletStoreReader},
};
use tari_ootle_wallet_sdk_services::{
    notify::Notify,
    transaction_service::{TransactionService, TransactionServiceConfig, TransactionServiceHandle},
};
use tari_shutdown::Shutdown;
use tari_template_abi::TemplateDef;
use tari_template_lib::types::{ResourceAddress, TemplateAddress};
use time::{OffsetDateTime, PrimitiveDateTime};
use tokio::sync::{Notify as TokioNotify, broadcast, mpsc};

use crate::support::TestWithNetwork;

#[derive(Debug, thiserror::Error)]
enum ScriptedError {
    #[error("{0}")]
    Internal(&'static str),
    #[error("{0}")]
    Rejected(&'static str),
}

impl IsNotFoundError for ScriptedError {
    fn is_not_found_error(&self) -> bool {
        false
    }
}

impl TransactionStatusResponseError for ScriptedError {
    fn get_status(&self) -> ResponseErrorStatus {
        match self {
            Self::Internal(msg) => ResponseErrorStatus::InternalError {
                message: (*msg).to_string(),
            },
            Self::Rejected(msg) => ResponseErrorStatus::TransactionRejected {
                message: (*msg).to_string(),
            },
        }
    }

    fn get_error_message(&self) -> String {
        self.to_string()
    }
}

#[derive(Debug, Default)]
struct BlockingGate {
    entered: AtomicUsize,
    release: TokioNotify,
}

impl BlockingGate {
    fn entered_count(&self) -> usize {
        self.entered.load(Ordering::SeqCst)
    }

    fn release_all(&self) {
        self.release.notify_waiters();
    }
}

/// A network that answers each result query with the next scripted result (the last one repeats) and lets the test
/// push finalization notifications onto the subscription stream. Only the first subscription succeeds: once its
/// sender is dropped the stream ends and every re-subscription fails, which is how a test takes the stream down.
///
/// A test that needs to know which query saw a result scripts a single repeating one and swaps it with
/// [`Self::set_result`] at the moment of its choosing, rather than relying on queries arriving in a fixed order.
#[derive(Debug, Clone)]
struct ScriptedNetwork {
    results: Arc<Mutex<VecDeque<TransactionFinalizedResult>>>,
    query_count: Arc<AtomicUsize>,
    subscribe_count: Arc<AtomicUsize>,
    notifications: Arc<Mutex<Option<mpsc::UnboundedReceiver<TransactionFinalizedNotification>>>>,
    notification_tx: mpsc::WeakUnboundedSender<TransactionFinalizedNotification>,
    /// Transactions whose result query fails.
    failing: Arc<Mutex<HashSet<TransactionId>>>,
    /// Remaining transient query failures per transaction.
    transient_query_failures: Arc<Mutex<HashMap<TransactionId, usize>>>,
    /// How many of the coming submissions fail.
    failing_submits: Arc<AtomicUsize>,
    /// Transactions whose every submission fails.
    always_failing_submits: Arc<Mutex<HashSet<TransactionId>>>,
    /// Optional gate blocking the first submission of a target transaction while rejecting concurrent duplicates.
    gated_submit: Arc<Mutex<Option<(TransactionId, Arc<BlockingGate>)>>>,
    /// Optional gate blocking dry-run submissions.
    gated_dry_run: Arc<Mutex<Option<Arc<BlockingGate>>>>,
    /// Transactions that commit and emit a finalization notification inside `submit_transaction` before returning.
    notify_during_submit: Arc<Mutex<HashSet<TransactionId>>>,
    submit_count: Arc<AtomicUsize>,
}

impl ScriptedNetwork {
    fn new(
        results: Vec<TransactionFinalizedResult>,
    ) -> (Self, mpsc::UnboundedSender<TransactionFinalizedNotification>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let network = Self {
            results: Arc::new(Mutex::new(results.into())),
            query_count: Arc::new(AtomicUsize::new(0)),
            subscribe_count: Arc::new(AtomicUsize::new(0)),
            notifications: Arc::new(Mutex::new(Some(rx))),
            notification_tx: tx.downgrade(),
            failing: Arc::new(Mutex::new(HashSet::new())),
            transient_query_failures: Arc::new(Mutex::new(HashMap::new())),
            failing_submits: Arc::new(AtomicUsize::new(0)),
            always_failing_submits: Arc::new(Mutex::new(HashSet::new())),
            gated_submit: Arc::new(Mutex::new(None)),
            gated_dry_run: Arc::new(Mutex::new(None)),
            notify_during_submit: Arc::new(Mutex::new(HashSet::new())),
            submit_count: Arc::new(AtomicUsize::new(0)),
        };
        (network, tx)
    }

    fn query_count(&self) -> usize {
        self.query_count.load(Ordering::SeqCst)
    }

    /// Subscription attempts, refused ones included. The first tells a test the service is listening; a second
    /// tells it the service has noticed the stream end and fallen back to polling.
    fn subscribe_count(&self) -> usize {
        self.subscribe_count.load(Ordering::SeqCst)
    }

    /// Makes every result query for `transaction_id` fail from now on.
    fn fail_queries_for(&self, transaction_id: TransactionId) {
        self.failing.lock().unwrap().insert(transaction_id);
    }

    /// Makes the next `count` result queries for `transaction_id` fail with a transient error.
    fn fail_next_queries_for(&self, transaction_id: TransactionId, count: usize) {
        self.transient_query_failures
            .lock()
            .unwrap()
            .insert(transaction_id, count);
    }

    /// Blocks the first submission of `transaction_id` on the returned gate and rejects duplicate submissions of it.
    fn gate_first_submit_of(&self, transaction_id: TransactionId) -> Arc<BlockingGate> {
        let gate = Arc::new(BlockingGate::default());
        *self.gated_submit.lock().unwrap() = Some((transaction_id, gate.clone()));
        gate
    }

    /// Blocks dry-run submissions on the returned gate.
    fn gate_dry_runs(&self) -> Arc<BlockingGate> {
        let gate = Arc::new(BlockingGate::default());
        *self.gated_dry_run.lock().unwrap() = Some(gate.clone());
        gate
    }

    /// Emits a `TransactionFinalizedNotification` for `transaction_id` during `submit_transaction` before it returns.
    fn emit_finalized_during_submit(&self, transaction_id: TransactionId) {
        self.notify_during_submit.lock().unwrap().insert(transaction_id);
    }

    /// Makes the next `count` submissions fail.
    fn fail_submits(&self, count: usize) {
        self.failing_submits.store(count, Ordering::SeqCst);
    }

    /// Makes every submission of `transaction_id` fail from now on.
    fn fail_every_submit_of(&self, transaction_id: TransactionId) {
        self.always_failing_submits.lock().unwrap().insert(transaction_id);
    }

    fn stop_failing_submits_of(&self, transaction_id: TransactionId) {
        self.always_failing_submits.lock().unwrap().remove(&transaction_id);
    }

    fn submit_count(&self) -> usize {
        self.submit_count.load(Ordering::SeqCst)
    }

    /// Makes `result` the answer to every query from now on.
    fn set_result(&self, result: TransactionFinalizedResult) {
        let mut results = self.results.lock().unwrap();
        results.clear();
        results.push_back(result);
    }
}

impl WalletNetworkInterface for ScriptedNetwork {
    type Error = ScriptedError;

    async fn query_substate(
        &self,
        _address: &SubstateId,
        _version: Option<SubstateVersion>,
        _local_search_only: bool,
        _include_proof: bool,
    ) -> Result<SubstateQueryResult, Self::Error> {
        panic!("ScriptedNetwork::query_substate called")
    }

    async fn get_substates(&self, _: &[SubstateId], _: bool) -> Result<FetchedSubstates, Self::Error> {
        panic!("ScriptedNetwork::get_substates called")
    }

    async fn get_substate_versions(
        &self,
        _: &[SubstateId],
    ) -> Result<HashMap<SubstateId, SubstateVersion>, Self::Error> {
        panic!("ScriptedNetwork::get_substate_versions called")
    }

    async fn submit_transaction(&self, transaction: Transaction) -> Result<TransactionId, Self::Error> {
        let tx_id = transaction.calculate_id();
        self.submit_count.fetch_add(1, Ordering::SeqCst);

        let maybe_gate = self
            .gated_submit
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|(id, gate)| (*id == tx_id).then(|| gate.clone()));
        if let Some(gate) = maybe_gate {
            let notified = gate.release.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let attempt = gate.entered.fetch_add(1, Ordering::SeqCst);
            if attempt > 0 {
                return Err(ScriptedError::Rejected("duplicate concurrent submission"));
            }
            notified.await;
        }

        if self.always_failing_submits.lock().unwrap().contains(&tx_id) {
            return Err(ScriptedError::Internal("the submission always fails"));
        }
        if self
            .failing_submits
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ScriptedError::Internal("the submission failed"));
        }
        if self.notify_during_submit.lock().unwrap().remove(&tx_id) {
            self.set_result(committed(tx_id));
            if let Some(tx) = self.notification_tx.upgrade() {
                drop(tx.send(TransactionFinalizedNotification {
                    transaction_id: tx_id,
                    outcome: FinalizeOutcome::Commit,
                }));
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        Ok(tx_id)
    }

    async fn submit_transaction_envelope(&self, _: TransactionEnvelope) -> Result<TransactionId, Self::Error> {
        panic!("ScriptedNetwork::submit_transaction_envelope called")
    }

    async fn submit_dry_run_transaction(
        &self,
        transaction: Transaction,
    ) -> Result<TransactionQueryResult, Self::Error> {
        let tx_id = transaction.calculate_id();
        let maybe_gate = self.gated_dry_run.lock().unwrap().clone();
        if let Some(gate) = maybe_gate {
            let notified = gate.release.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            gate.entered.fetch_add(1, Ordering::SeqCst);
            notified.await;
        }
        Ok(TransactionQueryResult {
            transaction_id: tx_id,
            result: committed(tx_id),
            receipt: None,
            encoded_execution_result: None,
        })
    }

    async fn query_transaction_result(
        &self,
        transaction_id: TransactionId,
        _include_proof: bool,
    ) -> Result<TransactionQueryResult, Self::Error> {
        self.query_count.fetch_add(1, Ordering::SeqCst);
        if self.failing.lock().unwrap().contains(&transaction_id) {
            return Err(ScriptedError::Internal("the result query failed"));
        }
        {
            let mut transient = self.transient_query_failures.lock().unwrap();
            if let Some(remaining) = transient.get_mut(&transaction_id) &&
                *remaining > 0
            {
                *remaining -= 1;
                return Err(ScriptedError::Internal("transient result query failure"));
            }
        }
        let mut results = self.results.lock().unwrap();
        let result = if results.len() > 1 {
            results.pop_front().unwrap()
        } else {
            results.front().cloned().expect("no scripted result")
        };
        Ok(TransactionQueryResult {
            transaction_id,
            result,
            receipt: None,
            encoded_execution_result: None,
        })
    }

    async fn subscribe_transaction_finalized(&self) -> Result<TransactionFinalizedStream<Self::Error>, Self::Error> {
        self.subscribe_count.fetch_add(1, Ordering::SeqCst);
        match self.notifications.lock().unwrap().take() {
            Some(rx) => Ok(tokio_stream::wrappers::UnboundedReceiverStream::new(rx).map(Ok).boxed()),
            None => Err(ScriptedError::Internal("finalization stream unavailable")),
        }
    }

    async fn fetch_template_definition(&self, _: TemplateAddress) -> Result<TemplateDef, Self::Error> {
        panic!("ScriptedNetwork::fetch_template_definition called")
    }

    async fn stream_stealth_utxo_updates(
        &self,
        _: Epoch,
        _: ResourceAddress,
        _: Vec<(Shard, StateVersion)>,
        _: bool,
    ) -> Result<UtxoUpdateStream<Self::Error>, Self::Error> {
        panic!("ScriptedNetwork::stream_stealth_utxo_updates called")
    }

    async fn list_watched_substates(
        &self,
        _: Option<TemplateAddress>,
        _: Option<u64>,
        _: Option<u64>,
    ) -> Result<Vec<WatchedSubstateItem>, Self::Error> {
        panic!("ScriptedNetwork::list_watched_substates called")
    }

    async fn fetch_utxos(
        &self,
        _: ResourceAddress,
        _: Vec<PlacedTagAndNoncePair>,
    ) -> Result<FetchedUtxos, Self::Error> {
        panic!("ScriptedNetwork::fetch_utxos called")
    }

    async fn get_latest_epoch_checkpoint(&self, _shard: Shard) -> Result<EpochCheckpointEntry, Self::Error> {
        panic!("ScriptedNetwork called")
    }

    async fn get_latest_shard_group_checkpoints(&self) -> Result<Vec<EpochCheckpointEntry>, Self::Error> {
        panic!("ScriptedNetwork called")
    }

    async fn list_epoch_checkpoints(
        &self,
        _from_epoch: Epoch,
        _limit: u32,
        _shard: Shard,
    ) -> Result<Vec<EpochCheckpointEntry>, Self::Error> {
        panic!("ScriptedNetwork called")
    }

    async fn get_committee(&self, _epoch: Epoch, _shard: Shard) -> Result<ValidatorSetCommittee, Self::Error> {
        panic!("ScriptedNetwork called")
    }

    async fn get_current_epoch(&self) -> Result<Epoch, Self::Error> {
        Ok(Epoch(1))
    }

    async fn get_consensus_epoch(&self) -> Result<Option<Epoch>, Self::Error> {
        panic!("ScriptedNetwork::get_consensus_epoch called")
    }

    async fn wait_until_ready(&self) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn now() -> PrimitiveDateTime {
    let now = OffsetDateTime::now_utc();
    PrimitiveDateTime::new(now.date(), now.time())
}

fn build_transaction() -> Transaction {
    build_transaction_valid_to(Epoch(100))
}

fn build_transaction_valid_to(max_epoch: Epoch) -> Transaction {
    Transaction::builder_localnet(max_epoch)
        .allocate_component_address("component")
        .put_last_instruction_output_on_workspace("bucket")
        .call_method("component", "new", args!["bucket"])
        .build_and_seal(&RistrettoSecretKey::from(1u64))
}

fn committed(transaction_id: TransactionId) -> TransactionFinalizedResult {
    let finalize = FinalizeResult::new(
        transaction_id.into_array().into(),
        vec![],
        vec![],
        TransactionResult::Accept(SubstateDiff::new()),
        FeeReceipt::default(),
    );
    TransactionFinalizedResult::Finalized {
        final_decision: Decision::Commit,
        execution_result: Some(Box::new(ExecuteResult {
            finalize,
            execution_time: Duration::from_secs(1),
            execute_epoch: None,
            wasm_execution_points: 0,
            native_execution_points: 0,
        })),
        execution_time: Duration::from_secs(1),
        finalized_time: now(),
        abort_details: None,
    }
}

fn aborted() -> TransactionFinalizedResult {
    TransactionFinalizedResult::Finalized {
        final_decision: Decision::Abort(AbortReason::LockInputsFailed),
        execution_result: None,
        execution_time: Duration::ZERO,
        finalized_time: now(),
        abort_details: Some("inputs locked".to_string()),
    }
}

struct Running {
    handle: TransactionServiceHandle,
    notify: Notify<WalletEvent>,
    events: broadcast::Receiver<WalletEvent>,
    _shutdown: Shutdown,
    test: TestWithNetwork<ScriptedNetwork>,
}

/// Starts the service and waits for it to subscribe to the finalization stream, so that a test that pushes a
/// notification knows there is something listening for it.
async fn start(config: TransactionServiceConfig, network: ScriptedNetwork) -> Running {
    let watched = network.clone();
    let test = TestWithNetwork::with_network(network);
    let notify = Notify::new(16);
    let shutdown = Shutdown::new();
    let (service, handle) =
        TransactionService::with_config(config, notify.clone(), test.sdk().clone(), shutdown.to_signal());
    let events = notify.subscribe();
    tokio::spawn(service.run());
    assert!(
        wait_until(|| watched.subscribe_count() >= 1).await,
        "service never subscribed to the finalization stream"
    );
    Running {
        handle,
        notify,
        events,
        _shutdown: shutdown,
        test,
    }
}

/// How long a test waits for the service to do something before calling it stuck. This is a deadlock detector,
/// not a performance assertion: the suite runs its tests in parallel, each on its own multi-threaded runtime, so a
/// loaded machine can starve any one of them for seconds at a time. It sits far above the work it covers, because
/// a deadline that merely exceeds the expected duration fails the run instead of the code.
const WAIT_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a test watches for something that must *not* happen. Starvation can only cut such a window short,
/// weakening the check, never failing it, so this stays small.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

/// Waits until the network stops being queried and returns the count it settled at. The subscription catch-up
/// poll and the post-submit check race each other, so the number of queries a test has seen by the time it is
/// ready to act is not fixed; what is fixed is that the count stops moving once both have run.
async fn wait_until_queries_settle(network: &ScriptedNetwork) -> usize {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        let before = network.query_count();
        tokio::time::sleep(QUIET_WINDOW).await;
        if network.query_count() == before {
            return before;
        }
        assert!(Instant::now() < deadline, "the network never stopped being queried");
    }
}

/// Polls until `condition` holds. Returns false if it has not held within [`WAIT_TIMEOUT`].
async fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
    tokio::time::timeout(WAIT_TIMEOUT, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok()
}

/// Waits for the wallet to report `transaction_id` finalized, returning its status.
async fn wait_for_finalized(
    events: &mut broadcast::Receiver<WalletEvent>,
    transaction_id: TransactionId,
) -> Option<TransactionStatus> {
    tokio::time::timeout(WAIT_TIMEOUT, async {
        loop {
            match events.recv().await.unwrap() {
                WalletEvent::TransactionFinalized(event) if event.transaction_id == transaction_id => {
                    break event.status;
                },
                WalletEvent::TransactionInvalid(event) if event.transaction_id == transaction_id => {
                    break event.status;
                },
                _ => {},
            }
        }
    })
    .await
    .ok()
}

fn fast_config() -> TransactionServiceConfig {
    TransactionServiceConfig {
        poll_interval: Duration::from_millis(50),
        post_submit_check_delay: Duration::from_millis(20),
        silent_transaction_timeout: Duration::from_secs(60),
        stream_reconnect_backoff: Duration::from_millis(20),
        validator_set_sync_interval: Duration::from_secs(60 * 60),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn finalization_notification_is_acted_on_without_waiting_for_the_poll() {
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let (network, notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending]);
    let mut running = start(fast_config(), network.clone()).await;

    running.handle.submit_transaction(transaction).await.unwrap();
    // The post-submit check finds it pending, and nothing then queries a transaction younger than the silent
    // timeout, so the count settles. Every query so far has seen `Pending`, so none of them can have finalized it.
    let settled = wait_until_queries_settle(&network).await;
    assert!(settled >= 1, "post-submit check never ran");

    // Only a query made from here on can see the commit, which is what makes the next one attributable.
    network.set_result(committed(transaction_id));

    // A notification for someone else's transaction is ignored.
    notifications
        .send(TransactionFinalizedNotification {
            transaction_id: TransactionId::new([9u8; 32]),
            outcome: FinalizeOutcome::Commit,
        })
        .unwrap();
    notifications
        .send(TransactionFinalizedNotification {
            transaction_id,
            outcome: FinalizeOutcome::Commit,
        })
        .unwrap();

    let status = wait_for_finalized(&mut running.events, transaction_id).await;
    assert_eq!(status, Some(TransactionStatus::Accepted));
    // One further query, and the notification is the only thing that could have caused it: the poll skips a
    // transaction younger than the silent timeout.
    assert_eq!(network.query_count(), settled + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn abort_is_reported_without_a_notification() {
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let (network, _notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending, aborted()]);
    let config = TransactionServiceConfig {
        silent_transaction_timeout: Duration::from_secs(1),
        ..fast_config()
    };
    let mut running = start(config, network.clone()).await;

    running.handle.submit_transaction(transaction).await.unwrap();

    let status = wait_for_finalized(&mut running.events, transaction_id).await;
    assert_eq!(status, Some(TransactionStatus::Rejected));
    // The post-submit check found it pending and a later poll, once it had been silent for the timeout, found the
    // abort. How many queries the subscription catch-up adds alongside those is not fixed.
    assert!(network.query_count() >= 2, "the abort was reported without a poll");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_pending_transaction_is_polled_while_the_stream_is_down() {
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let (network, notifications) =
        ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending, committed(transaction_id)]);
    let mut running = start(fast_config(), network.clone()).await;

    drop(notifications);
    // The stream ends and the service re-subscribes. This network refuses every subscription after the first, so
    // the attempt marks the point from which the service has only the poll.
    assert!(
        wait_until(|| network.subscribe_count() >= 2).await,
        "service never re-subscribed after the stream ended"
    );

    running.handle.submit_transaction(transaction).await.unwrap();

    let status = wait_for_finalized(&mut running.events, transaction_id).await;
    assert_eq!(status, Some(TransactionStatus::Accepted));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transaction_that_fails_to_check_does_not_hold_up_the_others() {
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let failing = build_transaction_valid_to(Epoch(101));
    let (network, notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending]);
    network.fail_queries_for(failing.calculate_id());
    let mut running = start(fast_config(), network.clone()).await;
    drop(notifications);
    assert!(
        wait_until(|| network.subscribe_count() >= 2).await,
        "service never re-subscribed after the stream ended"
    );

    running.handle.submit_transaction(transaction).await.unwrap();
    // The poll checks the newest pending transaction first, so the failing one goes ahead of the other.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    running.handle.submit_transaction(failing).await.unwrap();
    network.set_result(committed(transaction_id));

    let status = wait_for_finalized(&mut running.events, transaction_id).await;
    assert_eq!(status, Some(TransactionStatus::Accepted));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transaction_whose_submission_fails_is_queued_and_submitted_by_the_poll() {
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let (network, _notifications) = ScriptedNetwork::new(vec![committed(transaction_id)]);
    network.fail_submits(1);
    let mut running = start(fast_config(), network.clone()).await;

    // The wallet holds the transaction and submits it again, so the caller gets its id rather than an error.
    let submitted = running.handle.submit_transaction(transaction).await.unwrap();
    assert_eq!(submitted, transaction_id);

    let status = wait_for_finalized(&mut running.events, transaction_id).await;
    assert_eq!(status, Some(TransactionStatus::Accepted));
    assert_eq!(network.submit_count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transaction_that_fails_to_submit_does_not_hold_up_the_others() {
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let failing = build_transaction_valid_to(Epoch(101));
    let (network, _notifications) = ScriptedNetwork::new(vec![committed(transaction_id)]);
    network.fail_every_submit_of(transaction_id);
    network.fail_every_submit_of(failing.calculate_id());
    let mut running = start(fast_config(), network.clone()).await;

    running.handle.submit_transaction(transaction).await.unwrap();
    // The poll submits the newest transaction first, so the failing one goes ahead of the other.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    running.handle.submit_transaction(failing).await.unwrap();
    network.stop_failing_submits_of(transaction_id);

    let status = wait_for_finalized(&mut running.events, transaction_id).await;
    assert_eq!(status, Some(TransactionStatus::Accepted));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transaction_is_not_stored_when_its_lock_cannot_be_linked() {
    let (network, _notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending]);
    let running = start(fast_config(), network.clone()).await;
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let sdk = running.test.sdk();
    let free_lock = running.test.new_lock().keep_locked();
    // A lock belongs to one transaction, so a lock already linked to another cannot be linked to this one.
    let linked_lock = running.test.new_lock().keep_locked();
    let other_transaction_id = TransactionId::new([1u8; 32]);
    sdk.transaction_api()
        .locks_set_transaction_id(linked_lock, other_transaction_id)
        .unwrap();

    running
        .handle
        .submit_transaction_with_locks(transaction, None, vec![free_lock, linked_lock])
        .await
        .unwrap_err();

    let linked = sdk
        .locks_api()
        .get_locks_by_transaction_id(other_transaction_id)
        .unwrap();
    assert_eq!(
        linked,
        vec![linked_lock],
        "the lock stays linked to the transaction it was linked to"
    );

    assert!(
        sdk.transaction_api()
            .get(transaction_id)
            .unwrap_err()
            .is_not_found_error()
    );
    assert_eq!(
        sdk.store()
            .with_read_tx(|tx| tx.locks_get(free_lock))
            .unwrap()
            .transaction_id,
        None
    );
    assert_eq!(network.submit_count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lock_stays_free_when_its_transaction_cannot_be_stored() {
    let (network, _notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending]);
    let running = start(fast_config(), network.clone()).await;
    let transaction = build_transaction();
    let sdk = running.test.sdk();
    // Storing a transaction id twice fails, after the lock is linked in the same write.
    sdk.transaction_api()
        .insert_new_transaction(transaction.clone(), None, &[], false, &[])
        .unwrap();
    let lock_id = running.test.new_lock().keep_locked();

    running
        .handle
        .submit_transaction_with_opts(transaction, None, Some(lock_id))
        .await
        .unwrap_err();

    // A retry seals a new transaction, which takes the same lock.
    let retry = build_transaction_valid_to(Epoch(101));
    let retry_id = running
        .handle
        .submit_transaction_with_opts(retry, None, Some(lock_id))
        .await
        .unwrap();
    assert_eq!(sdk.locks_api().get_locks_by_transaction_id(retry_id).unwrap(), [
        lock_id
    ]);
}

#[tokio::test(flavor = "multi_thread")]
async fn poll_does_not_double_submit_an_in_flight_submission_or_clobber_its_locks() {
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let (network, _notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending]);
    let gate = network.gate_first_submit_of(transaction_id);
    let config = TransactionServiceConfig {
        poll_interval: Duration::from_millis(20),
        ..fast_config()
    };
    let mut running = start(config, network.clone()).await;
    let lock_id = running.test.new_lock().keep_locked();
    let context = TransactionContext::default().with_kind(TransactionContextKind::ClaimBurn {
        file_name: "burn_proof.json".to_string(),
    });

    let handle = running.handle.clone();
    let submit_task = tokio::spawn(async move {
        handle
            .submit_transaction_with_opts(transaction, Some(context), Some(lock_id))
            .await
    });

    assert!(
        wait_until(|| gate.entered_count() >= 1).await,
        "initial submission never started"
    );
    // Let several poll intervals fire while the initial submission is still in flight.
    tokio::time::sleep(Duration::from_millis(100)).await;
    gate.release_all();

    let submitted_id = submit_task.await.unwrap().unwrap();
    assert_eq!(submitted_id, transaction_id);
    assert_eq!(
        network.submit_count(),
        1,
        "background poll double-submitted an already in-flight transaction"
    );
    assert_eq!(
        running
            .test
            .sdk()
            .locks_api()
            .get_locks_by_transaction_id(transaction_id)
            .unwrap(),
        vec![lock_id],
        "linked lock was released by a duplicate concurrent submission"
    );

    let submitted_context = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match running.events.recv().await.unwrap() {
                WalletEvent::TransactionSubmitted(ev) if ev.transaction_id == transaction_id => {
                    break ev.context;
                },
                WalletEvent::TransactionInvalid(ev) if ev.transaction_id == transaction_id => {
                    panic!("in-flight transaction was falsely marked invalid: {ev:?}");
                },
                _ => {},
            }
        }
    })
    .await
    .expect("TransactionSubmittedEvent was not emitted");
    assert!(
        matches!(
            submitted_context.and_then(|c| c.kind),
            Some(TransactionContextKind::ClaimBurn { ref file_name }) if file_name == "burn_proof.json"
        ),
        "TransactionSubmittedEvent lost its ClaimBurn context"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_dry_run_does_not_block_finalization_stream_or_concurrent_submissions() {
    let live_tx = build_transaction();
    let live_tx_id = live_tx.calculate_id();
    let dry_run_tx = Transaction::builder_localnet(Epoch(102))
        .with_dry_run(true)
        .allocate_component_address("component")
        .put_last_instruction_output_on_workspace("bucket")
        .call_method("component", "new", args!["bucket"])
        .build_and_seal(&RistrettoSecretKey::from(2u64));
    let second_tx = build_transaction_valid_to(Epoch(103));
    let second_tx_id = second_tx.calculate_id();

    let (network, notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending]);
    let dry_run_gate = network.gate_dry_runs();
    let mut running = start(fast_config(), network.clone()).await;

    running.handle.submit_transaction(live_tx).await.unwrap();
    let _settled = wait_until_queries_settle(&network).await;

    let dry_run_handle = running.handle.clone();
    let dry_run_task = tokio::spawn(async move { dry_run_handle.submit_dry_run_transaction(dry_run_tx).await });
    assert!(
        wait_until(|| dry_run_gate.entered_count() == 1).await,
        "dry run never entered network call"
    );

    // While the dry-run HTTP call is stalled in flight, finalization notifications and new submissions must still
    // proceed without head-of-line blocking.
    network.set_result(committed(live_tx_id));
    notifications
        .send(TransactionFinalizedNotification {
            transaction_id: live_tx_id,
            outcome: FinalizeOutcome::Commit,
        })
        .unwrap();

    let finalized_while_dry_run_blocked = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let WalletEvent::TransactionFinalized(ev) = running.events.recv().await.unwrap() &&
                ev.transaction_id == live_tx_id
            {
                break ev.status;
            }
        }
    })
    .await;
    assert_eq!(
        finalized_while_dry_run_blocked.ok(),
        Some(TransactionStatus::Accepted),
        "in-flight dry run blocked finalization stream processing"
    );

    let submitted_while_blocked =
        tokio::time::timeout(Duration::from_secs(2), running.handle.submit_transaction(second_tx))
            .await
            .expect("in-flight dry run blocked concurrent transaction submission")
            .unwrap();
    assert_eq!(submitted_while_blocked, second_tx_id);

    dry_run_gate.release_all();
    let dry_run_res = dry_run_task.await.unwrap().unwrap();
    assert!(dry_run_res.finalize.result.is_accept());
}

#[tokio::test(flavor = "multi_thread")]
async fn finalization_arriving_during_submission_or_after_event_lag_is_acted_on() {
    let early_tx = build_transaction();
    let early_tx_id = early_tx.calculate_id();
    let lagged_tx = build_transaction_valid_to(Epoch(104));
    let lagged_tx_id = lagged_tx.calculate_id();

    let (network, notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending]);
    network.emit_finalized_during_submit(early_tx_id);
    // Disable post-submit and silent-timeout rescue inside the 2s window so only the finalization stream can resolve.
    let config = TransactionServiceConfig {
        poll_interval: Duration::from_secs(60),
        post_submit_check_delay: Duration::from_secs(60),
        silent_transaction_timeout: Duration::from_secs(60),
        stream_reconnect_backoff: Duration::from_millis(20),
        validator_set_sync_interval: Duration::from_secs(60 * 60),
    };
    let mut running = start(config, network.clone()).await;

    running.handle.submit_transaction(early_tx).await.unwrap();
    let early_status = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let WalletEvent::TransactionFinalized(ev) = running.events.recv().await.unwrap() &&
                ev.transaction_id == early_tx_id
            {
                break ev.status;
            }
        }
    })
    .await;
    assert_eq!(
        early_status.ok(),
        Some(TransactionStatus::Accepted),
        "finalization notification arriving before submit_transaction returned was dropped"
    );

    // Insert and mark a pending transaction directly while flooding the broadcast bus so `TransactionSubmitted` is
    // missed by `events_subscription` lag, then verify stream notifications still resolve it after lag recovery.
    network.set_result(TransactionFinalizedResult::Pending);
    running
        .test
        .sdk()
        .transaction_api()
        .insert_new_transaction(lagged_tx, None, &[], false, &[])
        .unwrap();
    running
        .test
        .sdk()
        .transaction_api()
        .submit_transaction(lagged_tx_id)
        .await
        .unwrap();
    for _ in 0..32 {
        running.notify.notify(AuthLoginRequestEvent);
    }
    // Drain our test receiver past the lag burst and give the service loop a moment to observe `RecvError::Lagged`.
    loop {
        match running.events.try_recv() {
            Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {},
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => break,
        }
    }
    tokio::time::sleep(Duration::from_millis(50)).await;

    network.set_result(committed(lagged_tx_id));
    notifications
        .send(TransactionFinalizedNotification {
            transaction_id: lagged_tx_id,
            outcome: FinalizeOutcome::Commit,
        })
        .unwrap();

    let lagged_status = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match running.events.recv().await {
                Ok(WalletEvent::TransactionFinalized(ev)) if ev.transaction_id == lagged_tx_id => {
                    break ev.status;
                },
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => panic!("event channel closed"),
            }
        }
    })
    .await;
    assert_eq!(
        lagged_status.ok(),
        Some(TransactionStatus::Accepted),
        "pending set was not resynchronized from storage after broadcast lag"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn transient_query_error_on_check_all_poll_retries_on_next_tick() {
    let transaction = build_transaction();
    let transaction_id = transaction.calculate_id();
    let (network, _notifications) = ScriptedNetwork::new(vec![committed(transaction_id)]);
    let config = TransactionServiceConfig {
        poll_interval: Duration::from_millis(30),
        post_submit_check_delay: Duration::from_millis(20),
        silent_transaction_timeout: Duration::from_secs(60),
        ..fast_config()
    };
    let mut running = start(config, network.clone()).await;
    // Wait for the initial stream-connect catch-up poll to settle while no transactions exist.
    let _initial = wait_until_queries_settle(&network).await;

    // Make the first post-submit `CheckScope::All` query fail transiently; no SSE notification is sent.
    network.fail_next_queries_for(transaction_id, 1);
    running.handle.submit_transaction(transaction).await.unwrap();

    let status = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let WalletEvent::TransactionFinalized(ev) = running.events.recv().await.unwrap() &&
                ev.transaction_id == transaction_id
            {
                break ev.status;
            }
        }
    })
    .await;
    assert_eq!(
        status.ok(),
        Some(TransactionStatus::Accepted),
        "transient query error during CheckScope::All cleared check_all_on_next_tick without retrying"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_tracks_stored_new_transactions_for_early_finalization_notifications() {
    let startup_tx = build_transaction();
    let startup_tx_id = startup_tx.calculate_id();
    let (network, _notifications) = ScriptedNetwork::new(vec![TransactionFinalizedResult::Pending]);
    network.emit_finalized_during_submit(startup_tx_id);

    let watched = network.clone();
    let test = TestWithNetwork::with_network(network);
    test.sdk()
        .transaction_api()
        .insert_new_transaction(startup_tx, None, &[], false, &[])
        .unwrap();

    let config = TransactionServiceConfig {
        poll_interval: Duration::from_millis(30),
        post_submit_check_delay: Duration::from_secs(60),
        silent_transaction_timeout: Duration::from_secs(60),
        stream_reconnect_backoff: Duration::from_millis(20),
        validator_set_sync_interval: Duration::from_secs(60 * 60),
    };
    let notify = Notify::new(16);
    let shutdown = Shutdown::new();
    let (service, _handle) =
        TransactionService::with_config(config, notify.clone(), test.sdk().clone(), shutdown.to_signal());
    let mut events = notify.subscribe();
    tokio::spawn(service.run());
    assert!(
        wait_until(|| watched.subscribe_count() >= 1).await,
        "service never subscribed to the finalization stream"
    );

    let status = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let WalletEvent::TransactionFinalized(ev) = events.recv().await.unwrap() &&
                ev.transaction_id == startup_tx_id
            {
                break ev.status;
            }
        }
    })
    .await;
    assert_eq!(
        status.ok(),
        Some(TransactionStatus::Accepted),
        "startup failed to seed New transactions into the tracked finalization set"
    );
}
