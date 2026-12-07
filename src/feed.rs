//! The live feed: connect, subscribe, apply every message, verify every
//! checksum, and start again from a fresh snapshot when anything goes wrong.

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_util::sync::CancellationToken;

use crate::backoff::Backoff;
use crate::book::OrderBook;
use crate::wire::{self, BookData, Message};

/// Kraken's public WebSocket v2 endpoint. The `book` channel needs no authentication.
pub const KRAKEN_WS_URL: &str = "wss://ws.kraken.com/v2";

/// A session that lasted this long was healthy, so the reconnect wait starts
/// over. A session that fails sooner keeps escalating it.
const STABLE_AFTER: Duration = Duration::from_secs(60);

/// What to subscribe to and how patient to be.
#[derive(Debug, Clone)]
pub struct FeedConfig {
    /// WebSocket endpoint to connect to.
    pub url: String,
    /// Pairs to subscribe to, for example `BTC/USD`.
    pub symbols: Vec<String>,
    /// Levels per side to subscribe to; one of [`wire::VALID_DEPTHS`].
    pub depth: usize,
    /// Reconnect when nothing arrives for this long.
    pub idle_timeout: Duration,
    /// Wait before the first reconnect attempt; doubles after each failure.
    pub reconnect_initial: Duration,
    /// Upper limit for the wait between reconnect attempts.
    pub reconnect_max: Duration,
}

impl FeedConfig {
    /// A configuration for the public endpoint with default timings.
    pub fn new(symbols: Vec<String>, depth: usize) -> Self {
        Self {
            url: KRAKEN_WS_URL.to_owned(),
            symbols,
            depth,
            idle_timeout: Duration::from_secs(30),
            reconnect_initial: Duration::from_secs(1),
            reconnect_max: Duration::from_secs(30),
        }
    }
}

/// Counters for one run of the feed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedStats {
    /// Snapshot messages applied.
    pub snapshots: u64,
    /// Update messages applied.
    pub updates: u64,
    /// Messages whose checksum matched the local book.
    pub checksums_verified: u64,
    /// Messages whose checksum did not match.
    pub checksum_mismatches: u64,
    /// Sessions that ended and were followed by a new connection attempt.
    pub reconnects: u64,
}

/// The books and counters, published after every message.
#[derive(Debug, Clone, Default)]
pub struct FeedState {
    /// The verified book of each subscribed symbol; empty between sessions.
    pub books: BTreeMap<String, OrderBook>,
    /// Counters since the feed started.
    pub stats: FeedStats,
    /// Why the last session ended, if one has.
    pub last_error: Option<String>,
}

/// Why a session ended.
#[derive(Debug, thiserror::Error)]
pub enum FeedError {
    /// The connection failed or broke.
    #[error("websocket: {0}")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    /// A message could not be decoded.
    #[error(transparent)]
    Wire(#[from] wire::WireError),
    /// The local book differs from the server's.
    #[error("{symbol}: checksum mismatch, server {expected}, local {actual}")]
    ChecksumMismatch {
        /// The symbol whose book is wrong.
        symbol: String,
        /// The checksum the server sent.
        expected: u32,
        /// The checksum of the local book.
        actual: u32,
    },
    /// An update arrived for a symbol that has no snapshot yet.
    #[error("{0}: update received before a snapshot")]
    UpdateBeforeSnapshot(String),
    /// The server went quiet for longer than the idle timeout.
    #[error("no message for {0:?}")]
    Idle(Duration),
    /// The handshake did not finish in time.
    #[error("could not connect within {0:?}")]
    ConnectTimeout(Duration),
    /// The server ended the stream.
    #[error("connection closed by the server")]
    Closed,
    /// The server refused the subscription; carries its reason. Not retried.
    #[error("subscription rejected: {0}")]
    Rejected(String),
}

/// Runs the feed until `cancel` fires.
///
/// Every failure except a rejected subscription leads to a reconnect with a
/// doubling wait. A rejected subscription is returned, because retrying an
/// unknown symbol cannot succeed.
pub async fn run(
    config: FeedConfig,
    state: watch::Sender<FeedState>,
    cancel: CancellationToken,
) -> Result<(), FeedError> {
    let mut backoff = Backoff::new(config.reconnect_initial, config.reconnect_max);

    loop {
        let started = Instant::now();
        let ended = tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            ended = session(&config, &state) => ended,
        };
        let error = match ended {
            Err(FeedError::Rejected(reason)) => return Err(FeedError::Rejected(reason)),
            Err(error) => error,
            Ok(()) => FeedError::Closed,
        };
        if started.elapsed() >= STABLE_AFTER {
            backoff.reset();
        }

        state.send_modify(|s| {
            s.books.clear();
            s.stats.reconnects += 1;
            s.last_error = Some(error.to_string());
        });

        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = sleep(backoff.next_delay()) => {}
        }
    }
}

/// One connection: handshake, subscribe, then apply frames until the server
/// closes the stream (`Ok`) or something goes wrong (`Err`).
async fn session(config: &FeedConfig, state: &watch::Sender<FeedState>) -> Result<(), FeedError> {
    let (mut socket, _) = timeout(config.idle_timeout, connect_async(config.url.as_str()))
        .await
        .map_err(|_| FeedError::ConnectTimeout(config.idle_timeout))??;

    let request = wire::subscribe_request(&config.symbols, config.depth);
    socket.send(Frame::text(request)).await?;

    loop {
        let next = timeout(config.idle_timeout, socket.next())
            .await
            .map_err(|_| FeedError::Idle(config.idle_timeout))?;
        match next {
            Some(Ok(Frame::Text(text))) => {
                let mut applied = Ok(());
                state.send_modify(|s| {
                    applied = apply_frame(s, text.as_str(), config.depth);
                    // Readers must never see a book that failed verification.
                    if applied.is_err() {
                        s.books.clear();
                    }
                });
                applied?;
            }
            Some(Ok(Frame::Close(_))) | None => return Ok(()),
            // Pings are answered by the library; nothing else carries data.
            Some(Ok(_)) => {}
            Some(Err(error)) => return Err(error.into()),
        }
    }
}

fn apply(
    state: &mut FeedState,
    data: &BookData,
    is_snapshot: bool,
    depth: usize,
) -> Result<(), FeedError> {
    let book = if is_snapshot {
        let book = state
            .books
            .entry(data.symbol.clone())
            .or_insert_with(|| OrderBook::new(depth));
        book.apply_snapshot(&data.bids, &data.asks);
        state.stats.snapshots += 1;
        book
    } else {
        let book = state
            .books
            .get_mut(&data.symbol)
            .ok_or_else(|| FeedError::UpdateBeforeSnapshot(data.symbol.clone()))?;
        book.apply_update(&data.bids, &data.asks);
        state.stats.updates += 1;
        book
    };

    let actual = book.checksum();
    if actual != data.checksum {
        state.stats.checksum_mismatches += 1;
        return Err(FeedError::ChecksumMismatch {
            symbol: data.symbol.clone(),
            expected: data.checksum,
            actual,
        });
    }
    state.stats.checksums_verified += 1;
    Ok(())
}

/// Applies one raw text frame to `state`: decode, update the book, verify the checksum.
///
/// This is the whole of the feed's logic without the network, so recorded
/// frames can be replayed through it in tests.
pub fn apply_frame(state: &mut FeedState, text: &str, depth: usize) -> Result<(), FeedError> {
    let (books, is_snapshot) = match wire::parse(text)? {
        Message::Snapshot(books) => (books, true),
        Message::Update(books) => (books, false),
        Message::Rejected(reason) => return Err(FeedError::Rejected(reason)),
        Message::Subscribed | Message::Other => return Ok(()),
    };
    books
        .iter()
        .try_for_each(|data| apply(state, data, is_snapshot, depth))
}
