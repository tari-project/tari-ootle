//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use axum::{
    Extension,
    response::{IntoResponse, Response, Sse, sse},
};
use log::{info, warn};
use tari_indexer_client::event::IndexerEvent;
use tokio_stream::StreamExt;

use crate::rest_api::{context::HandlerContext, handlers::HandlerResult, streaming::disable_proxy_buffering};

const LOG_TARGET: &str = "tari::indexer::rest_api::handlers::events";

#[utoipa::path(get, path = "/events", description = "SSE events")]
pub async fn sse_events(Extension(context): Extension<HandlerContext>) -> HandlerResult<Response> {
    info!(target: LOG_TARGET, "Client connected to SSE event stream");
    let event_stream = indexer_event_stream(context.subscribe_events());

    let mut response = Sse::new(event_stream).keep_alive(sse::KeepAlive::new()).into_response();
    disable_proxy_buffering(response.headers_mut());
    Ok(response)
}

fn indexer_event_stream(
    broadcast_rx: tokio::sync::broadcast::Receiver<IndexerEvent>,
) -> impl futures::Stream<Item = Result<sse::Event, axum::Error>> {
    tokio_stream::wrappers::BroadcastStream::new(broadcast_rx).filter_map(|res| match res {
        Ok(event) => Some(encode_event(&event)),
        Err(tokio_stream::wrappers::errors::BroadcastStreamRecvError::Lagged(skipped)) => {
            warn!(target: LOG_TARGET, "SSE /events client lagged, {skipped} event(s) were dropped");
            None
        },
    })
}

fn encode_event(event: &IndexerEvent) -> Result<sse::Event, axum::Error> {
    let encoded = sse::Event::default().event(event.as_event_name());
    match event {
        IndexerEvent::NewEpoch(event) => encoded.json_data(event),
        IndexerEvent::TransactionFinalized(event) => encoded.json_data(event),
    }
}

#[cfg(test)]
mod tests {
    use tari_indexer_client::event::NewEpochEvent;
    use tari_ootle_common_types::Epoch;
    use tokio::sync::broadcast;

    use super::*;

    #[tokio::test]
    async fn lagged_indexer_events_stream_skips_dropped_events_and_continues() {
        let (tx, rx) = broadcast::channel(2);
        let stream = indexer_event_stream(rx);
        for epoch in 1..=4 {
            tx.send(IndexerEvent::NewEpoch(NewEpochEvent { epoch: Epoch(epoch) }))
                .unwrap();
        }
        drop(tx);

        let body = Sse::new(stream).into_response().into_body();
        let text = String::from_utf8(axum::body::to_bytes(body, usize::MAX).await.unwrap().to_vec()).unwrap();
        let data_lines = text
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|data| serde_json::from_str::<NewEpochEvent>(data).unwrap().epoch)
            .collect::<Vec<_>>();
        assert_eq!(data_lines, [Epoch(3), Epoch(4)]);
    }
}
