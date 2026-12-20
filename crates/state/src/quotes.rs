//! The quote feed: health, cadence, the daemon subscription and source switch.
//!
//! The daemon owns transport and refresh policy; this module applies typed
//! snapshots and translates connection failures into visible state.

use std::time::Duration;

use gpui_kit::prelude::*;
use panban_core::clock::{self, now_ms};
use panban_core::{DataSource, FeedHealth, FeedStatus, QuoteBook};
use panban_watchlist::Symbol;
use tracing::{debug, warn};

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
        let interval = poll_interval(
            self.refresh_interval(),
            self.shell.is_hidden(),
            self.health.consecutive_failures,
        );
        let status = self.health.status(now_ms(), interval.as_millis() as i64);
        if self.quote_stale && matches!(status, FeedStatus::Live | FeedStatus::Delayed) {
            FeedStatus::Stale
        } else {
            status
        }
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
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = client.quotes(symbols, None, None, false).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(batch) => this.apply_quote_batch(batch, cx),
                Err(error) => {
                    let now = now_ms();
                    this.session = clock::session_state(now);
                    this.health.market_open = this.session.is_open();
                    this.health.record_failure();
                    this.source_error = Some(error.message);
                    warn!("quote refresh failed");
                    this.sync_menu();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn retry_quotes(&mut self, cx: &mut Context<Self>) {
        self.source_error = None;
        self.request_quotes_now(cx);
        self.restart_quote_subscription(cx);
        cx.notify();
    }

    pub(crate) fn restart_quote_subscription(&mut self, cx: &mut Context<Self>) {
        self.start_quote_loop(cx);
    }

    pub(crate) fn start_quote_loop(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.quote_subscription_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let ready = client.snapshot().await;
                debug!(ready = ready.is_ok(), "daemon startup snapshot completed");
                let symbols = match ready {
                    Ok(snapshot) => this
                        .update(cx, |app, cx| {
                            app.apply_daemon_snapshot(snapshot, cx);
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
                let requested_symbols = symbols.clone();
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
                    let restart = this
                        .update(cx, |app, cx| {
                            app.apply_daemon_snapshot(initial, cx);
                            !same_symbol_set(&requested_symbols, &app.symbols())
                        })
                        .unwrap_or(false);
                    if restart {
                        let _ = this.update(cx, |app, cx| app.restart_quote_subscription(cx));
                        return;
                    }
                }
                loop {
                    let event = subscription.next_event().await;
                    match event {
                        Ok(event) => {
                            let restart = this
                                .update(cx, |app, cx| {
                                    if matches!(&event.kind, panban_protocol::EventKind::Reset) {
                                        return true;
                                    }
                                    if app.daemon_instance_id.as_deref()
                                        != Some(event.instance_id.as_str())
                                    {
                                        return true;
                                    }
                                    if event.sequence <= app.daemon_sequence {
                                        return false;
                                    }
                                    app.daemon_sequence = event.sequence;
                                    match event.kind {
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
                                            let next: Vec<_> = snapshot
                                                .items
                                                .iter()
                                                .map(|item| item.symbol.clone())
                                                .collect();
                                            let symbols_changed =
                                                !same_symbol_set(&app.symbols(), &next);
                                            app.apply_watchlist_snapshot(snapshot, cx);
                                            symbols_changed
                                        }
                                        panban_protocol::EventKind::Settings(settings) => {
                                            app.apply_shared_settings(settings, cx)
                                        }
                                        panban_protocol::EventKind::Reset => true,
                                    }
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

    fn apply_daemon_snapshot(
        &mut self,
        snapshot: panban_protocol::DaemonSnapshot,
        cx: &mut Context<Self>,
    ) {
        let new_instance =
            self.daemon_instance_id.as_deref() != Some(snapshot.instance_id.as_str());
        if !new_instance && snapshot.sequence < self.daemon_sequence {
            return;
        }
        if new_instance {
            self.watchlist_revision = 0;
            self.settings_revision = 0;
        }
        self.quotes = QuoteBook::default();
        self.quotes_fetched_at = None;
        self.daemon_instance_id = Some(snapshot.instance_id);
        self.daemon_sequence = snapshot.sequence;
        self.source_capabilities = snapshot.capabilities;
        self.apply_shared_settings(snapshot.settings, cx);
        self.apply_watchlist_snapshot(snapshot.watchlist, cx);
        self.apply_quote_batch(snapshot.quotes, cx);
        self.health = snapshot.health;
        self.source_error = None;
        self.sync_menu();
        cx.notify();
    }

    pub(crate) fn apply_shared_settings(
        &mut self,
        settings: panban_protocol::SharedSettings,
        cx: &mut Context<Self>,
    ) -> bool {
        if settings.revision < self.settings_revision {
            return false;
        }
        let source_changed = self.data_source != settings.source;
        let cadence_changed = self.settings.refresh_secs != settings.refresh_secs;
        self.settings_revision = settings.revision;
        self.data_source = settings.source;
        self.settings.refresh_secs = settings.refresh_secs;
        if source_changed {
            self.quotes = QuoteBook::default();
            self.quotes_fetched_at = None;
            self.quote_stale = false;
            self.detail = DetailState::default();
            self.health = FeedHealth {
                market_open: clock::is_market_open(now_ms()),
                ..Default::default()
            };
            self.last_update_label = "--:--:--".into();
        }
        self.source_error = None;
        cx.notify();
        source_changed || cadence_changed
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
        if batch.source != self.data_source
            || self
                .quotes_fetched_at
                .is_some_and(|current| batch.fetched_at < current)
        {
            debug!("ignored an older or foreign-source quote batch");
            return;
        }
        for quote in &batch.quotes {
            self.watchlist.update_name(&quote.symbol, &quote.name);
        }
        self.quotes.apply(batch.quotes);
        self.data_source = batch.source;
        self.mock_mode = batch.mock;
        self.quote_stale = batch.stale;
        self.source_error = None;
        if batch.fetched_at > 0 {
            self.quotes_fetched_at = Some(batch.fetched_at);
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

    /// Switches the daemon's shared source. The daemon publishes the resulting
    /// settings and a fresh subscription replaces data from the previous source.
    pub fn set_data_source(&mut self, source: DataSource, cx: &mut Context<Self>) {
        if source == self.data_source && !self.mock_mode {
            return;
        }
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = client.set_source(source).await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(settings) => {
                    app.apply_shared_settings(settings, cx);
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
    }
}

fn same_symbol_set(left: &[Symbol], right: &[Symbol]) -> bool {
    left.len() == right.len() && left.iter().all(|symbol| right.contains(symbol))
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
