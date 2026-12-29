//! Deterministic mock market data for UI work and automated tests. Mock data is
//! always labelled as such in the window and must never be mistaken for a real quote.

use std::sync::atomic::{AtomicU64, Ordering};

use panban_chart::{Adjustment, Bar, IntradayData, IntradayPoint, KlineData};
use panban_watchlist::{Market, Symbol};

use crate::clock;
use crate::{MarketData, MarketError, MarketFuture, Quote, SearchHit};

/// A small catalogue so search and the watchlist feel real during UI work.
const CATALOGUE: &[(&str, &str, Market, &str)] = &[
    ("600519", "贵州茅台", Market::Shanghai, "gzmt guizhoumaotai"),
    (
        "300308",
        "中际旭创",
        Market::Shenzhen,
        "zjxc zhongjixuchuang",
    ),
    ("300750", "宁德时代", Market::Shenzhen, "ndsd ningdeshidai"),
    ("300059", "东方财富", Market::Shenzhen, "dfcf dongfangcaifu"),
    ("000001", "平安银行", Market::Shenzhen, "payh pinganyinhang"),
    ("688981", "中芯国际", Market::Shanghai, "zxgj zhongxinguoji"),
    ("002594", "比亚迪", Market::Shenzhen, "byd biyadi"),
    (
        "601318",
        "中国平安",
        Market::Shanghai,
        "zgpa zhongguopingan",
    ),
    (
        "600036",
        "招商银行",
        Market::Shanghai,
        "zsyh zhaoshangyinhang",
    ),
    ("920799", "艾融软件", Market::Beijing, "arry airongruanjian"),
    (
        "000001",
        "上证指数",
        Market::Shanghai,
        "szzs shangzhengzhishu",
    ),
    ("000905", "中证500", Market::Shanghai, "zz500 zhongzheng500"),
    (
        "399006",
        "创业板指",
        Market::Shenzhen,
        "cybz chuangyebanzhi",
    ),
];

#[derive(Default)]
pub struct MockMarketData {
    tick: AtomicU64,
}

impl MockMarketData {
    pub fn new() -> Self {
        Self::default()
    }

    /// SplitMix64 keeps the mock deterministic for a given symbol and tick.
    fn noise(seed: u64) -> f64 {
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let value = (z ^ (z >> 31)) as f64 / u64::MAX as f64;
        value * 2.0 - 1.0
    }

    fn base_price(symbol: &Symbol) -> f64 {
        if symbol.code == "600519" {
            return 1480.0;
        }
        let sum: u32 = symbol.code.bytes().map(u32::from).sum();
        8.0 + f64::from(sum % 420) + 0.37
    }

    fn name_for(symbol: &Symbol) -> String {
        CATALOGUE
            .iter()
            .find(|(code, _, market, _)| *code == symbol.code && *market == symbol.market)
            .map(|(_, name, _, _)| (*name).to_owned())
            .unwrap_or_else(|| format!("模拟 {}", symbol.code))
    }
}

impl MarketData for MockMarketData {
    fn search<'a>(&'a self, query: &'a str) -> MarketFuture<'a, Vec<SearchHit>> {
        Box::pin(async move {
            let query = query.trim();
            if query.is_empty() {
                return Ok(Vec::new());
            }
            let needle = query.to_ascii_lowercase();
            let hits = CATALOGUE
                .iter()
                .filter(|(code, name, _, aliases)| {
                    code.contains(query)
                        || name.contains(query)
                        || name.starts_with(query)
                        || aliases.contains(needle.as_str())
                })
                .map(|(code, name, market, _)| {
                    let symbol = Symbol::new(*code, *market);
                    SearchHit {
                        board: symbol.board(),
                        symbol,
                        name: (*name).to_owned(),
                    }
                })
                .collect();
            Ok(hits)
        })
    }

    fn quotes<'a>(&'a self, symbols: &'a [Symbol]) -> MarketFuture<'a, Vec<Quote>> {
        self.tick.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            let now = clock::now_ms();
            // A slowly moving market: each tick nudges every price.
            let wave = (now / 1000) as f64;
            let quotes = symbols
                .iter()
                .map(|symbol| {
                    let base = Self::base_price(symbol);
                    let seed = symbol.code.bytes().fold(0u64, |acc, byte| {
                        acc.wrapping_mul(131).wrapping_add(u64::from(byte))
                    });
                    let drift = Self::noise(seed ^ (wave as u64 / 3)) * base * 0.012;
                    let previous = base + Self::noise(seed) * base * 0.004;
                    let last = (base + drift).max(0.01);
                    Quote {
                        symbol: symbol.clone(),
                        name: Self::name_for(symbol),
                        last,
                        prev_close: previous,
                        open: previous + Self::noise(seed ^ 7) * base * 0.003,
                        high: last.max(previous) * 1.004,
                        low: last.min(previous) * 0.996,
                        volume: 12_000.0 + (seed % 90_000) as f64,
                        amount: last * 1_000_000.0,
                        turnover: Some((seed % 500) as f64 / 100.0),
                        updated_at: now,
                    }
                })
                .collect();
            Ok(quotes)
        })
    }

    fn intraday<'a>(&'a self, symbol: &'a Symbol) -> MarketFuture<'a, IntradayData> {
        Box::pin(async move {
            if symbol.code.is_empty() {
                return Err(MarketError::Empty);
            }
            let now = clock::now_ms();
            let base = Self::base_price(symbol);
            let pre_close = base;
            let day_start = {
                // 09:30 on the current Shanghai day, in ms.
                use chrono::{Datelike, TimeZone};
                let local = clock::market_time(now).expect("market time");
                clock::market_offset()
                    .with_ymd_and_hms(local.year(), local.month(), local.day(), 9, 30, 0)
                    .single()
                    .unwrap()
                    .timestamp_millis()
            };

            // Before the open (or after a full day) keep the series non-empty so
            // previews and tests still render something.
            let cutoff = now.max(day_start);
            let mut points = Vec::with_capacity(241);
            let mut cumulative_amount = 0.0;
            let mut cumulative_volume = 0.0;
            for index in 0..241 {
                let minute = index as i64;
                // 09:30..11:30 then 13:00..15:00.
                let offset_minutes = if minute <= 120 { minute } else { minute + 90 };
                let timestamp = day_start + offset_minutes * 60_000;
                if timestamp > cutoff.max(day_start + 5 * 60_000) {
                    break;
                }
                let seed = symbol.code.bytes().fold(index as u64, |acc, byte| {
                    acc.wrapping_mul(131).wrapping_add(u64::from(byte))
                });
                let noise = Self::noise(seed);
                let trend = (minute as f64 / 241.0 - 0.5) * base * 0.02;
                let price = (base + trend + noise * base * 0.004).max(0.01);
                let volume = 80.0 + (noise.abs() * 900.0);
                cumulative_volume += volume;
                cumulative_amount += volume * 100.0 * price;
                points.push(IntradayPoint {
                    timestamp,
                    price,
                    avg_price: cumulative_amount / (cumulative_volume * 100.0),
                    volume,
                    amount: volume * 100.0 * price,
                });
            }

            IntradayData {
                symbol: symbol.clone(),
                pre_close,
                points,
            }
            .normalize()
            .map_err(|error| MarketError::Decode(error.to_string()))
        })
    }

    fn kline<'a>(
        &'a self,
        symbol: &'a Symbol,
        limit: usize,
        adjustment: Adjustment,
    ) -> MarketFuture<'a, KlineData> {
        Box::pin(async move {
            if symbol.code.is_empty() {
                return Err(MarketError::Empty);
            }
            let limit = limit.clamp(1, 800);
            let base = Self::base_price(symbol);
            let now = clock::now_ms();
            let day = 24 * 3600 * 1000i64;
            let mut bars = Vec::with_capacity(limit);
            let mut close = base * 0.92;
            for index in (0..limit).rev() {
                let seed = symbol.code.bytes().fold(index as u64, |acc, byte| {
                    acc.wrapping_mul(131).wrapping_add(u64::from(byte))
                });
                let noise = Self::noise(seed);
                let open = close * (1.0 + noise * 0.004);
                close = (open * (1.0 + noise * 0.012)).max(0.01);
                let high = open.max(close) * (1.0 + noise.abs() * 0.006);
                let low = open.min(close) * (1.0 - noise.abs() * 0.006);
                bars.push(Bar {
                    timestamp: now - index as i64 * day,
                    open,
                    high,
                    low,
                    close,
                    volume: 50_000.0 + noise.abs() * 200_000.0,
                    amount: close * 1_000_000.0,
                });
            }

            KlineData {
                symbol: symbol.clone(),
                adjustment,
                bars,
            }
            .normalize()
            .map_err(|error| MarketError::Decode(error.to_string()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_name_and_code() {
        let mock = MockMarketData::new();
        let run = |query: &'static str| {
            let future = mock.search(query);
            futures_lite::future::block_on(future).unwrap()
        };
        assert_eq!(run("茅台").len(), 1);
        assert_eq!(run("600519")[0].name, "贵州茅台");
        assert!(run("不存在的股票").is_empty());
        assert!(run("").is_empty());
        assert_eq!(run("gzmt")[0].symbol.code, "600519");
        assert_eq!(run("ndsd")[0].symbol.code, "300750");
        assert_eq!(run("maotai")[0].name, "贵州茅台");
    }

    #[test]
    fn quotes_cover_every_requested_symbol() {
        let mock = MockMarketData::new();
        let symbols = [
            Symbol::new("600519", Market::Shanghai),
            Symbol::new("300750", Market::Shenzhen),
        ];
        let quotes = futures_lite::future::block_on(mock.quotes(&symbols)).unwrap();
        assert_eq!(quotes.len(), 2);
        for quote in quotes {
            assert!(quote.last > 0.0);
            assert!(quote.prev_close > 0.0);
            assert!(quote.updated_at > 0);
        }
    }

    #[test]
    fn intraday_is_normalized_and_has_a_pre_close() {
        let mock = MockMarketData::new();
        let symbol = Symbol::new("600519", Market::Shanghai);
        let data = futures_lite::future::block_on(mock.intraday(&symbol)).unwrap();
        assert!(!data.points.is_empty());
        assert!(data.pre_close > 0.0);
        // Points are strictly increasing in time after sanitising.
        assert!(
            data.points
                .windows(2)
                .all(|pair| pair[0].timestamp < pair[1].timestamp)
        );
    }

    #[test]
    fn kline_respects_limit_and_adjustment() {
        let mock = MockMarketData::new();
        let symbol = Symbol::new("300750", Market::Shenzhen);
        let data =
            futures_lite::future::block_on(mock.kline(&symbol, 60, Adjustment::Forward)).unwrap();
        assert_eq!(data.bars.len(), 60);
        assert_eq!(data.adjustment, Adjustment::Forward);
        assert!(
            data.bars
                .windows(2)
                .all(|pair| pair[0].timestamp < pair[1].timestamp)
        );
    }
}
