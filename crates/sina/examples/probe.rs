//! Contract probe: prints the daily series the chart would draw.
//!
//! Run with `cargo run -p panban-sina --example sina-probe -- 002086`.
//! The last bars are printed oldest first; the newest one is the session in
//! progress, built from Sina's own snapshot. If today is a trading day and the
//! newest line is dated yesterday, the merge is broken.

use panban_chart::Adjustment;
use panban_core::MarketData;
use panban_sina::SinaClient;
use panban_watchlist::Symbol;

#[tokio::main]
async fn main() {
    let code = std::env::args().nth(1).unwrap_or_else(|| "600519".into());
    let symbol = Symbol::parse(&code).expect("valid A-share symbol");
    let client = SinaClient::new().expect("sina client");
    match client.kline(&symbol, 5, Adjustment::None).await {
        Ok(data) => {
            println!(
                "{} bars={} adjustment={}",
                data.symbol.code,
                data.bars.len(),
                data.adjustment.label()
            );
            for bar in &data.bars {
                let day = panban_core::clock::market_time(bar.timestamp)
                    .map(|time| time.format("%Y-%m-%d").to_string())
                    .expect("valid bar timestamp");
                println!(
                    "{day}  open {:>9.2}  high {:>9.2}  low {:>9.2}  close {:>9.2}  volume {:>12.0}",
                    bar.open, bar.high, bar.low, bar.close, bar.volume
                );
            }
        }
        Err(error) => println!("kline: {error}"),
    }
}
