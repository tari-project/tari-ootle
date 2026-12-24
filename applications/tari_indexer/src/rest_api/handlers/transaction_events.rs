//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::pin::Pin;

use axum::{
    Extension,
    extract::Query,
    http::{HeaderMap, HeaderValue, header},
    response::{IntoResponse, Response, Sse, sse},
};
use futures::Stream;
use log::*;
use tari_engine_types::{encoded::Encoded, events::Event};
use tari_indexer_client::{
    event::{StreamedTransactionEvent, TransactionEvent},
    types::StreamTransactionEventsRequest,
};
use tari_ootle_transaction::TransactionId;
use tokio_stream::StreamExt;

use crate::{
    event_query_limits::WILDCARD_TOPIC_SCAN_LIMIT,
    network_state_sync::EventFilter,
    rest_api::{
        context::HandlerContext,
        error::ErrorResponse,
        handlers::HandlerResult,
        streaming::disable_proxy_buffering,
    },
    storage_sqlite::SqliteIndexerStore,
    store::{EventQuery, ReadOnlyStore, StoredEvent},
};

const LOG_TARGET: &str = "tari::indexer::rest_api::handlers::transaction_events";

/// Maximum number of events that can be replayed from the database on reconnect.
const MAX_REPLAY_EVENTS: u32 = 10_000;
/// Page size for DB replay queries.
const REPLAY_PAGE_SIZE: u32 = 500;

#[derive(Debug, Clone, Copy)]
struct ReplayLimits {
    page_size: u32,
    /// Pages a reconnect replay may read. A wildcard page can examine `wildcard_scan_limit` rows
    /// and deliver none, so the budget counts pages rather than delivered events.
    max_pages: u32,
    wildcard_scan_limit: u32,
}

const REPLAY_LIMITS: ReplayLimits = ReplayLimits {
    page_size: REPLAY_PAGE_SIZE,
    max_pages: MAX_REPLAY_EVENTS / REPLAY_PAGE_SIZE,
    wildcard_scan_limit: WILDCARD_TOPIC_SCAN_LIMIT,
};

#[utoipa::path(
    get,
    path = "/transactions/events/stream",
    description = "SSE stream of template-emitted transaction events. Supports catch-up via \
                    the `after_id` query parameter or `Last-Event-ID` header. A cursor older than the \
                    indexer's event retention window (see `event_retention_epochs` on /info) is refused \
                    with 410, and a stream whose catch-up reaches pruned events ends, so the reconnect is \
                    refused the same way.",
    params(
        ("topic" = Option<String>, Query, description = "Filter by event topic"),
        ("substate_id" = Option<String>, Query, description = "Filter by substate ID"),
        ("template_address" = Option<String>, Query, description = "Filter by template address"),
        ("resource_address" = Option<String>, Query, description = "Filter by resource address. \
            Matches only std.resource.* events, which carry the resource as their substate_id. \
            Vault events name no resource: filter those by substate_id (the vault ID)"),
        ("after_id" = Option<i64>, Query, description = "Resume from this event ID (exclusive)"),
    ),
    responses(
        (status = 200, description = "SSE stream of transaction events"),
        (status = BAD_REQUEST, description = "Invalid request parameters", body = ErrorResponse),
        (status = 410, description = "Events after the resume cursor have been pruned", body = ErrorResponse),
    )
)]
pub async fn sse_transaction_events(
    Extension(context): Extension<HandlerContext>,
    headers: HeaderMap,
    Query(req): Query<StreamTransactionEventsRequest>,
) -> HandlerResult<Response> {
    let (after_id, filter) = parse_stream_request(&headers, req)?;

    if let Some(id) = after_id {
        let pruned_through = context
            .read_only_store()
            .get_events_pruned_through_id()
            .await
            .map_err(ErrorResponse::anyhow)?;
        if id < pruned_through {
            return Err(ErrorResponse::gone(format!(
                "Events after id {id} have aged past this indexer's event retention window (see \
                 event_retention_epochs on /info). Resynchronise from current state, then reconnect without after_id \
                 or Last-Event-ID."
            )));
        }
        info!(target: LOG_TARGET, "Client connected to transaction events SSE stream (catch-up from id={})", id);
    } else {
        info!(target: LOG_TARGET, "Client connected to transaction events SSE stream (live)");
    }

    // Subscribe to the broadcast channel BEFORE reading the DB.
    // This ensures no events are missed between the DB read and the live stream.
    let broadcast_rx = context.subscribe_transaction_events();

    type SseStream = Pin<Box<dyn Stream<Item = Result<sse::Event, axum::Error>> + Send>>;

    let event_stream: SseStream = match after_id {
        Some(after_id) => {
            let store = context.read_only_store().clone();
            Box::pin(replay_then_live_stream(store, broadcast_rx, filter, after_id))
        },
        None => Box::pin(live_only_stream(broadcast_rx, filter)),
    };

    let mut response = Sse::new(event_stream).keep_alive(sse::KeepAlive::new()).into_response();
    // `Last-Event-ID` selects where the stream resumes from, so the same URL does not describe the
    // same response.
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("last-event-id"));
    disable_proxy_buffering(response.headers_mut());
    Ok(response)
}

fn parse_stream_request(
    headers: &HeaderMap,
    req: StreamTransactionEventsRequest,
) -> Result<(Option<i64>, EventFilter), ErrorResponse> {
    // Prefer Last-Event-ID header (SSE spec); an empty header carries no cursor and falls back to the query param.
    let header_after_id = match headers.get("Last-Event-ID") {
        Some(value) => {
            let raw = value
                .to_str()
                .map_err(|_| ErrorResponse::bad_request("Invalid Last-Event-ID header: must be valid UTF-8"))?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                let parsed = trimmed.parse::<i64>().map_err(|_| {
                    ErrorResponse::bad_request(format!(
                        "Invalid Last-Event-ID header '{trimmed}': expected a non-negative integer event ID"
                    ))
                })?;
                Some(parsed)
            }
        },
        None => None,
    };

    let after_id = header_after_id.or(req.after_id);
    if after_id.is_some_and(|id| id < 0) {
        return Err(ErrorResponse::bad_request("after_id must be non-negative"));
    }

    let filter = EventFilter {
        topic: req
            .topic
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(Box::from),
        entity_id: None,
        substate_id: req.substate_id,
        template_address: req.template_address,
        resource_address: req.resource_address,
    };

    Ok((after_id, filter))
}

/// Stream that only forwards live broadcast events (no replay).
/// Lagged events are silently skipped (the client has no after_id so there's nothing to replay).
fn live_only_stream(
    broadcast_rx: tokio::sync::broadcast::Receiver<TransactionEvent>,
    filter: EventFilter,
) -> impl Stream<Item = Result<sse::Event, axum::Error>> {
    tokio_stream::wrappers::BroadcastStream::new(broadcast_rx).filter_map(move |res| match res {
        Ok(tx_event) if filter.matches(&tx_event.event) => Some(encode_transaction_event(&tx_event)),
        Ok(_) => None,
        // Lagged: events were dropped from the broadcast buffer, skip and continue
        Err(tokio_stream::wrappers::errors::BroadcastStreamRecvError::Lagged(_)) => {
            warn!(target: LOG_TARGET, "Live-only SSE client lagged, some events were dropped");
            None
        },
    })
}

/// Stream that first replays missed events from the DB, then switches to live.
/// Events are deduplicated during the transition using the event ID.
fn replay_then_live_stream(
    store: ReadOnlyStore<SqliteIndexerStore>,
    broadcast_rx: tokio::sync::broadcast::Receiver<TransactionEvent>,
    filter: EventFilter,
    after_id: i64,
) -> impl Stream<Item = Result<sse::Event, axum::Error>> {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<sse::Event, axum::Error>>(256);

    tokio::spawn(async move {
        // `run_replay_then_live` only observes a closed stream when it sends, and a filter that
        // matches nothing never sends, so the task also waits on `tx.closed()`.
        tokio::select! {
            result = run_replay_then_live(store, broadcast_rx, filter, after_id, REPLAY_LIMITS, &tx) => {
                if let Err(e) = result {
                    warn!(target: LOG_TARGET, "SSE replay-then-live stream error: {}", e);
                }
            },
            () = tx.closed() => {},
        }
        // tx is dropped here, which closes the stream
    });

    tokio_stream::wrappers::ReceiverStream::new(rx)
}

async fn run_replay_then_live(
    store: ReadOnlyStore<SqliteIndexerStore>,
    mut broadcast_rx: tokio::sync::broadcast::Receiver<TransactionEvent>,
    filter: EventFilter,
    after_id: i64,
    limits: ReplayLimits,
    tx: &tokio::sync::mpsc::Sender<Result<sse::Event, axum::Error>>,
) -> Result<(), anyhow::Error> {
    // Phase 1: Replay from DB
    let query = replay_query(&filter, limits.wildcard_scan_limit);
    let mut highest_id = match replay_stored(&store, &query, after_id, limits.page_size, limits.max_pages, tx).await? {
        Replay::CaughtUp(id) => id,
        Replay::LimitReached { cursor, sent_cursor } => {
            if !sent_cursor &&
                cursor > after_id &&
                tx.send(Ok(sse::Event::default().id(cursor.to_string()))).await.is_err()
            {
                return Ok(());
            }
            info!(
                target: LOG_TARGET,
                "SSE replay reached page budget at id={cursor}, ending the stream so the client can resume"
            );
            return Ok(());
        },
        Replay::Disconnected => return Ok(()),
        Replay::Pruned => {
            info!(target: LOG_TARGET, "SSE replay reached pruned events, ending the stream");
            return Ok(());
        },
    };

    debug!(target: LOG_TARGET, "SSE replay complete (highest_id={})", highest_id);

    // Phase 2: Live stream with dedup. Phase 1 only enters this loop once it has caught up to the
    // end of stored events, so any broadcast lag here spans live drops and runs to completion.
    loop {
        match broadcast_rx.recv().await {
            Ok(tx_event) => {
                // Skip events we already replayed
                if tx_event.id <= highest_id {
                    continue;
                }
                // Every received event advances the cursor, matched or not, so a lag catch-up
                // starts at the last event received.
                highest_id = tx_event.id;
                if !filter.matches(&tx_event.event) {
                    continue;
                }

                let sse_event = encode_transaction_event(&tx_event);
                if tx.send(sse_event).await.is_err() {
                    return Ok(());
                }
            },
            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                warn!(target: LOG_TARGET, "SSE broadcast lagged by {} events, catching up from DB (highest_id={})", n, highest_id);
                match replay_stored(&store, &query, highest_id, limits.page_size, u32::MAX, tx).await? {
                    Replay::CaughtUp(caught_up_to) => highest_id = caught_up_to,
                    Replay::LimitReached { cursor, sent_cursor } => {
                        if !sent_cursor &&
                            cursor > highest_id &&
                            tx.send(Ok(sse::Event::default().id(cursor.to_string()))).await.is_err()
                        {
                            return Ok(());
                        }
                        info!(
                            target: LOG_TARGET,
                            "SSE lag catch-up reached page budget at id={cursor}, ending the stream"
                        );
                        return Ok(());
                    },
                    Replay::Disconnected => return Ok(()),
                    Replay::Pruned => {
                        info!(target: LOG_TARGET, "SSE lag catch-up reached pruned events, ending the stream");
                        return Ok(());
                    },
                }
            },
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                return Ok(());
            },
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Replay {
    /// The client has been brought up to the end of stored events at this event id.
    CaughtUp(i64),
    /// The replay reached `max_pages` at `cursor` before `next_cursor` cleared. `sent_cursor` is
    /// true when `cursor` was already delivered on an event frame's `id:` line.
    LimitReached {
        cursor: i64,
        sent_cursor: bool,
    },
    Disconnected,
    /// Retention pruned an event above the client's position before the replay could send it. Ending
    /// the stream makes the client reconnect from its last event id, which is then refused.
    Pruned,
}

/// Sends the stored events matching `query` with id above `after_id`, reading at most
/// `max_pages` pages of `page_size`.
async fn replay_stored(
    store: &ReadOnlyStore<SqliteIndexerStore>,
    query: &EventQuery,
    after_id: i64,
    page_size: u32,
    max_pages: u32,
    tx: &tokio::sync::mpsc::Sender<Result<sse::Event, axum::Error>>,
) -> Result<Replay, anyhow::Error> {
    let mut highest_id = after_id;
    let mut last_sent_id = None;
    for _ in 0..max_pages {
        let Some(page) = store
            .get_unpruned_events_after_id(query.clone(), highest_id, page_size)
            .await?
        else {
            return Ok(Replay::Pruned);
        };

        for stored in &page.events {
            highest_id = stored.id;
            let sse_event = encode_replay_event(stored);
            if tx.send(sse_event).await.is_err() {
                return Ok(Replay::Disconnected);
            }
            last_sent_id = Some(stored.id);
        }

        match page.next_cursor {
            Some(cursor) => highest_id = cursor,
            None => return Ok(Replay::CaughtUp(highest_id)),
        }
    }
    Ok(Replay::LimitReached {
        cursor: highest_id,
        sent_cursor: last_sent_id == Some(highest_id),
    })
}

fn replay_query(filter: &EventFilter, wildcard_scan_limit: u32) -> EventQuery {
    EventQuery {
        topic: filter.topic.as_deref().map(str::to_owned),
        substate_id: filter.substate_id.clone(),
        template_address: filter.template_address,
        resource_address: filter.resource_address,
        wildcard_scan_limit,
    }
}

/// Encode a live TransactionEvent (which already carries its DB id) as an SSE event.
fn encode_transaction_event(event: &TransactionEvent) -> Result<sse::Event, axum::Error> {
    to_sse_event(
        event.id,
        event.event.topic(),
        event.transaction_id,
        event.encoded.clone(),
    )
}

/// Encode a replayed event from the DB as an SSE event.
fn encode_replay_event(stored: &StoredEvent) -> Result<sse::Event, axum::Error> {
    to_sse_event(stored.id, &stored.topic, stored.transaction_id, stored.event.clone())
}

/// The SSE event type is the event topic (e.g. "std.vault.withdraw").
fn to_sse_event(
    id: i64,
    topic: &str,
    transaction_id: TransactionId,
    event: Encoded<Event>,
) -> Result<sse::Event, axum::Error> {
    sse::Event::default()
        .event(topic)
        .id(id.to_string())
        .json_data(StreamedTransactionEvent { transaction_id, event })
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use tari_ootle_common_types::Epoch;
    use tari_template_lib_types::{Metadata, TemplateAddress};
    use tokio::sync::{broadcast, mpsc};

    use super::*;
    use crate::{
        storage_sqlite::insert_test_events,
        store::{IndexerStore, IndexerStoreWriteTransaction},
    };

    fn live_event(id: i64, topic: &str) -> TransactionEvent {
        let event = Event::new(None, TemplateAddress::default(), topic.to_string(), Metadata::new());
        TransactionEvent {
            id,
            transaction_id: TransactionId::default(),
            encoded: Encoded::encode(&event).unwrap(),
            event: Arc::new(event),
        }
    }

    /// The JSON `data` of `event` as a client receives it.
    async fn sent_data(event: sse::Event) -> StreamedTransactionEvent {
        let stream = futures::stream::iter([Ok::<_, std::convert::Infallible>(event)]);
        let body = Sse::new(stream).into_response().into_body();
        let text = String::from_utf8(axum::body::to_bytes(body, usize::MAX).await.unwrap().to_vec()).unwrap();
        let data = text
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap_or_else(|| panic!("no data line in {text:?}"));
        serde_json::from_str(data).unwrap()
    }

    #[tokio::test]
    async fn live_and_replayed_events_are_sent_as_the_same_streamed_event() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("indexer.db");
        let store = ReadOnlyStore::new(SqliteIndexerStore::try_create(db_path.clone()).unwrap());
        insert_test_events(&db_path, &["std.vault.deposit"]);
        let live = live_event(1, "std.vault.deposit");

        let page = store
            .get_unpruned_events_after_id(replay_query(&EventFilter::default(), 10), 0, 10)
            .await
            .unwrap()
            .unwrap();
        let replayed = sent_data(encode_replay_event(&page.events[0]).unwrap()).await;
        let sent_live = sent_data(encode_transaction_event(&live).unwrap()).await;

        assert_eq!(sent_live.transaction_id, live.transaction_id);
        assert_eq!(sent_live.event.decode().unwrap(), *live.event);
        assert_eq!(replayed.transaction_id, live.transaction_id);
        assert_eq!(replayed.event, sent_live.event);
    }

    async fn next_event_id(rx: &mut mpsc::Receiver<Result<sse::Event, axum::Error>>) -> Option<String> {
        let event = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.ok()??;
        // sse::Event renders as text; the `id:` line carries the event's database id.
        let rendered = format!("{:?}", event.unwrap());
        rendered
            .split("id: ")
            .nth(1)
            .map(|rest| rest.chars().take_while(char::is_ascii_digit).collect())
    }

    #[tokio::test]
    async fn a_lag_catch_up_reaches_dropped_events_far_past_the_last_match() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("indexer.db");
        let store = SqliteIndexerStore::try_create(db_path.clone()).unwrap();
        insert_test_events(&db_path, &["rare.hit"]);

        // A replay budget of one 2-row page: any catch-up from the last match (id 1) that keeps it
        // stops long before the dropped event at id 8.
        let limits = ReplayLimits {
            page_size: 2,
            max_pages: 1,
            wildcard_scan_limit: 2,
        };
        let (publisher, broadcast_rx) = broadcast::channel(4);
        let (tx, mut rx) = mpsc::channel(256);
        let filter = EventFilter {
            topic: Some("rare.*".into()),
            ..Default::default()
        };
        tokio::spawn(async move {
            run_replay_then_live(ReadOnlyStore::new(store), broadcast_rx, filter, 0, limits, &tx).await
        });
        assert_eq!(next_event_id(&mut rx).await.as_deref(), Some("1"));

        // Six unmatched live events, each consumed before the next is sent.
        insert_test_events(&db_path, &["common.miss"; 6]);
        for id in 2..=7 {
            publisher.send(live_event(id, "common.miss")).unwrap();
            while !publisher.is_empty() {
                tokio::task::yield_now().await;
            }
        }

        // Sent without yielding, six events overflow the capacity-4 broadcast: 8 and 9 are dropped.
        let burst = [
            "rare.hit",
            "common.miss",
            "common.miss",
            "common.miss",
            "common.miss",
            "common.miss",
        ];
        insert_test_events(&db_path, &burst);
        for (id, topic) in (8..).zip(burst) {
            publisher.send(live_event(id, topic)).unwrap();
        }
        assert_eq!(next_event_id(&mut rx).await.as_deref(), Some("8"));
    }

    #[tokio::test]
    async fn a_replay_from_behind_a_pruned_event_reports_it_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("indexer.db");
        let store = SqliteIndexerStore::try_create(db_path.clone()).unwrap();
        insert_test_events(&db_path, &["a.hit"; 2]);
        store
            .with_write_tx(|tx| tx.prune_events_before_epoch(Epoch(1), 100))
            .await
            .unwrap();
        insert_test_events(&db_path, &["a.hit"]);

        let store = ReadOnlyStore::new(store);
        let query = replay_query(&EventFilter::default(), 10);
        let (tx, _rx) = mpsc::channel(16);
        let replay = |after_id| replay_stored(&store, &query, after_id, 10, 10, &tx);

        assert_eq!(replay(1).await.unwrap(), Replay::Pruned);
        assert_eq!(replay(2).await.unwrap(), Replay::CaughtUp(3));
    }

    #[tokio::test]
    async fn dropping_a_replay_stream_releases_its_subscription_without_a_matching_event() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteIndexerStore::try_create(dir.path().join("indexer.db")).unwrap();
        let (publisher, broadcast_rx) = broadcast::channel(4);
        let filter = EventFilter {
            topic: Some("never.emitted".into()),
            ..Default::default()
        };

        let stream = replay_then_live_stream(ReadOnlyStore::new(store), broadcast_rx, filter, 0);
        drop(stream);
        publisher.send(live_event(1, "common.miss")).unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while publisher.receiver_count() > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the replay task outlived its response stream");
    }

    async fn render_sse_frame(event: sse::Event) -> String {
        let stream = futures::stream::iter([Ok::<_, std::convert::Infallible>(event)]);
        let body = Sse::new(stream).into_response().into_body();
        String::from_utf8(axum::body::to_bytes(body, usize::MAX).await.unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_reconnect_replay_past_the_page_limit_ends_instead_of_skipping_to_live() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("indexer.db");
        let store = SqliteIndexerStore::try_create(db_path.clone()).unwrap();
        insert_test_events(&db_path, &["a.hit"; 3]);

        let limits = ReplayLimits {
            page_size: 2,
            max_pages: 1,
            wildcard_scan_limit: 2,
        };
        let (publisher, broadcast_rx) = broadcast::channel(4);
        let (tx, mut rx) = mpsc::channel(256);
        tokio::spawn(async move {
            run_replay_then_live(
                ReadOnlyStore::new(store),
                broadcast_rx,
                EventFilter::default(),
                0,
                limits,
                &tx,
            )
            .await
        });

        assert_eq!(next_event_id(&mut rx).await.as_deref(), Some("1"));
        assert_eq!(next_event_id(&mut rx).await.as_deref(), Some("2"));

        insert_test_events(&db_path, &["a.hit"]);
        drop(publisher.send(live_event(4, "a.hit")));

        assert_eq!(
            next_event_id(&mut rx).await,
            None,
            "stream must close at the replay limit so reconnect fetches event 3 instead of skipping to live event 4"
        );
    }

    #[tokio::test]
    async fn a_wildcard_replay_hitting_the_page_limit_with_no_matches_advances_cursor_and_ends() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("indexer.db");
        let store = SqliteIndexerStore::try_create(db_path.clone()).unwrap();
        insert_test_events(&db_path, &["common.miss", "common.miss", "common.miss", "rare.hit"]);

        let limits = ReplayLimits {
            page_size: 2,
            max_pages: 1,
            wildcard_scan_limit: 2,
        };
        let (publisher, broadcast_rx) = broadcast::channel(4);
        let (tx, mut rx) = mpsc::channel(256);
        let filter = EventFilter {
            topic: Some("rare.*".into()),
            ..Default::default()
        };
        tokio::spawn(async move {
            run_replay_then_live(ReadOnlyStore::new(store), broadcast_rx, filter, 0, limits, &tx).await
        });

        insert_test_events(&db_path, &["rare.hit"]);
        drop(publisher.send(live_event(5, "rare.hit")));

        let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("stream hung")
            .expect("expected cursor checkpoint frame")
            .unwrap();
        let text = render_sse_frame(first).await;
        assert!(text.contains("id: 2"), "expected cursor id 2, got {text:?}");
        assert!(
            !text.contains("data:"),
            "cursor checkpoint frame must carry no data payload, got {text:?}"
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .expect("stream hung")
                .is_none(),
            "stream must end after the cursor checkpoint rather than skipping stored event 4"
        );
    }

    #[tokio::test]
    async fn a_broadcast_lag_immediately_after_replay_catches_up_beyond_the_reconnect_budget() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("indexer.db");
        let store = SqliteIndexerStore::try_create(db_path.clone()).unwrap();
        insert_test_events(&db_path, &["a.hit"]);

        let limits = ReplayLimits {
            page_size: 2,
            max_pages: 1,
            wildcard_scan_limit: 2,
        };
        let (publisher, broadcast_rx) = broadcast::channel(2);
        let (tx, mut rx) = mpsc::channel(256);
        tokio::spawn(async move {
            run_replay_then_live(
                ReadOnlyStore::new(store),
                broadcast_rx,
                EventFilter::default(),
                0,
                limits,
                &tx,
            )
            .await
        });

        assert_eq!(next_event_id(&mut rx).await.as_deref(), Some("1"));

        insert_test_events(&db_path, &["a.hit"; 6]);
        for id in 2..=7 {
            publisher.send(live_event(id, "a.hit")).unwrap();
        }

        let mut received = Vec::new();
        for _ in 2..=7 {
            received.push(next_event_id(&mut rx).await.expect("missing event"));
        }
        assert_eq!(received, ["2", "3", "4", "5", "6", "7"]);
    }

    #[test]
    fn parse_stream_request_validates_cursors_and_normalizes_blank_topics() {
        let empty_req = || StreamTransactionEventsRequest {
            topic: None,
            substate_id: None,
            template_address: None,
            resource_address: None,
            after_id: None,
        };

        let mut bad_headers = HeaderMap::new();
        bad_headers.insert("Last-Event-ID", HeaderValue::from_static("not-an-integer"));
        let err = parse_stream_request(&bad_headers, empty_req()).unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);

        let mut neg_headers = HeaderMap::new();
        neg_headers.insert("Last-Event-ID", HeaderValue::from_static("-1"));
        let err = parse_stream_request(&neg_headers, empty_req()).unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);

        let mut req_neg = empty_req();
        req_neg.after_id = Some(-5);
        let err = parse_stream_request(&HeaderMap::new(), req_neg).unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);

        let mut blank_header = HeaderMap::new();
        blank_header.insert("Last-Event-ID", HeaderValue::from_static("   "));
        let mut req_with_cursor = empty_req();
        req_with_cursor.after_id = Some(7);
        req_with_cursor.topic = Some("   ".to_string());
        let (after_id, filter) = parse_stream_request(&blank_header, req_with_cursor).unwrap();
        assert_eq!(after_id, Some(7));
        assert!(filter.is_match_all(), "blank topic must normalize to None: {filter:?}");
    }
}
