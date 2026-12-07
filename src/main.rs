//! Terminal view of one or more live Kraken order books.

use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use kraken_l2_book::feed::{self, FeedConfig, FeedState};
use kraken_l2_book::wire::VALID_DEPTHS;
use tokio::sync::watch;
use tokio::time::{Instant, interval, sleep_until};
use tokio_util::sync::CancellationToken;

/// Keep a local Kraken order book in sync and verify it against the exchange's checksum.
#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Symbols to follow, for example BTC/USD ETH/USD
    #[arg(default_value = "BTC/USD")]
    symbols: Vec<String>,

    /// Levels per side to subscribe to: 10, 25, 100, 500 or 1000
    #[arg(long, default_value_t = 10, value_parser = parse_depth)]
    depth: usize,

    /// Levels per side to print
    #[arg(long, default_value_t = 10)]
    rows: usize,

    /// Stop after this many seconds (default: run until Ctrl-C)
    #[arg(long)]
    duration: Option<u64>,

    /// WebSocket endpoint
    #[arg(long, default_value = feed::KRAKEN_WS_URL)]
    url: String,
}

fn parse_depth(text: &str) -> Result<usize, String> {
    match text.parse() {
        Ok(depth) if VALID_DEPTHS.contains(&depth) => Ok(depth),
        _ => Err(format!("must be one of {VALID_DEPTHS:?}")),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    let config = FeedConfig {
        url: args.url,
        ..FeedConfig::new(args.symbols, args.depth)
    };

    let (state_tx, state_rx) = watch::channel(FeedState::default());
    let cancel = CancellationToken::new();
    let mut feed = tokio::spawn(feed::run(config, state_tx, cancel.clone()));

    // A full-screen table when a person is watching, one line per tick otherwise.
    let live = std::io::stdout().is_terminal();
    let mut tick = interval(Duration::from_millis(if live { 500 } else { 5000 }));
    let deadline = args
        .duration
        .map(|s| Instant::now() + Duration::from_secs(s));

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    let outcome = loop {
        tokio::select! {
            _ = tick.tick() => {
                let state = state_rx.borrow().clone();
                let text = if live {
                    format!("\x1b[2J\x1b[H{}", table(&state, args.rows))
                } else {
                    format!("{}\n", summary(&state))
                };
                // A closed pipe (`| head`) is a normal way to stop, not an error.
                if print(&text).is_err() {
                    break Ok(());
                }
            }
            _ = &mut ctrl_c => break Ok(()),
            _ = wait_for(deadline) => break Ok(()),
            finished = &mut feed => break match finished {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(join_error) => Err(join_error.to_string()),
            },
        }
    };
    cancel.cancel();

    let _ = print(&format!("\n{}\n", summary(&state_rx.borrow())));
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn print(text: &str) -> std::io::Result<()> {
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

async fn wait_for(deadline: Option<Instant>) {
    match deadline {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn summary(state: &FeedState) -> String {
    let s = &state.stats;
    let mut line = format!(
        "snapshots {}  updates {}  checksums verified {}  mismatches {}  reconnects {}",
        s.snapshots, s.updates, s.checksums_verified, s.checksum_mismatches, s.reconnects
    );
    if let Some(error) = &state.last_error {
        line.push_str(&format!("  last error: {error}"));
    }
    line
}

fn table(state: &FeedState, rows: usize) -> String {
    let mut out = String::new();
    for (symbol, book) in &state.books {
        let spread = book.spread().map(|d| d.to_string()).unwrap_or_default();
        let mid = book.mid().map(|d| d.to_string()).unwrap_or_default();
        out.push_str(&format!("{symbol}   mid {mid}   spread {spread}\n"));
        out.push_str(&format!(
            "{:>16} {:>14} | {:<14} {:<16}\n",
            "bid qty", "bid", "ask", "ask qty"
        ));

        let mut bids = book.bids();
        let mut asks = book.asks();
        for _ in 0..rows {
            let (bid, ask) = (bids.next(), asks.next());
            if bid.is_none() && ask.is_none() {
                break;
            }
            let cell = |value: Option<rust_decimal::Decimal>| {
                value.map(|d| d.to_string()).unwrap_or_default()
            };
            out.push_str(&format!(
                "{:>16} {:>14} | {:<14} {:<16}\n",
                cell(bid.map(|l| l.qty)),
                cell(bid.map(|l| l.price)),
                cell(ask.map(|l| l.price)),
                cell(ask.map(|l| l.qty)),
            ));
        }
        out.push('\n');
    }
    out.push_str(&summary(state));
    out.push('\n');
    out
}
