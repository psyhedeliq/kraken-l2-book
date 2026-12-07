//! Replays frames recorded from the live feed (`examples/record.rs`) and
//! checks every one of them against the checksum Kraken sent with it.

use kraken_l2_book::feed::{FeedError, FeedState, apply_frame};

const FRAMES: &str = include_str!("fixtures/btc-usd.jsonl");

#[test]
fn every_recorded_frame_verifies() {
    let mut state = FeedState::default();

    for (number, frame) in FRAMES.lines().enumerate() {
        apply_frame(&mut state, frame, 10)
            .unwrap_or_else(|error| panic!("frame {}: {error}", number + 1));
    }

    assert_eq!(state.stats.snapshots, 1);
    assert_eq!(state.stats.updates, 392);
    assert_eq!(state.stats.checksums_verified, 393);
    assert!(!state.books["BTC/USD"].is_crossed());
}

#[test]
fn a_lost_update_is_caught_by_the_next_checksum() {
    let mut state = FeedState::default();
    let mut frames = FRAMES
        .lines()
        .filter(|frame| frame.starts_with(r#"{"channel":"book""#));

    let snapshot = frames.next().expect("the recording has a snapshot");
    apply_frame(&mut state, snapshot, 10).expect("the snapshot verifies");
    assert_eq!(state.stats.checksums_verified, 1);

    let _lost = frames.next().expect("the recording has updates");
    let next = frames.next().expect("the recording has more updates");

    let outcome = apply_frame(&mut state, next, 10);

    assert!(
        matches!(outcome, Err(FeedError::ChecksumMismatch { .. })),
        "expected a checksum mismatch, got {outcome:?}"
    );
}
