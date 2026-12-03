//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    pin::Pin,
    sync::Weak,
    task::{Context, Poll},
    time::Duration,
};

use futures::{Stream, StreamExt};
use tari_indexer_client::{
    error::IndexerRestClientError,
    rest_api_client::IndexerRestApiClient,
    sse,
    sse::SseStreamError,
};
use tokio::{sync::watch, time};
use tracing::{debug, error, trace};

#[derive(Debug, Clone)]
pub(crate) struct Paused {
    watch: watch::Sender<bool>,
}

impl Paused {
    /// Sets the paused state.
    /// Returns `true` if the state was changed, `false` if it was already set to the given value.
    pub(crate) fn set_paused(&self, paused: bool) -> bool {
        self.watch.send_if_modified(|v| {
            let prev_paused = *v;
            *v = paused;
            prev_paused != paused
        })
    }

    pub(crate) fn waiter(&self) -> PauseWaiter {
        PauseWaiter {
            rx: self.watch.subscribe(),
        }
    }
}

impl Default for Paused {
    fn default() -> Self {
        let (tx, _rx) = watch::channel(true);
        Self { watch: tx }
    }
}

pub(crate) struct PauseWaiter {
    rx: watch::Receiver<bool>,
}

impl PauseWaiter {
    /// Whether the stream is paused. Marks the state seen, so that only a later change wakes a wait.
    fn is_paused(&mut self) -> bool {
        *self.rx.borrow_and_update()
    }

    /// Waits until the paused state is changed to `true`.
    ///
    /// Returns `true` if the method actually waited for the paused state to become paused,
    /// or `false` if it was already paused when called.
    pub(crate) async fn wait_paused(&mut self) -> bool {
        if self.is_paused() {
            return false;
        }

        loop {
            if self.rx.changed().await.is_err() {
                return true;
            }
            if self.is_paused() {
                break;
            }
        }
        true
    }

    /// Waits until the paused state is changed to `false`.
    ///
    /// Returns `true` if the method actually waited for the paused state to become unpaused,
    /// or `false` if it was already unpaused when called.
    pub(crate) async fn wait_unpaused(&mut self) -> bool {
        if !self.is_paused() {
            return false;
        }

        loop {
            if self.rx.changed().await.is_err() {
                return true;
            }
            if !self.is_paused() {
                break;
            }
        }
        true
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EventStreamError {
    #[error("Indexer REST client has been dropped")]
    ClientDropped,
    #[error("Indexer REST client error: {0}")]
    IndexerClientError(#[from] IndexerRestClientError),
    #[error("SSE stream error: {0}")]
    StreamError(#[from] SseStreamError),
}

pub struct EventStream {
    client: Weak<IndexerRestApiClient>,
    span: tracing::Span,
    paused: PauseWaiter,
}

impl EventStream {
    pub fn new(client: Weak<IndexerRestApiClient>, paused: PauseWaiter) -> Self {
        let span = tracing::debug_span!("EventStream");
        Self { client, span, paused }
    }

    pub fn into_stream(self) -> impl Stream<Item = Result<sse::Event, EventStreamError>> {
        let Self {
            client,
            span,
            mut paused,
        } = self;
        let stream = async_stream::stream! {
            loop {
                if paused.wait_unpaused().await {
                    debug!("event stream unpaused");
                }

                let (mut endpoint_changes, connected) = {
                    let Some(client) = client.upgrade() else {
                        error!("Indexer REST client has been dropped");
                        yield Err(EventStreamError::ClientDropped);
                        return;
                    };
                    // Subscribed per connection attempt so that a switch made while paused or retrying, which this
                    // connection already reads, is not reported again once it is open.
                    let mut endpoint_changes = client.subscribe_endpoint_changes();
                    let connected = tokio::select! {
                        result = client.sse_events() => Some(result.map_err(EventStreamError::IndexerClientError)),
                        new_endpoint = endpoint_changes.changed() => {
                            debug!(
                                %new_endpoint,
                                "indexer endpoint changed while connecting, reconnecting event stream"
                            );
                            None
                        },
                    };
                    (endpoint_changes, connected)
                };
                let Some(connected) = connected else {
                    continue;
                };
                let mut events = match connected {
                    Ok(stream) => stream,
                    Err(err) => {
                        error!(%err, "failed to start event stream. Sleeping before retrying");
                        yield Err(err);
                        tokio::select! {
                            _ = time::sleep(Duration::from_secs(5)) => {},
                            new_endpoint = endpoint_changes.changed() => {
                                debug!(%new_endpoint, "indexer endpoint changed, retrying event stream now");
                            },
                        }
                        continue;
                    },
                };

                loop {
                    tokio::select! {
                        _ = paused.wait_paused() => {
                            debug!("event stream paused");
                            break;
                        },
                        new_endpoint = endpoint_changes.changed() => {
                            debug!(%new_endpoint, "indexer endpoint changed, reconnecting event stream");
                            break;
                        },
                        event = events.next() =>  {
                            match event {
                                Some(Ok(evt)) => {
                                    trace!(?evt, "received event");
                                    yield Ok(evt);
                                },
                                Some(Err(err)) => {
                                    error!(%err, "error receiving event");
                                    yield Err(EventStreamError::StreamError(err));
                                    break;
                                },
                                None => {
                                    debug!("event stream closed by the indexer, reconnecting");
                                    time::sleep(Duration::from_secs(1)).await;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        };
        InstrumentedStream {
            span,
            inner: Box::pin(stream),
        }
    }
}

/// Enters `span` only for the duration of each `poll_next` call so the thread-local span stack is
/// never left entered across `.await` or `yield` suspension points.
struct InstrumentedStream<S> {
    span: tracing::Span,
    inner: Pin<Box<S>>,
}

impl<S: Stream> Stream for InstrumentedStream<S> {
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        this.span.in_scope(|| this.inner.as_mut().poll_next(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures::{StreamExt, pin_mut};
    use tari_indexer_client::rest_api_client::IndexerRestApiClient;

    use super::*;
    use crate::provider::test_sse_server::spawn_sse_server;

    async fn next_event_type(
        stream: &mut (impl Stream<Item = Result<sse::Event, EventStreamError>> + Unpin),
    ) -> String {
        let event = time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("no event arrived")
            .expect("stream ended")
            .expect("stream errored");
        event.event_type
    }

    #[tokio::test]
    async fn an_unpause_before_the_first_wait_does_not_count_as_a_pause() {
        let paused = Paused::default();
        let mut waiter = paused.waiter();
        paused.set_paused(false);

        assert!(!waiter.wait_unpaused().await);
        assert!(
            time::timeout(Duration::from_millis(100), waiter.wait_paused())
                .await
                .is_err(),
            "the waiter saw a pause while unpaused"
        );
        paused.set_paused(true);
        time::timeout(Duration::from_millis(100), waiter.wait_paused())
            .await
            .expect("the waiter missed the pause");
    }

    #[tokio::test]
    async fn the_stream_follows_the_client_to_a_new_endpoint() {
        let (url_a, _) = spawn_sse_server(Some("FromA")).await;
        let (url_b, _) = spawn_sse_server(Some("FromB")).await;
        let client = Arc::new(IndexerRestApiClient::connect(url_a).unwrap());
        let paused = Paused::default();
        paused.set_paused(false);

        let stream = EventStream::new(Arc::downgrade(&client), paused.waiter()).into_stream();
        pin_mut!(stream);
        assert_eq!(next_event_type(&mut stream).await, "FromA");

        client.set_endpoint(url_b).unwrap();
        assert_eq!(next_event_type(&mut stream).await, "FromB");
    }

    #[tokio::test]
    async fn a_switch_during_the_retry_wait_connects_to_the_new_endpoint_once() {
        let unreachable = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            format!("http://{}/", listener.local_addr().unwrap())
        };
        let (url_b, mut connected_b) = spawn_sse_server(Some("FromB")).await;
        let client = Arc::new(IndexerRestApiClient::connect(unreachable).unwrap());
        let paused = Paused::default();
        paused.set_paused(false);

        let stream = EventStream::new(Arc::downgrade(&client), paused.waiter()).into_stream();
        pin_mut!(stream);
        let connect_err = time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("connect did not fail")
            .expect("stream ended");
        assert!(connect_err.is_err());

        client.set_endpoint(url_b).unwrap();
        // Well inside the 5s retry wait, so only an interrupted wait gets here in time.
        let event = time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("the retry wait was not interrupted")
            .expect("stream ended")
            .expect("stream errored");
        assert_eq!(event.event_type, "FromB");

        let waiting = stream.next();
        pin_mut!(waiting);
        tokio::select! {
            _ = &mut waiting => panic!("stream yielded unexpectedly"),
            _ = time::sleep(Duration::from_millis(300)) => {},
        }
        connected_b.recv().await.unwrap();
        assert!(
            connected_b.try_recv().is_err(),
            "connected to the new endpoint more than once"
        );
    }

    #[tokio::test]
    async fn the_stream_does_not_keep_the_client_alive_while_paused() {
        let (url_a, _) = spawn_sse_server(Some("FromA")).await;
        let client = Arc::new(IndexerRestApiClient::connect(url_a).unwrap());
        let paused = Paused::default();

        let stream = EventStream::new(Arc::downgrade(&client), paused.waiter()).into_stream();
        pin_mut!(stream);

        // Poll once while paused, as TransactionWatcher::run does on startup.
        assert!(
            time::timeout(Duration::from_millis(50), stream.next()).await.is_err(),
            "paused stream should not yield"
        );
        assert_eq!(Arc::strong_count(&client), 1);

        drop(client);
        paused.set_paused(false);

        let item = time::timeout(Duration::from_secs(1), stream.next())
            .await
            .expect("stream did not wake on unpause")
            .expect("stream ended without ClientDropped error");
        assert!(matches!(item, Err(EventStreamError::ClientDropped)));
        assert!(stream.next().await.is_none());
    }

    #[test]
    fn polling_a_paused_stream_does_not_leak_entered_span() {
        use std::{
            sync::atomic::{AtomicIsize, AtomicUsize, Ordering},
            task::Waker,
        };

        struct CountingSubscriber {
            active_depth: Arc<AtomicIsize>,
            entered_count: Arc<AtomicUsize>,
        }

        impl tracing::Subscriber for CountingSubscriber {
            fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
                true
            }

            fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }

            fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

            fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

            fn event(&self, _event: &tracing::Event<'_>) {}

            fn enter(&self, _span: &tracing::span::Id) {
                self.active_depth.fetch_add(1, Ordering::SeqCst);
                self.entered_count.fetch_add(1, Ordering::SeqCst);
            }

            fn exit(&self, _span: &tracing::span::Id) {
                self.active_depth.fetch_sub(1, Ordering::SeqCst);
            }
        }

        let active_depth = Arc::new(AtomicIsize::new(0));
        let entered_count = Arc::new(AtomicUsize::new(0));
        let subscriber = CountingSubscriber {
            active_depth: Arc::clone(&active_depth),
            entered_count: Arc::clone(&entered_count),
        };

        tracing::subscriber::with_default(subscriber, || {
            let paused = Paused::default();
            let stream = EventStream::new(Weak::new(), paused.waiter()).into_stream();
            pin_mut!(stream);

            let mut cx = Context::from_waker(Waker::noop());
            assert!(stream.as_mut().poll_next(&mut cx).is_pending());
            assert!(
                entered_count.load(Ordering::SeqCst) >= 1,
                "EventStream span was never entered during poll"
            );
            assert_eq!(
                active_depth.load(Ordering::SeqCst),
                0,
                "EventStream span remained entered across Poll::Pending"
            );
        });
    }
}
