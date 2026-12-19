//! Sina Finance public quote provider.
//!
//! Two endpoints, both unofficial:
//!
//! * `hq.sinajs.cn/list=sh600519,...` — snapshot quotes, GB18030-encoded JS
//!   text, requires a `Referer`. One request covers the whole watchlist.
//! * `quotes.sina.cn/.../CN_MarketDataService.getKLineData` — JSON bars for
//!   minutes (`scale=1`), daily (`240`), weekly (`1680`) and monthly (`7200`).
//!   It has **no** adjustment parameter: values are unadjusted.
//!
//! The daily series stops at the previous close, so `kline::kline` folds in the
//! session in progress from the snapshot feed of this same provider. A chart
//! only ever shows the configured source's own data.
//!
//! Units differ from Eastmoney: Sina reports volume in shares, so this crate
//! converts to lots (手) to keep PanBan's models consistent, and daily bars
//! carry no amount at all.

pub mod client;
pub mod errors;
pub mod intraday;
pub mod kline;
pub mod quote;
pub mod search;

pub use client::SinaClient;
pub use errors::SinaError;
use tracing::debug;

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::{MarketData, MarketError, MarketFuture, Quote, SearchHit};
use panban_watchlist::{Market, Symbol};

/// `1.600519` style Eastmoney ids have no meaning here; Sina wants
/// `sh600519` / `sz300750` / `bj920799`.
pub fn sina_symbol(symbol: &Symbol) -> String {
    let prefix = match symbol.market {
        Market::Shanghai => "sh",
        Market::Shenzhen => "sz",
        Market::Beijing => "bj",
    };
    format!("{prefix}{}", symbol.code)
}

pub(crate) fn market_from_prefix(prefix: &str) -> Option<Market> {
    match prefix {
        "sh" => Some(Market::Shanghai),
        "sz" => Some(Market::Shenzhen),
        "bj" => Some(Market::Beijing),
        _ => None,
    }
}

impl From<SinaError> for MarketError {
    fn from(error: SinaError) -> Self {
        match error {
            SinaError::Network(message) => {
                debug!(%message, "sina transport error");
                MarketError::Network("网络连接失败，请检查网络后重试".into())
            }
            SinaError::Http(status) => MarketError::Http(status),
            SinaError::Decode(message) => MarketError::Decode(message),
            SinaError::Empty => MarketError::Empty,
        }
    }
}

impl MarketData for SinaClient {
    fn capabilities(&self) -> panban_core::ProviderCapabilities {
        panban_core::ProviderCapabilities {
            adjustments: &[Adjustment::None],
            intraday_history: false,
        }
    }

    fn search<'a>(&'a self, query: &'a str) -> MarketFuture<'a, Vec<SearchHit>> {
        Box::pin(async move { Ok(crate::search::search(self, query).await?) })
    }

    fn quotes<'a>(&'a self, symbols: &'a [Symbol]) -> MarketFuture<'a, Vec<Quote>> {
        Box::pin(async move { Ok(crate::quote::quotes(self, symbols).await?) })
    }

    fn intraday<'a>(&'a self, symbol: &'a Symbol) -> MarketFuture<'a, IntradayData> {
        Box::pin(async move { Ok(crate::intraday::intraday(self, symbol).await?) })
    }

    /// Sina has no adjustment endpoint; the returned series is always
    /// [`Adjustment::None`] and the detail window labels it accordingly. The
    /// series ends at today, never at yesterday: a missing session bar is
    /// filled from Sina's own snapshot.
    fn kline<'a>(
        &'a self,
        symbol: &'a Symbol,
        limit: usize,
        _adjustment: Adjustment,
    ) -> MarketFuture<'a, KlineData> {
        Box::pin(async move { Ok(crate::kline::kline(self, symbol, limit).await?) })
    }
}
