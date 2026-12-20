//! The quote feed: health, cadence, the poll loop and the data source switch.
//!
//! The transport lives in the provider crates; this module owns the cadence and
//! the merge rules, so a hidden window can slow down without the UI knowing and
//! a partial refresh never erases good rows.

use std::time::Duration;

use gpui_kit::prelude::*;
use panban_core::clock::{self, now_ms};
use panban_core::{DataSource, FeedHealth, FeedStatus, QuoteBook};
use tracing::{debug, info, trace, warn};

use crate::{DEFAULT_REFRESH_SECS, DetailState, HIDDEN_REFRESH_SECS, PanBanApp};

/// Even a failing provider is retried this often, so recovery is quick.
const MAX_BACKOFF_SECS: u64 = 300;

/// How long between polls while a trading window is open.
///
/// A hidden window has nothing to repaint, so it keeps a floor; repeated
/// failures back off instead of hammering a provider that is already unhappy.
/// Outside a trading window this is not used at all - the loop sleeps to the
/// next session edge and sends nothing.
pub fn poll_interval(chosen: Duration, hidden: bool, failures: u32) -> Duration {
    let interval = if hidden {
        chosen.max(Duration::from_secs(HIDDEN_REFRESH_SECS))
    } else {
        chosen
    };
    let factor = match failures {
        0..=1 => 1,
        2..=3 => 3,
        _ => 10,
    };
    (interval * factor).min(Duration::from_secs(MAX_BACKOFF_SECS))
}

impl PanBanApp {
    pub fn feed_status(&self) -> FeedStatus {
        self.health
            .status(now_ms(), self.refresh_interval().as_millis() as i64)
    }

    /// Quote cadence chosen in settings, clamped so a bad config cannot make
    /// the app hammer a public endpoint.
    pub fn refresh_interval(&self) -> Duration {
        Duration::from_secs(self.settings.refresh_secs.clamp(1, 60))
    }

    /// Everything the tray menu shows, pushed to the platform layer whenever it
    /// changes. Native menus read it when they open.
    pub(crate) fn request_quotes_now(&mut self, cx: &mut Context<Self>) {
        let symbols = self.symbols();
        if symbols.is_empty() {
            return;
        }
        let provider = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let result = provider.quotes(&symbols).await;
            let _ = this.update(cx, |this, cx| this.apply_quote_result(result, cx));
        })
        .detach();
    }

    fn apply_quote_result(
        &mut self,
        result: Result<Vec<panban_core::Quote>, panban_core::MarketError>,
        cx: &mut Context<Self>,
    ) {
        let now = now_ms();
        self.session = clock::session_state(now);
        self.health.market_open = self.session.is_open();
        match result {
            Ok(quotes) => {
                for quote in &quotes {
                    self.watchlist.update_name(&quote.symbol, &quote.name);
                }
                let updated = self.quotes.apply(quotes);
                let recovered = self.health.consecutive_failures > 0;
                self.health.record_success(now);
                self.source_error = None;
                if recovered {
                    info!("quote feed recovered");
                }
                self.last_update_label = clock::format_clock(now);
                // A heartbeat, not an event: at 3 s it would be 99% of the
                // log. Turning it up is one environment variable away.
                trace!(updated, "quotes refreshed");
            }
            Err(error) => {
                let first_failure = self.health.consecutive_failures == 0;
                self.health.record_failure();
                if first_failure {
                    warn!(%error, "quote refresh failed");
                } else {
                    debug!(
                        %error,
                        failures = self.health.consecutive_failures,
                        "quote refresh failed again"
                    );
                }
            }
        }
        cx.notify();
    }

    pub fn retry_quotes(&mut self, cx: &mut Context<Self>) {
        self.source_error = None;
        self.request_quotes_now(cx);
        self.restart_quote_subscription(cx);
        cx.notify();
    }

    pub(crate) fn restart_quote_subscription(&mut self, cx: &mut Context<Self>) {
        if self.client.is_some() {
            self.start_quote_loop(cx);
        }
    }

    pub(crate) fn start_quote_loop(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.quote_subscription_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let ready = async {
                    let watchlist = client.watchlist().await?;
                    let settings = client.settings().await?;
                    let health = client.health().await?;
                    Ok::<_, panban_client::ClientError>((watchlist, settings, health))
                }
                .await;
                debug!(ready = ready.is_ok(), "daemon startup query completed");
                let symbols = match ready {
                    Ok((watchlist, settings, health)) => this
                        .update(cx, |app, cx| {
                            app.data_source = settings.source;
                            app.settings.refresh_secs = settings.refresh_secs;
                            app.health = health;
                            app.source_error = None;
                            app.apply_watchlist_snapshot(watchlist, cx);
                            app.symbols()
                        })
                        .ok(),
                    Err(error) => {
                        let _ = this.update(cx, |app, cx| {
                            app.source_error = Some(error.message);
                            cx.notify();
                        });
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        continue;
                    }
                };
                let Some(symbols) = symbols else {
                    break;
                };
                let interval = this
                    .update(cx, |app, _| {
                        poll_interval(app.refresh_interval(), app.shell.is_hidden(), 0)
                    })
                    .unwrap_or(Duration::from_secs(DEFAULT_REFRESH_SECS));
                let subscription = client
                    .subscribe_quotes(symbols, None, interval.as_millis() as u64)
                    .await;
                let mut subscription = match subscription {
                    Ok(subscription) => subscription,
                    Err(error) => {
                        let _ = this.update(cx, |app, cx| {
                            app.source_error = Some(error.message);
                            cx.notify();
                        });
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        continue;
                    }
                };
                if let Some(initial) = subscription.initial() {
                    let _ = this.update(cx, |app, cx| app.apply_quote_batch(initial, cx));
                }
                loop {
                    let event = subscription.next_event().await;
                    match event {
                        Ok(event) => {
                            let restart = this
                                .update(cx, |app, cx| match event.kind {
                                    panban_protocol::EventKind::Quotes(batch) => {
                                        app.apply_quote_batch(batch, cx);
                                        false
                                    }
                                    panban_protocol::EventKind::Health(health) => {
                                        app.health = health;
                                        cx.notify();
                                        false
                                    }
                                    panban_protocol::EventKind::Watchlist(snapshot) => {
                                        app.apply_watchlist_snapshot(snapshot, cx);
                                        true
                                    }
                                    panban_protocol::EventKind::Settings(settings) => {
                                        let source_changed = app.data_source != settings.source;
                                        let cadence_changed =
                                            app.settings.refresh_secs != settings.refresh_secs;
                                        app.data_source = settings.source;
                                        app.settings.refresh_secs = settings.refresh_secs;
                                        if source_changed {
                                            app.quotes = QuoteBook::default();
                                            app.detail = DetailState::default();
                                        }
                                        cx.notify();
                                        source_changed || cadence_changed
                                    }
                                    panban_protocol::EventKind::Reset => true,
                                })
                                .unwrap_or(false);
                            if restart {
                                let _ =
                                    this.update(cx, |app, cx| app.restart_quote_subscription(cx));
                                return;
                            }
                        }
                        Err(error) => {
                            let _ = this.update(cx, |app, cx| {
                                app.source_error = Some(error.message);
                                cx.notify();
                            });
                            break;
                        }
                    }
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
    }

    pub(crate) fn start_chart_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let alive = this
                    .update(cx, |app, cx| {
                        app.refresh_intraday_if_open(cx);
                        app.refresh_kline_if_open(false, cx);
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        })
        .detach();
    }

    fn apply_quote_batch(&mut self, batch: panban_protocol::QuoteBatch, cx: &mut Context<Self>) {
        for quote in &batch.quotes {
            self.watchlist.update_name(&quote.symbol, &quote.name);
        }
        self.quotes.apply(batch.quotes);
        self.data_source = batch.source;
        self.mock_mode = batch.mock;
        self.source_error = None;
        if batch.fetched_at > 0 {
            self.session = clock::session_state(batch.fetched_at);
            self.health.market_open = self.session.is_open();
            self.health.record_success(batch.fetched_at);
            self.last_update_label = clock::format_clock(batch.fetched_at);
        }
        self.sync_menu();
        cx.notify();
    }

    pub fn is_mock(&self) -> bool {
        self.mock_mode
    }

    /// Swaps the quote transport, clears stale quotes from the previous source
    /// and refreshes immediately. Persisted so a restart keeps the choice.
    pub fn set_data_source(&mut self, source: DataSource, cx: &mut Context<Self>) {
        if source == self.data_source && !self.mock_mode {
            return;
        }
        if let Some(client) = self.client.clone() {
            cx.spawn(async move |this, cx| {
                let result = client.set_source(source).await;
                let _ = this.update(cx, |app, cx| match result {
                    Ok(settings) => {
                        app.data_source = settings.source;
                        app.settings.refresh_secs = settings.refresh_secs;
                        app.source_error = None;
                        app.quotes = QuoteBook::default();
                        app.detail = DetailState::default();
                        app.health = FeedHealth {
                            market_open: clock::is_market_open(now_ms()),
                            ..Default::default()
                        };
                        app.last_update_label = "--:--:--".into();
                        app.request_quotes_now(cx);
                        app.restart_quote_subscription(cx);
                        cx.notify();
                    }
                    Err(error) => {
                        app.source_error = Some(error.message);
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        let Some(provider) = (self.provider_factory)(source) else {
            self.source_error = Some(format!("{} 初始化失败，请稍后重试", source.label()));
            cx.notify();
            return;
        };
        debug!(source = source.id(), "switching market data source");
        self.provider = provider;
        self.data_source = source;
        self.mock_mode = false;
        self.source_error = None;
        self.quotes = QuoteBook::default();
        self.detail = DetailState::default();
        // The series cache belongs to the provider that filled it; keeping it
        // would paint the previous source's bars on the next open.
        if let Some(store) = &mut self.store
            && let Err(error) = store.clear_caches()
        {
            warn!(%error, "failed to clear the series caches on a source switch");
        }
        self.health = FeedHealth {
            market_open: clock::is_market_open(now_ms()),
            ..Default::default()
        };
        self.last_update_label = "--:--:--".to_string();
        self.persist_settings();
        self.request_quotes_now(cx);
        cx.notify();
    }
}
#[cfg(test)]
mod tests {
    use super::poll_interval;
    use std::time::Duration;

    fn secs(interval: Duration) -> u64 {
        interval.as_secs()
    }

    #[test]
    fn a_visible_window_uses_the_chosen_cadence() {
        for chosen in [3u64, 5, 10, 30] {
            assert_eq!(
                secs(poll_interval(Duration::from_secs(chosen), false, 0)),
                chosen
            );
        }
    }

    #[test]
    fn a_hidden_window_keeps_its_floor() {
        assert_eq!(secs(poll_interval(Duration::from_secs(3), true, 0)), 15);
        // Already slower than the floor.
        assert_eq!(secs(poll_interval(Duration::from_secs(30), true, 0)), 30);
    }

    #[test]
    fn repeated_failures_back_off_and_recover() {
        let chosen = Duration::from_secs(3);
        assert_eq!(secs(poll_interval(chosen, false, 1)), 3);
        assert_eq!(secs(poll_interval(chosen, false, 2)), 9);
        assert_eq!(secs(poll_interval(chosen, false, 5)), 30);
        // Capped, so a provider that comes back is noticed within minutes.
        assert_eq!(secs(poll_interval(Duration::from_secs(60), false, 9)), 300);
        // Backing off does not outlast the cap.
        assert_eq!(secs(poll_interval(Duration::from_secs(30), false, 9)), 300);
    }
}
