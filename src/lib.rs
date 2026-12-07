//! A local level-2 order book kept in sync with Kraken's public WebSocket v2
//! `book` channel and verified against Kraken's CRC32 checksum.
//!
//! The crate has three layers, from pure to effectful:
//!
//! - [`book`]: the order book and its checksum. Synchronous, no I/O.
//! - [`wire`]: the JSON messages of the `book` channel.
//! - [`feed`]: the Tokio task that connects, subscribes, applies messages,
//!   verifies every checksum and reconnects when something goes wrong.
//!
//! This is an unofficial project and is not affiliated with Kraken.

mod backoff;
pub mod book;
pub mod feed;
pub mod wire;

pub use book::{Level, OrderBook};
pub use feed::{FeedConfig, FeedError, FeedState, FeedStats};
