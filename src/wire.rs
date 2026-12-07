//! JSON messages of Kraken's WebSocket v2 `book` channel.

use serde::Deserialize;
use serde_json::json;
use serde_json::value::RawValue;

use crate::book::Level;

/// Depth values the `book` channel accepts.
pub const VALID_DEPTHS: [usize; 5] = [10, 25, 100, 500, 1000];

/// The JSON text that subscribes to the `book` channel for `symbols` at `depth` levels per side.
pub fn subscribe_request(symbols: &[String], depth: usize) -> String {
    json!({
        "method": "subscribe",
        "params": { "channel": "book", "symbol": symbols, "depth": depth },
    })
    .to_string()
}

/// The book of one symbol as carried by a snapshot or an update.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BookData {
    /// The pair this book belongs to.
    pub symbol: String,
    /// Bid levels: all of them in a snapshot, the changed ones in an update.
    #[serde(default)]
    pub bids: Vec<Level>,
    /// Ask levels: all of them in a snapshot, the changed ones in an update.
    #[serde(default)]
    pub asks: Vec<Level>,
    /// CRC32 of the server's book after this message.
    pub checksum: u32,
}

/// A message received from the server, reduced to what the feed acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Full book; replaces local state.
    Snapshot(Vec<BookData>),
    /// Changed levels since the previous message.
    Update(Vec<BookData>),
    /// The server accepted a subscription.
    Subscribed,
    /// The server refused a request; carries its error text.
    Rejected(String),
    /// Heartbeats, status messages and anything else this client ignores.
    Other,
}

/// A message that could not be decoded.
#[derive(Debug, thiserror::Error)]
#[error("cannot decode message: {source}")]
pub struct WireError {
    #[from]
    source: serde_json::Error,
}

// Decoded in two steps on purpose: numbers keep their exact digits only while
// serde_json reads them straight into a typed field, so the envelope leaves
// `data` as raw text and the levels are parsed from that text directly.
#[derive(Deserialize)]
struct Envelope<'a> {
    channel: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    method: Option<String>,
    success: Option<bool>,
    error: Option<String>,
    #[serde(borrow)]
    data: Option<&'a RawValue>,
}

/// Decodes one text frame.
pub fn parse(text: &str) -> Result<Message, WireError> {
    let envelope: Envelope<'_> = serde_json::from_str(text)?;

    if envelope.method.is_some() {
        return Ok(match (envelope.success, envelope.error) {
            (Some(false), error) => {
                Message::Rejected(error.unwrap_or_else(|| "request failed".to_owned()))
            }
            _ => Message::Subscribed,
        });
    }

    let (Some("book"), Some(data)) = (envelope.channel.as_deref(), envelope.data) else {
        return Ok(Message::Other);
    };
    let books: Vec<BookData> = serde_json::from_str(data.get())?;
    Ok(match envelope.kind.as_deref() {
        Some("snapshot") => Message::Snapshot(books),
        Some("update") => Message::Update(books),
        _ => Message::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribe_request_matches_the_documented_shape() {
        let request = subscribe_request(&["BTC/USD".to_owned()], 25);
        let sent: serde_json::Value = serde_json::from_str(&request).expect("json");
        let documented = json!({
            "method": "subscribe",
            "params": { "channel": "book", "symbol": ["BTC/USD"], "depth": 25 },
        });
        assert_eq!(sent, documented);
    }

    #[test]
    fn an_update_keeps_the_digits_the_server_wrote() {
        let text = r#"{"channel":"book","type":"update","data":[{"symbol":"BTC/USD",
            "bids":[{"price":45283.50,"qty":0.10000000}],"asks":[],
            "checksum":123,"timestamp":"2026-12-07T10:00:00.000000Z"}]}"#;
        let Message::Update(books) = parse(text).expect("parses") else {
            panic!("expected an update");
        };
        assert_eq!(books[0].symbol, "BTC/USD");
        assert_eq!(books[0].checksum, 123);
        assert_eq!(books[0].bids[0].price.to_string(), "45283.50");
        assert_eq!(books[0].bids[0].qty.to_string(), "0.10000000");
    }

    #[test]
    fn acknowledgements_and_rejections() {
        let ok = r#"{"method":"subscribe","result":{"channel":"book","depth":10,"snapshot":true,"symbol":"BTC/USD"},"success":true,"time_in":"t","time_out":"t"}"#;
        assert_eq!(parse(ok).expect("parses"), Message::Subscribed);

        let bad = r#"{"error":"Currency pair not supported NOPE/USD","method":"subscribe","success":false,"symbol":"NOPE/USD","time_in":"t","time_out":"t"}"#;
        assert_eq!(
            parse(bad).expect("parses"),
            Message::Rejected("Currency pair not supported NOPE/USD".to_owned())
        );
    }

    #[test]
    fn heartbeats_and_status_are_ignored() {
        assert_eq!(
            parse(r#"{"channel":"heartbeat"}"#).expect("parses"),
            Message::Other
        );
        let status = r#"{"channel":"status","type":"update","data":[{"api_version":"v2","system":"online"}]}"#;
        assert_eq!(parse(status).expect("parses"), Message::Other);
    }

    #[test]
    fn malformed_json_is_an_error() {
        assert!(parse("{not json").is_err());
    }
}
