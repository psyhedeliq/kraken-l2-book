//! The order book: two sorted maps and Kraken's checksum over their best levels.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;

/// Levels per side that go into the checksum, whatever depth was subscribed.
pub const CHECKSUM_LEVELS: usize = 10;

/// One price level.
///
/// Both fields keep the scale the server sent (`0.10000000` stays eight
/// decimals). The checksum is computed over those exact digits, so the values
/// must never pass through a binary float.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Level {
    /// Price of the level.
    #[serde(with = "rust_decimal::serde::arbitrary_precision")]
    pub price: Decimal,
    /// Total quantity resting at that price.
    #[serde(with = "rust_decimal::serde::arbitrary_precision")]
    pub qty: Decimal,
}

/// A level-2 order book for one symbol, limited to a fixed depth per side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderBook {
    depth: usize,
    bids: BTreeMap<Decimal, Decimal>,
    asks: BTreeMap<Decimal, Decimal>,
}

impl OrderBook {
    /// Creates an empty book that keeps at most `depth` levels per side.
    pub fn new(depth: usize) -> Self {
        Self {
            depth,
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
        }
    }

    /// Replaces the whole book with a snapshot.
    pub fn apply_snapshot(&mut self, bids: &[Level], asks: &[Level]) {
        self.bids.clear();
        self.asks.clear();
        self.apply_update(bids, asks);
    }

    /// Applies one update message: every level first, then the depth limit.
    ///
    /// A level with a quantity of zero is removed. Levels pushed out of the
    /// subscribed depth are dropped here because the server does not send a
    /// removal for them.
    pub fn apply_update(&mut self, bids: &[Level], asks: &[Level]) {
        apply_side(&mut self.bids, bids);
        apply_side(&mut self.asks, asks);
        while self.bids.len() > self.depth {
            self.bids.pop_first();
        }
        while self.asks.len() > self.depth {
            self.asks.pop_last();
        }
    }

    /// Bids from the best (highest) price down.
    pub fn bids(&self) -> impl Iterator<Item = Level> + '_ {
        self.bids.iter().rev().map(level)
    }

    /// Asks from the best (lowest) price up.
    pub fn asks(&self) -> impl Iterator<Item = Level> + '_ {
        self.asks.iter().map(level)
    }

    /// The highest bid, if any.
    pub fn best_bid(&self) -> Option<Level> {
        self.bids().next()
    }

    /// The lowest ask, if any.
    pub fn best_ask(&self) -> Option<Level> {
        self.asks().next()
    }

    /// Best ask minus best bid.
    pub fn spread(&self) -> Option<Decimal> {
        Some(self.best_ask()?.price - self.best_bid()?.price)
    }

    /// The midpoint between best bid and best ask.
    pub fn mid(&self) -> Option<Decimal> {
        let sum = self.best_ask()?.price + self.best_bid()?.price;
        Some((sum / Decimal::TWO).normalize())
    }

    /// True when the best bid is at or above the best ask.
    pub fn is_crossed(&self) -> bool {
        match (self.best_bid(), self.best_ask()) {
            (Some(bid), Some(ask)) => bid.price >= ask.price,
            _ => false,
        }
    }

    /// Kraken's book checksum: CRC32 over the best ten asks, then the best ten bids.
    ///
    /// Each level contributes its price digits followed by its quantity
    /// digits, where "digits" means the number as the server wrote it, without
    /// the decimal point and without leading zeros.
    pub fn checksum(&self) -> u32 {
        let asks = self.asks().take(CHECKSUM_LEVELS);
        let bids = self.bids().take(CHECKSUM_LEVELS);

        let mut input = String::new();
        for level in asks.chain(bids) {
            push_digits(&mut input, level.price);
            push_digits(&mut input, level.qty);
        }
        crc32fast::hash(input.as_bytes())
    }
}

fn level((price, qty): (&Decimal, &Decimal)) -> Level {
    Level {
        price: *price,
        qty: *qty,
    }
}

fn apply_side(side: &mut BTreeMap<Decimal, Decimal>, levels: &[Level]) {
    for level in levels {
        // Remove first: an insert over an equal key would keep the old key and
        // with it the old scale, and the checksum needs the latest digits.
        side.remove(&level.price);
        if !level.qty.is_zero() {
            side.insert(level.price, level.qty);
        }
    }
}

/// Appends the digits of `value` without the decimal point or leading zeros.
/// That is exactly the decimal's mantissa: `0.00100000` is 100000 at scale 8.
fn push_digits(out: &mut String, value: Decimal) {
    out.push_str(&value.mantissa().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lv(price: &str, qty: &str) -> Level {
        Level {
            price: price.parse().expect("valid price"),
            qty: qty.parse().expect("valid qty"),
        }
    }

    #[test]
    fn digits_drop_the_point_and_leading_zeros_but_keep_trailing_zeros() {
        let mut out = String::new();
        push_digits(&mut out, "45285.2".parse().expect("decimal"));
        push_digits(&mut out, "0.00100000".parse().expect("decimal"));
        assert_eq!(out, "452852100000");
    }

    #[test]
    fn zero_quantity_removes_the_level() {
        let mut book = OrderBook::new(10);
        book.apply_snapshot(&[lv("100", "1")], &[lv("101", "1"), lv("102", "2")]);
        book.apply_update(&[], &[lv("101", "0.00000000")]);
        assert_eq!(book.best_ask(), Some(lv("102", "2")));
    }

    #[test]
    fn an_update_replaces_the_quantity_and_the_digits_of_a_level() {
        let mut book = OrderBook::new(10);
        book.apply_snapshot(&[lv("100.0", "1.00")], &[]);
        book.apply_update(&[lv("100.00", "2.50")], &[]);
        let best = book.best_bid().expect("one bid");
        assert_eq!(best.price.to_string(), "100.00");
        assert_eq!(best.qty.to_string(), "2.50");
        assert_eq!(book.bids().count(), 1);
    }

    #[test]
    fn levels_beyond_the_depth_are_dropped_from_the_far_end() {
        let mut book = OrderBook::new(2);
        book.apply_snapshot(
            &[lv("99", "1"), lv("98", "1")],
            &[lv("101", "1"), lv("102", "1")],
        );
        book.apply_update(&[lv("99.5", "1")], &[lv("100.5", "1")]);
        let bids: Vec<_> = book.bids().map(|l| l.price.to_string()).collect();
        let asks: Vec<_> = book.asks().map(|l| l.price.to_string()).collect();
        assert_eq!(bids, ["99.5", "99"]);
        assert_eq!(asks, ["100.5", "101"]);
    }

    #[test]
    fn the_checksum_covers_only_the_best_ten_levels_per_side() {
        let levels = |from: u32, count: u32| -> Vec<Level> {
            (from..from + count)
                .map(|p| lv(&p.to_string(), "1.5"))
                .collect()
        };
        let mut deep = OrderBook::new(25);
        deep.apply_snapshot(&levels(100, 12), &levels(200, 12));

        // Bids are best at the top of the range, asks at the bottom.
        let mut top_ten = OrderBook::new(10);
        top_ten.apply_snapshot(&levels(102, 10), &levels(200, 10));

        assert_eq!(deep.bids().count(), 12);
        assert_eq!(deep.checksum(), top_ten.checksum());
    }

    #[test]
    fn spread_mid_and_crossed() {
        let mut book = OrderBook::new(10);
        assert_eq!(book.spread(), None);
        book.apply_snapshot(&[lv("100", "1")], &[lv("101", "1")]);
        assert_eq!(book.spread(), Some("1".parse().expect("decimal")));
        assert_eq!(book.mid(), Some("100.5".parse().expect("decimal")));
        assert!(!book.is_crossed());
        book.apply_update(&[lv("101", "1")], &[]);
        assert!(book.is_crossed());
    }
}
