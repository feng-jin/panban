//! Contract checks shared by both quote providers.
//!
//! Each provider has its own unit tests; this file pins the parts the rest of
//! the app relies on being *identical*: units, timestamp epoch, trait shape and
//! how a symbol is addressed.

use panban_core::{DataSource, MarketData};
use panban_watchlist::{Market, Symbol};

fn assert_market_data<T: MarketData>() {}

#[test]
fn every_provider_implements_the_contract() {
    assert_market_data::<panban_eastmoney::EastmoneyClient>();
    assert_market_data::<panban_sina::SinaClient>();
    assert_market_data::<panban_core::mock::MockMarketData>();
}

#[test]
fn data_source_ids_round_trip() {
    for source in DataSource::ALL {
        assert_eq!(DataSource::parse(source.id()), Some(source));
        assert!(!source.label().is_empty());
    }
}

#[test]
fn both_providers_report_volume_in_lots() {
    // Sina sends shares and converts on parse: 2,983,443 shares == 29,834.43 手.
    const SINA: &str = r#"var hq_str_sh600519="贵州茅台,1477.020,1481.780,1485.000,1485.000,1466.000,1483.000,1485.000,2983443,4403979322.000,100,1483.000,100,1482.170,1000,1482.070,200,1481.800,300,1481.100,27320,1485.000,100,1485.020,800,1485.150,100,1485.160,100,1485.190,2026-12-03,15:34:59,00,D|300|445500.00";"#;
    let (_, sina) = panban_sina::quote::parse_snapshots(SINA)
        .expect("sina response")
        .pop()
        .expect("sina snapshot");
    assert!((sina.volume - 29834.43).abs() < 1e-6);

    // Eastmoney's f47 is already in lots.
    let body: serde_json::Value = serde_json::json!({
        "rc": 0,
        "data": {
            "f43": 1481.78, "f44": 1494.74, "f45": 1462.0, "f46": 1470.58,
            "f47": 39828.0, "f48": 5897556354.0, "f57": "600519",
            "f58": "贵州茅台", "f60": 1481.06, "f168": 0.32
        }
    });
    let symbol = Symbol::new("600519", Market::Shanghai);
    let east = panban_eastmoney::quote::parse_quote(&body, &symbol).expect("eastmoney quote");
    assert!((east.volume - 39828.0).abs() < 1e-9);
}

#[test]
fn both_providers_return_epoch_milliseconds() {
    const SINA: &str = r#"var hq_str_sh600519="贵州茅台,1477.020,1481.780,1485.000,1485.000,1466.000,1483.000,1485.000,2983443,4403979322.000,100,1483.000,100,1482.170,1000,1482.070,200,1481.800,300,1481.100,27320,1485.000,100,1485.020,800,1485.150,100,1485.160,100,1485.190,2026-12-03,15:34:59,00,D|300|445500.00";"#;
    let (_, sina) = panban_sina::quote::parse_snapshots(SINA)
        .expect("sina response")
        .pop()
        .expect("sina snapshot");
    // 2026-12-03 15:34:59 Asia/Shanghai.
    assert_eq!(sina.updated_at, 1_796_283_299_000);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let body: serde_json::Value = serde_json::json!({
        "rc": 0, "data": {
            "f43": 1481.78, "f44": 1494.74, "f45": 1462.0, "f46": 1470.58,
            "f47": 39828, "f48": 5.897e9, "f58": "贵州茅台", "f60": 1481.06
        }
    });
    let east =
        panban_eastmoney::quote::parse_quote(&body, &Symbol::new("600519", Market::Shanghai))
            .expect("eastmoney quote");
    // Eastmoney carries no observation time, so it is stamped when parsed.
    assert!((east.updated_at - now).abs() < 60_000);
}

#[test]
fn both_transports_address_the_same_instrument() {
    let cases = [
        ("600519", Market::Shanghai, "sh600519"),
        ("000001", Market::Shenzhen, "sz000001"),
        ("920799", Market::Beijing, "bj920799"),
    ];
    for (code, market, sina_symbol) in cases {
        let symbol = Symbol::new(code, market);
        assert_eq!(panban_sina::sina_symbol(&symbol), sina_symbol);
        assert!(symbol.secid().ends_with(code));
    }

    // Beijing shares Shenzhen's `0.` prefix; the model keeps them distinct.
    assert_eq!(Symbol::new("920799", Market::Beijing).secid(), "0.920799");
    assert_eq!(Symbol::new("000001", Market::Shenzhen).secid(), "0.000001");
}
