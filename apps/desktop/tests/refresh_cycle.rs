#![forbid(unsafe_code)]

use std::{sync::Arc, time::Duration};

use panban_client::Client;
use panban_core::mock::MockMarketData;
use panban_ipc::Profile;
use panban_protocol::EventKind;
use panban_service::{Provider, ProviderFactory};
use panban_watchlist::{Market, Symbol, WatchItem};

fn mock_factory() -> ProviderFactory {
    Arc::new(|_| {
        Ok(Provider {
            market: Arc::new(MockMarketData::new()),
            mock: true,
        })
    })
}

#[tokio::test]
async fn a_quote_refresh_runs_through_the_real_daemon() {
    let directory = tempfile::tempdir().unwrap();
    let profile = Profile::new(directory.path()).unwrap();
    let client = Client::new(profile.clone()).without_autostart();
    let daemon = tokio::spawn(panban_daemon::run(profile, mock_factory()));
    for attempt in 0..50 {
        if client.watchlist().await.is_ok() {
            break;
        }
        assert!(attempt < 49, "daemon did not become ready");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let symbol = Symbol::new("600519", Market::Shanghai);
    client
        .add_watchlist(WatchItem::new(symbol.clone(), "贵州茅台", 1))
        .await
        .unwrap();
    let mut subscription = client
        .subscribe_quotes(vec![symbol.clone()], None, 1_000)
        .await
        .unwrap();
    let initial = subscription.initial().unwrap();
    assert_eq!(initial.watchlist.items.len(), 1);
    assert_eq!(initial.watchlist.items[0].symbol, symbol);

    let mut saw_quotes = false;
    let mut saw_health = false;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !saw_quotes || !saw_health {
            match subscription.next_event().await.unwrap().kind {
                EventKind::Quotes(batch) => {
                    assert!(batch.mock);
                    assert_eq!(batch.quotes.len(), 1);
                    assert_eq!(batch.quotes[0].symbol, symbol);
                    saw_quotes = true;
                }
                EventKind::Health(health) => {
                    assert_eq!(health.consecutive_failures, 0);
                    saw_health = true;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("quote and health events should arrive through IPC");

    drop(subscription);
    client.stop().await.unwrap();
    daemon.await.unwrap().unwrap();
}
