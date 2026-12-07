//! Prints the raw text frames of the `book` channel, one per line.
//!
//! This is how `tests/fixtures/btc-usd.jsonl` was made:
//!
//! ```text
//! cargo run --example record -- BTC/USD 400 > tests/fixtures/btc-usd.jsonl
//! ```

use futures_util::{SinkExt, StreamExt};
use kraken_l2_book::feed::KRAKEN_WS_URL;
use kraken_l2_book::wire::subscribe_request;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as Frame;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let symbol = args.next().unwrap_or_else(|| "BTC/USD".to_owned());
    let frames: usize = args.next().map(|n| n.parse()).transpose()?.unwrap_or(400);

    let (mut socket, _) = connect_async(KRAKEN_WS_URL).await?;
    socket
        .send(Frame::text(subscribe_request(&[symbol], 10)))
        .await?;

    let mut printed = 0;
    while printed < frames {
        let Some(frame) = socket.next().await else {
            break;
        };
        if let Frame::Text(text) = frame? {
            println!("{}", text.as_str());
            printed += 1;
        }
    }
    Ok(())
}
