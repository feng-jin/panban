//! Application state and market-data orchestration.
//!
//! This crate is UI-free: it defines the quote model, the trading-session
//! clock, feed-health rules and the `MarketData` contract that providers and
//! the mock implement.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_watchlist::{Board, Symbol};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod clock;
pub mod mock;

/// A boxed future returned by [`MarketData`] methods.
pub type MarketFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, MarketError>> + Send + 'a>>;

pub const DEFAULT_REFRESH_SECS: u64 = 3;
pub const MIN_REFRESH_SECS: u64 = 1;
pub const MAX_REFRESH_SECS: u64 = 60;

/// Whether this process was explicitly started with `PANBAN_MOCK=1`.
/// Mock mode is a property of the daemon process, so a client inherits it only
/// when it starts the daemon itself; an already running daemon decides.
pub fn mock_mode_requested() -> bool {
    std::env::var("PANBAN_MOCK").is_ok_and(|value| value != "0")
}

pub fn clamp_refresh_secs(seconds: u64) -> u64 {
    seconds.clamp(MIN_REFRESH_SECS, MAX_REFRESH_SECS)
}

const MAX_BACKOFF_SECS: u64 = 300;

pub fn backoff_interval(chosen: Duration, failures: u32) -> Duration {
    let factor = match failures {
        0..=1 => 1,
        2..=3 => 3,
        _ => 10,
    };
    (chosen * factor).min(Duration::from_secs(MAX_BACKOFF_SECS))
}

#[derive(Debug, Error)]
pub enum MarketError {
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("行情接口返回 {0}")]
    Http(u16),
    #[error("行情数据无法解析：{0}")]
    Decode(String),
    #[error("该股票暂无行情数据")]
    Empty,
    #[error("请求过于频繁，请稍后再试")]
    RateLimited,
    #[error("行情服务不可用：{0}")]
    Unavailable(String),
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderCapabilities {
    pub adjustments: &'static [Adjustment],
}

const ALL_ADJUSTMENTS: &[Adjustment] =
    &[Adjustment::None, Adjustment::Forward, Adjustment::Backward];

/// A market-data provider. Implementations live outside `core` (Eastmoney,
/// mock) so the UI and business rules never see a transport.
pub trait MarketData: Send + Sync {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            adjustments: ALL_ADJUSTMENTS,
        }
    }

    fn search<'a>(&'a self, query: &'a str) -> MarketFuture<'a, Vec<SearchHit>>;
    fn quotes<'a>(&'a self, symbols: &'a [Symbol]) -> MarketFuture<'a, Vec<Quote>>;
    fn intraday<'a>(&'a self, symbol: &'a Symbol) -> MarketFuture<'a, IntradayData>;
    fn kline<'a>(
        &'a self,
        symbol: &'a Symbol,
        limit: usize,
        adjustment: Adjustment,
    ) -> MarketFuture<'a, KlineData>;
}

/// Where quotes come from. Selected in settings and persisted; the transport
/// itself lives outside this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSource {
    Eastmoney,
    #[default]
    Sina,
}

impl DataSource {
    pub const ALL: [DataSource; 2] = [DataSource::Eastmoney, DataSource::Sina];

    pub fn id(self) -> &'static str {
        match self {
            DataSource::Eastmoney => "eastmoney",
            DataSource::Sina => "sina",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DataSource::Eastmoney => "东方财富",
            DataSource::Sina => "新浪财经",
        }
    }

    /// Caveat shown under the selector; the two sources are not equivalent.
    pub fn note(self) -> &'static str {
        match self {
            DataSource::Eastmoney => "前复权日 K · 成交额 · 批量行情",
            DataSource::Sina => "不复权 · 日 K 无成交额",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "eastmoney" => Some(DataSource::Eastmoney),
            "sina" => Some(DataSource::Sina),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub symbol: Symbol,
    pub name: String,
    pub board: Option<Board>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Flat,
}

/// Direction of an arbitrary change (absolute amount or percentage).
pub fn direction_for(change: f64) -> Direction {
    if !change.is_finite() || change.abs() < 1e-9 {
        Direction::Flat
    } else if change > 0.0 {
        Direction::Up
    } else {
        Direction::Down
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub symbol: Symbol,
    pub name: String,
    pub last: f64,
    pub prev_close: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    /// Lots (手).
    pub volume: f64,
    /// Yuan.
    pub amount: f64,
    pub turnover: Option<f64>,
    /// When the provider observed this quote (Unix ms), or the local receipt
    /// time when the provider exposes no observation clock.
    pub updated_at: i64,
}

impl Quote {
    /// During continuous trading a provider observation more than 30 seconds
    /// behind its fetch is stale. Closing prices deliberately survive overnight.
    pub fn delayed_at(&self, fetched_at: i64) -> bool {
        clock::is_market_open(fetched_at) && fetched_at.saturating_sub(self.updated_at) > 30_000
    }

    pub fn change(&self) -> f64 {
        self.last - self.prev_close
    }

    pub fn change_pct(&self) -> f64 {
        if self.prev_close <= 0.0 {
            0.0
        } else {
            (self.last - self.prev_close) / self.prev_close * 100.0
        }
    }

    pub fn direction(&self) -> Direction {
        // A suspended or pre-open quote shows "--", not a red -100% row.
        if !self.has_price() {
            return Direction::Flat;
        }
        // The exchange's own rounding is 0.01 yuan; below that it reads flat.
        let change = self.change();
        if change.abs() < 0.005 {
            Direction::Flat
        } else if change > 0.0 {
            Direction::Up
        } else {
            Direction::Down
        }
    }

    /// A quote that carries no trade yet (suspended, pre-open) shows `--`.
    pub fn has_price(&self) -> bool {
        self.last > 0.0
    }
}

/// Health of the quote feed, shown in the floating window and settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedStatus {
    /// Refreshing on schedule.
    Live,
    /// One refresh late.
    Delayed,
    /// Several refreshes missed.
    Stale,
    /// Repeated failures: the last data stays visible with a warning.
    Offline,
    /// Market is closed; the data is the closing snapshot.
    Closed,
}

impl FeedStatus {
    pub fn label(self) -> &'static str {
        match self {
            FeedStatus::Live => "行情正常",
            FeedStatus::Delayed => "行情延迟",
            FeedStatus::Stale => "数据陈旧",
            FeedStatus::Offline => "已断开",
            FeedStatus::Closed => "休市",
        }
    }
}

/// Rolling health of the quote poll loop.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct FeedHealth {
    pub last_success_ms: Option<i64>,
    pub consecutive_failures: u32,
    pub market_open: bool,
}

impl FeedHealth {
    pub fn record_success(&mut self, now_ms: i64) {
        self.last_success_ms = Some(now_ms);
        self.consecutive_failures = 0;
    }

    pub fn record_failure(&mut self) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
    }

    /// `interval_ms` is the current poll interval (it widens when the window
    /// is hidden, so the thresholds scale with it).
    pub fn status(&self, now_ms: i64, interval_ms: i64) -> FeedStatus {
        if self.consecutive_failures >= 3 {
            return FeedStatus::Offline;
        }
        if !self.market_open && self.consecutive_failures == 0 {
            return FeedStatus::Closed;
        }
        let Some(last) = self.last_success_ms else {
            return FeedStatus::Delayed;
        };
        let age = now_ms.saturating_sub(last);
        if age > interval_ms.saturating_mul(5) {
            FeedStatus::Stale
        } else if age > interval_ms.saturating_mul(3) / 2 {
            FeedStatus::Delayed
        } else {
            FeedStatus::Live
        }
    }
}

/// Quotes keyed by symbol, in watchlist order when rendered by the UI.
#[derive(Debug, Clone, Default)]
pub struct QuoteBook {
    quotes: HashMap<Symbol, Quote>,
}

impl QuoteBook {
    pub fn get(&self, symbol: &Symbol) -> Option<&Quote> {
        self.quotes.get(symbol)
    }

    pub fn len(&self) -> usize {
        self.quotes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.quotes.is_empty()
    }

    /// Merges a refresh. Quotes that the feed did not return keep their last
    /// known values, and an older observation cannot replace a newer one.
    pub fn apply(&mut self, quotes: impl IntoIterator<Item = Quote>) -> usize {
        let mut updated = 0;
        for quote in quotes {
            if self
                .quotes
                .get(&quote.symbol)
                .is_some_and(|current| current.updated_at > quote.updated_at)
            {
                continue;
            }
            self.quotes.insert(quote.symbol.clone(), quote);
            updated += 1;
        }
        updated
    }

    pub fn remove(&mut self, symbol: &Symbol) -> Option<Quote> {
        self.quotes.remove(symbol)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Quote> {
        self.quotes.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;

    fn quote(code: &str, last: f64, prev: f64, updated_at: i64) -> Quote {
        Quote {
            symbol: Symbol::new(
                code,
                Market::infer_from_code(code).unwrap_or(Market::Shanghai),
            ),
            name: "测试".into(),
            last,
            prev_close: prev,
            open: prev,
            high: last.max(prev),
            low: last.min(prev),
            volume: 1.0,
            amount: 1.0,
            turnover: None,
            updated_at,
        }
    }

    #[test]
    fn a_quote_without_a_trade_has_no_direction() {
        let mut suspended = quote("600519", 0.0, 10.0, 0);
        suspended.last = 0.0;
        assert!(!suspended.has_price());
        assert_eq!(suspended.direction(), Direction::Flat);
    }

    #[test]
    fn direction_uses_a_cent_rounding_deadband() {
        let up = quote("600519", 10.05, 10.0, 0);
        assert_eq!(up.direction(), Direction::Up);
        let flat = quote("600519", 10.001, 10.0, 0);
        assert_eq!(flat.direction(), Direction::Flat);
        let down = quote("600519", 9.99, 10.0, 0);
        assert_eq!(down.direction(), Direction::Down);
        assert!((down.change_pct() - -0.1).abs() < 1e-9);
    }

    #[test]
    fn data_source_ids_round_trip() {
        for source in DataSource::ALL {
            assert_eq!(DataSource::parse(source.id()), Some(source));
        }
        assert_eq!(DataSource::parse("nope"), None);
        assert_eq!(DataSource::default(), DataSource::Sina);
    }

    #[test]
    fn repeated_failures_back_off_and_are_capped() {
        let chosen = Duration::from_secs(3);
        assert_eq!(backoff_interval(chosen, 0), chosen);
        assert_eq!(backoff_interval(chosen, 1), chosen);
        assert_eq!(backoff_interval(chosen, 2), Duration::from_secs(9));
        assert_eq!(backoff_interval(chosen, 5), Duration::from_secs(30));
        assert_eq!(
            backoff_interval(Duration::from_secs(60), 9),
            Duration::from_secs(300)
        );
    }

    #[test]
    fn feed_status_transitions() {
        let interval = 3_000;
        let mut health = FeedHealth {
            market_open: true,
            ..Default::default()
        };
        assert_eq!(health.status(0, interval), FeedStatus::Delayed);

        health.record_success(100_000);
        assert_eq!(health.status(101_000, interval), FeedStatus::Live);
        assert_eq!(health.status(105_000, interval), FeedStatus::Delayed);
        assert_eq!(health.status(120_000, interval), FeedStatus::Stale);

        for _ in 0..3 {
            health.record_failure();
        }
        assert_eq!(health.status(120_000, interval), FeedStatus::Offline);

        health.record_success(120_000);
        assert_eq!(health.consecutive_failures, 0);

        let closed = FeedHealth {
            market_open: false,
            last_success_ms: Some(0),
            consecutive_failures: 0,
        };
        assert_eq!(closed.status(999_999, interval), FeedStatus::Closed);
    }

    #[test]
    fn quote_book_keeps_last_known_values_on_partial_refresh() {
        let mut book = QuoteBook::default();
        book.apply([
            quote("600519", 10.0, 9.0, 1),
            quote("300750", 20.0, 21.0, 1),
        ]);
        assert_eq!(book.len(), 2);

        book.apply([quote("600519", 10.5, 9.0, 2)]);
        assert_eq!(
            book.get(&Symbol::new("600519", Market::Shanghai))
                .unwrap()
                .last,
            10.5
        );
        assert_eq!(
            book.get(&Symbol::new("300750", Market::Shenzhen))
                .unwrap()
                .last,
            20.0
        );

        book.remove(&Symbol::new("600519", Market::Shanghai));
        assert_eq!(book.len(), 1);
    }

    #[test]
    fn older_quotes_do_not_replace_newer_values() {
        let mut book = QuoteBook::default();
        book.apply([quote("600519", 11.0, 9.0, 2)]);
        assert_eq!(book.apply([quote("600519", 10.0, 9.0, 1)]), 0);
        assert_eq!(
            book.get(&Symbol::new("600519", Market::Shanghai))
                .unwrap()
                .last,
            11.0
        );
    }
}
