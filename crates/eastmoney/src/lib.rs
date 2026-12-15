//! Eastmoney public quote provider.
//!
//! Endpoint knowledge is documented in `docs/eastmoney-api.md`. Two facts drive
//! the design:
//!
//! * `stock/get` and `search` were verified against live responses; their
//!   parsing is covered by fixtures copied from those responses.
//! * `ulist.np/get`, `trends2/get` and `kline/get` could not be verified from
//!   this network (the edge dropped every request), so they are parsed
//!   defensively: the requested `fields2` order defines the column order, every
//!   number is validated, malformed rows are skipped, and the quote path falls
//!   back to the verified single-quote endpoint whenever the batch response
//!   does not match expectations. The UI never sees raw JSON.

pub mod client;
pub mod errors;
pub mod intraday;
pub mod kline;
pub mod parser;
pub mod quote;
pub mod search;

pub use client::{BASE_HIST, BASE_PUSH, BASE_SEARCH, EastmoneyClient};
pub use errors::EastmoneyError;

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::{MarketData, MarketError, MarketFuture, Quote, SearchHit};
use panban_watchlist::Symbol;
use tracing::debug;

impl From<EastmoneyError> for MarketError {
    fn from(error: EastmoneyError) -> Self {
        match error {
            EastmoneyError::Network(message) => {
                // The transport message contains the full request URL; keep it
                // at debug level while the state layer reports one user-facing warning.
                debug!(%message, "eastmoney transport error");
                MarketError::Network("网络连接失败，请检查网络后重试".into())
            }
            EastmoneyError::Http(status) => MarketError::Http(status),
            EastmoneyError::Decode(message) => MarketError::Decode(message),
            EastmoneyError::ApiCode(code) => {
                MarketError::Unavailable(format!("接口返回 rc={code}"))
            }
            EastmoneyError::Empty => MarketError::Empty,
            EastmoneyError::RateLimited => MarketError::RateLimited,
        }
    }
}

impl MarketData for EastmoneyClient {
    fn search<'a>(&'a self, query: &'a str) -> MarketFuture<'a, Vec<SearchHit>> {
        Box::pin(async move { Ok(crate::search::search(self, query).await?) })
    }

    fn quotes<'a>(&'a self, symbols: &'a [Symbol]) -> MarketFuture<'a, Vec<Quote>> {
        Box::pin(async move { Ok(crate::quote::quotes(self, symbols).await?) })
    }

    fn intraday<'a>(&'a self, symbol: &'a Symbol) -> MarketFuture<'a, IntradayData> {
        Box::pin(async move { Ok(crate::intraday::intraday(self, symbol).await?) })
    }

    fn kline<'a>(
        &'a self,
        symbol: &'a Symbol,
        limit: usize,
        adjustment: Adjustment,
    ) -> MarketFuture<'a, KlineData> {
        Box::pin(async move { Ok(crate::kline::kline(self, symbol, limit, adjustment).await?) })
    }
}
