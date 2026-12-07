//! The worked example from Kraken's "Book checksum (WebSocket v2)" guide:
//! <https://docs.kraken.com/api/docs/guides/spot-ws-book-v2>

mod common;

use common::DOCS_SNAPSHOT as SNAPSHOT;
use kraken_l2_book::feed::{FeedState, apply_frame};

#[test]
fn the_guides_snapshot_produces_the_guides_checksum() {
    let mut state = FeedState::default();

    apply_frame(&mut state, SNAPSHOT, 10).expect("the snapshot verifies");

    assert_eq!(state.books["BTC/USD"].checksum(), 3310070434);
    assert_eq!(state.stats.checksums_verified, 1);
}

#[test]
fn a_wrong_checksum_is_reported_not_ignored() {
    let tampered = SNAPSHOT.replace("3310070434", "1");
    let mut state = FeedState::default();

    let error = apply_frame(&mut state, &tampered, 10).expect_err("the checksum differs");

    assert_eq!(
        error.to_string(),
        "BTC/USD: checksum mismatch, server 1, local 3310070434"
    );
    assert_eq!(state.stats.checksum_mismatches, 1);
}

#[test]
fn an_update_without_a_snapshot_is_an_error() {
    let update = SNAPSHOT.replace(r#""type": "snapshot""#, r#""type": "update""#);
    let mut state = FeedState::default();

    let error = apply_frame(&mut state, &update, 10).expect_err("no snapshot yet");

    assert_eq!(
        error.to_string(),
        "BTC/USD: update received before a snapshot"
    );
}
