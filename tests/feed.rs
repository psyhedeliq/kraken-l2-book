//! The live loop against a local WebSocket server that plays Kraken's part.

#![allow(
    clippy::expect_used,
    reason = "the server helper is test code outside a #[test] function"
)]

mod common;

use std::time::Duration;

use common::DOCS_SNAPSHOT;
use futures_util::{SinkExt, StreamExt};
use kraken_l2_book::feed::{self, FeedConfig, FeedError, FeedState};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_util::sync::CancellationToken;

/// Starts a server that answers the n-th connection's subscribe request with
/// `replies[n]` and then keeps that connection open. Returns its address.
async fn serve(replies: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = format!("ws://{}", listener.local_addr().expect("address"));

    tokio::spawn(async move {
        for reply in replies {
            let (stream, _) = listener.accept().await.expect("accept");
            tokio::spawn(async move {
                let mut socket = accept_async(stream).await.expect("handshake");
                let _subscribe = socket.next().await;
                socket.send(Frame::text(reply)).await.expect("send");
                while socket.next().await.is_some() {}
            });
        }
    });
    address
}

fn config(url: String) -> FeedConfig {
    FeedConfig {
        url,
        reconnect_initial: Duration::from_millis(10),
        ..FeedConfig::new(vec!["BTC/USD".to_owned()], 10)
    }
}

#[tokio::test]
async fn a_bad_checksum_is_never_shown_and_the_feed_recovers() {
    let bad = DOCS_SNAPSHOT.replace("3310070434", "1");
    let url = serve(vec![bad, DOCS_SNAPSHOT.to_owned()]).await;

    let (state_tx, mut state_rx) = watch::channel(FeedState::default());
    let cancel = CancellationToken::new();
    let feed = tokio::spawn(feed::run(config(url), state_tx, cancel.clone()));

    // Every published state is inspected: a book may appear only once verified.
    let verified = timeout(Duration::from_secs(5), async {
        loop {
            state_rx.changed().await.expect("the feed is running");
            let state = state_rx.borrow_and_update().clone();
            if state.stats.checksums_verified == 0 {
                assert!(state.books.is_empty(), "an unverified book was published");
            } else {
                return state;
            }
        }
    })
    .await
    .expect("the feed recovers within five seconds");

    assert_eq!(verified.stats.checksum_mismatches, 1);
    assert_eq!(verified.stats.reconnects, 1);
    assert_eq!(verified.books["BTC/USD"].checksum(), 3310070434);

    cancel.cancel();
    let stopped = feed.await.expect("the feed task does not panic");
    assert!(stopped.is_ok(), "cancelling is a clean stop");
}

#[tokio::test]
async fn a_rejected_subscription_stops_the_feed() {
    let rejection =
        r#"{"error":"Currency pair not supported NOPE/USD","method":"subscribe","success":false}"#;
    let url = serve(vec![rejection.to_owned()]).await;

    let (state_tx, _state_rx) = watch::channel(FeedState::default());
    let outcome = timeout(
        Duration::from_secs(5),
        feed::run(config(url), state_tx, CancellationToken::new()),
    )
    .await
    .expect("the feed returns instead of retrying");

    assert!(
        matches!(&outcome, Err(FeedError::Rejected(reason)) if reason.contains("NOPE/USD")),
        "expected a rejection, got {outcome:?}"
    );
}
