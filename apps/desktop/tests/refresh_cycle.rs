//! A quote refresh cycle, exercised through the same types the app composes:
//! a `MarketData` provider, `QuoteBook` and `FeedHealth`.
//!
//! The GPUI task that drives the loop lives in `app-ui`; these tests pin the
//! semantics it depends on, so a change to the book or the health rules cannot
//! quietly turn "one symbol failed" into "the whole refresh failed".

use futures_lite::future::block_on;
use panban_core::mock::MockMarketData;
use panban_core::{FeedHealth, FeedStatus, MarketData, QuoteBook};
use panban_watchlist::{Market, Symbol};

fn symbols() -> Vec<Symbol> {
    vec![
        Symbol::new("600519", Market::Shanghai),
        Symbol::new("000001", Market::Shenzhen),
    ]
}

#[test]
fn a_successful_refresh_moves_the_feed_to_live() {
    let mock = MockMarketData::new();
    let symbols = symbols();
    let mut book = QuoteBook::default();
    let mut health = FeedHealth {
        market_open: true,
        ..Default::default()
    };

    let quotes = block_on(mock.quotes(&symbols)).expect("mock quotes");
    assert_eq!(quotes.len(), 2);
    book.apply(quotes);
    health.record_success(1_000);

    assert_eq!(book.len(), 2);
    assert_eq!(health.status(1_200, 3_000), FeedStatus::Live);
    assert!(book.get(&symbols[0]).is_some_and(|quote| quote.has_price()));
}

#[test]
fn a_partial_refresh_keeps_the_symbols_it_did_not_return() {
    let mock = MockMarketData::new();
    let symbols = symbols();
    let mut book = QuoteBook::default();
    book.apply(block_on(mock.quotes(&symbols)).expect("first refresh"));

    let kept = book.get(&symbols[1]).map(|quote| quote.last);
    // Only the first symbol answered this tick, exactly what the Eastmoney
    // batch fallback now produces when one row is missing.
    book.apply(block_on(mock.quotes(&symbols[..1])).expect("partial refresh"));

    assert_eq!(book.len(), 2, "the missing symbol keeps its last quote");
    assert_eq!(book.get(&symbols[1]).map(|quote| quote.last), kept);
}

#[test]
fn repeated_failures_report_offline_and_recover_on_the_next_success() {
    let mut health = FeedHealth {
        market_open: true,
        ..Default::default()
    };
    health.record_success(1_000);
    assert_eq!(health.status(1_200, 3_000), FeedStatus::Live);

    for _ in 0..2 {
        health.record_failure();
    }
    assert_eq!(
        health.status(20_000, 3_000),
        FeedStatus::Stale,
        "a stale age shows before the failure count trips"
    );
    health.record_failure();
    assert_eq!(health.status(20_000, 3_000), FeedStatus::Offline);

    health.record_success(20_500);
    assert_eq!(health.status(20_800, 3_000), FeedStatus::Live);
}

#[test]
fn a_closed_market_reports_closed_rather_than_stale() {
    let health = FeedHealth {
        market_open: false,
        last_success_ms: Some(0),
        consecutive_failures: 0,
    };
    assert_eq!(health.status(9_999_999, 3_000), FeedStatus::Closed);
}
