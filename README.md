# kraken-l2-book

A local level-2 order book in Rust, kept in sync with Kraken's public WebSocket v2 feed and checked against Kraken's own CRC32 checksum on every single update.

```text
BTC/USD   mid 47717.95   spread 0.1
         bid qty            bid | ask            ask qty
      0.70242971        47717.9 | 47718.0        0.38421458
      0.00006000        47715.7 | 47718.4        0.31991097
      0.01583018        47714.2 | 47718.5        0.31093640
      0.00006000        47713.3 | 47718.6        0.47007391
      0.00020000        47711.8 | 47719.1        0.01540758

snapshots 1  updates 259  checksums verified 260  mismatches 0  reconnects 0
```

Unofficial and not affiliated with Kraken. It reads public market data only: no account, no API key, no orders. For real applications use Kraken's official [kraken-api-sdk](https://github.com/krakenfx/kraken-api-sdk), which maintains a verified book for you. This project is a small from-scratch implementation of that one idea, written to understand the protocol properly and to be read in one sitting.

## Run it

```sh
cargo run --release -- BTC/USD ETH/USD
```

| Option | Meaning |
|---|---|
| `SYMBOLS...` | Pairs to follow. Default `BTC/USD`. |
| `--depth N` | Levels per side to subscribe to: 10, 25, 100, 500 or 1000. Default 10. |
| `--rows N` | Levels per side to print. Default 10. |
| `--duration S` | Stop after `S` seconds. Default: until Ctrl-C. |
| `--url URL` | WebSocket endpoint. Default `wss://ws.kraken.com/v2`. |

In a terminal it draws the table above twice a second. Piped to a file it prints one line of counters every five seconds instead.

## Why the checksum matters

An order book built from a stream of small updates is only correct if no update was lost and every one was applied exactly as the exchange intended. Kraken sends a CRC32 checksum of its own book with every message, so a client can prove its copy is identical instead of hoping so.

The rule, from Kraken's [book checksum guide](https://docs.kraken.com/api/docs/guides/spot-ws-book-v2):

1. Take the best ten asks (lowest price first), then the best ten bids (highest price first).
2. For each level write the price, then the quantity, exactly as the server sent them, with the decimal point removed and leading zeros stripped. `45285.2` and `0.00100000` become `452852` and `100000`.
3. Concatenate everything and take the CRC32.

The trailing zeros are part of the input, which is why a price or quantity must never pass through a binary float: `0.10000000` read as an `f64` comes back as `0.1` and the checksum fails. Here the numbers go from the JSON text straight into a decimal type that keeps their scale.

## How it is built

Three layers, from pure to effectful:

| Module | Job | I/O |
|---|---|---|
| [`book`](src/book.rs) | The order book: two sorted maps, the depth limit, the checksum | none |
| [`wire`](src/wire.rs) | The JSON messages of the `book` channel | none |
| [`feed`](src/feed.rs) | Connect, subscribe, apply, verify, reconnect | network |

[`main.rs`](src/main.rs) is only the terminal view.

Design decisions:

- **`BTreeMap` per side.** Levels stay sorted by price, the best bid and ask are at the ends, and dropping levels beyond the subscribed depth is a pop from the far end. At a depth of ten a sorted `Vec` would do equally well; the map keeps the code obvious at every depth.
- **Decimals, never floats.** `rust_decimal` with `serde_json`'s arbitrary precision keeps the digits the server wrote. The message is decoded in two steps (envelope first, levels from the raw `data` text) so that no number is ever buffered through a float on the way.
- **A mismatch means start again.** When a checksum differs, the local book is wrong and there is no way to repair it from later updates. The feed discards it in the same step that detects the mismatch, so a reader never sees a book that failed verification, then drops the connection and takes a fresh snapshot.
- **One reconnect path for every failure.** Network error, silence for thirty seconds, server close, checksum mismatch: all end the session and go through the same doubling wait (one second up to thirty), which starts over after a session that stayed up for a minute. Only a rejected subscription stops the program, because retrying an unknown symbol cannot succeed.
- **A slow reader cannot stall the feed.** State is published through a `tokio::sync::watch` channel: the feed overwrites the latest value and the terminal reads it when it is ready. Nothing queues up.
- **The feed's logic is testable without a network.** `feed::apply_frame` takes one raw text frame and does everything the live loop does, so recorded frames can be replayed in tests.
- **No panics outside tests.** `unwrap`, `expect` and `panic!` are denied by lint in non-test code, `unsafe` is forbidden, and every public item must carry a doc comment (`cargo doc --open` renders them).

## Tests

```sh
cargo test
```

- **Kraken's worked example** ([`tests/docs_example.rs`](tests/docs_example.rs)): the snapshot from the checksum guide must produce the guide's value, `3310070434`.
- **Replay of recorded live frames** ([`tests/replay.rs`](tests/replay.rs)): 393 real `book` messages, each verified against the checksum it arrived with. A second test loses one update and expects the very next checksum to fail.
- **The live loop against a local server** ([`tests/feed.rs`](tests/feed.rs)): a fake server sends a snapshot with a wrong checksum, then a correct one on the next connection. The feed must reconnect, recover, and never publish the bad book. Another case checks that a rejected subscription stops the feed instead of retrying.
- **Property test** ([`tests/model.rs`](tests/model.rs)): after any random sequence of updates the book equals a naive model that sorts plain lists on every read.
- **Unit tests** beside the code for the digit formatting, level removal, the depth limit, the ten-level checksum window at larger depths, message decoding and the reconnect wait.

The fixture was recorded with `cargo run --example record -- BTC/USD 400`.

## Verified against the live feed

A 30-minute run of the release build on 2026-12-07 (22:18 to 22:48 UTC), following `BTC/USD`, `ETH/USD` and `SOL/USD` at depth 10:

| Messages applied | Checksums verified | Mismatches | Reconnects |
|---|---|---|---|
| 454,722 | 454,722 | 0 | 0 |

That is about 250 messages a second, each one compared against the checksum Kraken sent with it. A separate one-minute run at depth 25 verified 23,727 with no mismatch.

## Development

The compiler version is pinned in `rust-toolchain.toml`. With [just](https://github.com/casey/just) installed, `just ready` runs every gate that CI runs: format check, Clippy with warnings as errors, tests, and the docs build.

## What it does not do

- No order placement, no private channels, no REST.
- No jitter on the reconnect wait. This is a single client; a fleet of them should add it.
- No per-symbol recovery: a mismatch on one symbol reconnects all of them. Simple, and rare in practice.

## License

MIT
