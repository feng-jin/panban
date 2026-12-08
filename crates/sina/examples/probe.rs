//! Contract probe: prints the daily series the chart would draw.
//!
//! Run with `cargo run -p panban-sina --example probe -- 002086`.
//! The last bars are printed oldest first; the newest one is the session in
//! progress, built from Sina's own snapshot. If today is a trading day and the
//! newest line is dated yesterday, the merge is broken.

use chrono::{FixedOffset, TimeZone};
use futures_lite::future::block_on;
use panban_chart::Adjustment;
use panban_core::MarketData;
use panban_sina::SinaClient;
use panban_watchlist::{Market, Symbol};

fn main() {
    let code = std::env::args().nth(1).unwrap_or_else(|| "600519".into());
    let market = Market::infer_from_code(&code).unwrap_or(Market::Shanghai);
    let symbol = Symbol::new(code, market);
    let client = SinaClient::new().expect("sina client");
    match block_on(client.kline(&symbol, 5, Adjustment::None)) {
        Ok(data) => {
            println!(
                "{} bars={} adjustment={}",
                data.symbol.code,
                data.bars.len(),
                data.adjustment.label()
            );
            let offset = FixedOffset::east_opt(8 * 3600).expect("offset");
            for bar in &data.bars {
                let day = offset
                    .timestamp_millis_opt(bar.timestamp)
                    .single()
                    .map(|time| time.format("%Y-%m-%d").to_string())
                    .unwrap_or_default();
                println!(
                    "{day}  open {:>9.2}  high {:>9.2}  low {:>9.2}  close {:>9.2}  volume {:>12.0}",
                    bar.open, bar.high, bar.low, bar.close, bar.volume
                );
            }
        }
        Err(error) => println!("kline: {error}"),
    }
}
