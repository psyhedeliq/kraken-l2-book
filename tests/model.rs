//! Property test: after any sequence of updates the book equals a naive
//! model that keeps unsorted lists and sorts them on every read.

use kraken_l2_book::{Level, OrderBook};
use proptest::prelude::*;
use rust_decimal::Decimal;

const DEPTH: usize = 5;

/// A small price grid and small quantities, so updates often hit existing
/// levels, remove them (quantity zero) and push others out of the depth.
fn level() -> impl Strategy<Value = Level> {
    (1u32..40, 0u32..4).prop_map(|(price, qty)| Level {
        price: Decimal::new(i64::from(price), 1),
        qty: Decimal::new(i64::from(qty), 2),
    })
}

fn update() -> impl Strategy<Value = (Vec<Level>, Vec<Level>)> {
    (
        prop::collection::vec(level(), 0..6),
        prop::collection::vec(level(), 0..6),
    )
}

#[derive(Default)]
struct Model {
    bids: Vec<Level>,
    asks: Vec<Level>,
}

impl Model {
    fn apply(&mut self, bids: &[Level], asks: &[Level]) {
        Self::apply_side(&mut self.bids, bids);
        Self::apply_side(&mut self.asks, asks);
        self.bids.sort_by(|a, b| b.price.cmp(&a.price));
        self.asks.sort_by(|a, b| a.price.cmp(&b.price));
        self.bids.truncate(DEPTH);
        self.asks.truncate(DEPTH);
    }

    fn apply_side(side: &mut Vec<Level>, levels: &[Level]) {
        for level in levels {
            side.retain(|existing| existing.price != level.price);
            if !level.qty.is_zero() {
                side.push(*level);
            }
        }
    }
}

proptest! {
    #[test]
    fn the_book_matches_the_naive_model(updates in prop::collection::vec(update(), 1..40)) {
        let mut book = OrderBook::new(DEPTH);
        let mut model = Model::default();

        for (bids, asks) in &updates {
            book.apply_update(bids, asks);
            model.apply(bids, asks);

            prop_assert_eq!(book.bids().collect::<Vec<_>>(), model.bids.clone());
            prop_assert_eq!(book.asks().collect::<Vec<_>>(), model.asks.clone());
        }
    }
}
