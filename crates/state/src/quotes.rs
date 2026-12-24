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

/// How often the chart loop re-checks while a trading window is open.
const CHART_TICK_INTERVAL: Duration = Duration::from_secs(3);
/// Wake this long after a session edge so the closing snapshot exists before
/// the chart asks for it.
const CHART_SETTLE_MS: i64 = 3_000;
/// After `settle`, this long counts as the single boundary refresh window (the
/// 11:30 lunch close and the 15:00 daily close). It only covers a late timer.
const CHART_BOUNDARY_GRACE_MS: i64 = 10_000;

/// What the chart loop does at one wake-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChartTick {
    /// Refresh the detail series now (in-session tick or session-edge tick).
    pub(crate) refresh: bool,
    /// True for the single wake-up just after a session edge (11:30 lunch
    /// close or 15:00 daily close). That tick refreshes even when the normal
    /// cadence or failure backoff is not due yet: it is the closing snapshot.
    pub(crate) boundary: bool,
    /// How long the loop sleeps before the next wake-up.
    pub(crate) wait: Duration,
}

/// Decides the chart loop's next tick from the clock alone.
///
/// Inside a trading window the chart is checked every [`CHART_TICK_INTERVAL`].
/// Outside, the loop sleeps to the next session edge plus [`CHART_SETTLE_MS`];
/// that wake-up is a single boundary refresh (the lunch break and the close do
/// not belong to `in_trading_window`), and the loop then sleeps to the next
/// edge rather than polling all night. A tick that lands in the settle delay
/// waits for the provider to publish the edge snapshot instead of fetching too
/// early; a short grace after that keeps a late timer's boundary tick.
pub(crate) fn chart_tick(now: i64) -> ChartTick {
    if clock::in_trading_window(now) {
        return ChartTick {
            refresh: true,
            boundary: false,
            wait: CHART_TICK_INTERVAL,
        };
    }
    let lookback = CHART_SETTLE_MS + CHART_BOUNDARY_GRACE_MS;
    let prior_edge = clock::next_window_edge(now.saturating_sub(lookback));
    let settled_at = prior_edge.saturating_add(CHART_SETTLE_MS);
    if prior_edge <= now && now < settled_at {
        return ChartTick {
            refresh: false,
            boundary: false,
            wait: Duration::from_millis(settled_at.saturating_sub(now) as u64),
        };
    }
    let boundary = prior_edge <= now && now < settled_at.saturating_add(CHART_BOUNDARY_GRACE_MS);
    let wake = clock::next_window_edge(now).saturating_add(CHART_SETTLE_MS);
    ChartTick {
        refresh: boundary,
        boundary,
        wait: Duration::from_millis(wake.saturating_sub(now).max(0) as u64),
    }
}

impl PanBanApp {
    fn lost_connection(&mut self, message: String, cx: &mut Context<Self>) {
        if self.connection_error.as_ref() != Some(&message) {
            warn!("desktop quote subscription unavailable");
        }
        self.connection_error = Some(message);
        self.sync_menu();
        cx.notify();
    }

    /// Only the missing symbol is muted on a partial refresh.
    pub fn quote_warning(&self, symbol: &Symbol) -> Option<&'static str> {
        match self.feed_status() {
            FeedStatus::Offline => Some("旧价"),
            FeedStatus::Stale | FeedStatus::Delayed if !self.quotes.is_empty() => Some("延迟"),
            _ if self.missing_quotes.contains(symbol) => Some("延迟"),
            _ => None,
        }
    }

    pub fn delayed_count(&self) -> usize {
        self.watchlist
            .items()
            .iter()
            .filter(|item| self.quote_warning(&item.symbol).is_some())
            .count()
    }

    /// Short status for the tray menu and feed settings. No stock names or prices.
    pub fn feed_summary(&self) -> String {
        let status = self.feed_status();
        if !self.watchlist_loaded {
            return if self.connection_error.is_some() {
                "自选加载失败"
            } else {
                "读取自选…"
            }
            .into();
        }
        if status == FeedStatus::Offline {
            return status.label().into();
        }
        if self.watchlist.is_empty() {
            return "暂无自选".into();
        }
        let delayed = self.delayed_count();
        if delayed > 0 {
            return format!("{delayed} 只延迟");
        }
        if self.quotes.is_empty() {
            return "连接中…".into();
        }
        if self.is_mock() {
            return "模拟行情".into();
        }
        if status == FeedStatus::Closed {
            self.session.label().into()
        } else {
            status.label().into()
        }
    }

    pub fn feed_status(&self) -> FeedStatus {
        if self.connection_error.is_some() {
            return FeedStatus::Offline;
        }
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

    /// Request an immediate refresh after the watchlist or source changes.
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
                            app.lost_connection(error.message, cx);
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
                            app.lost_connection(error.message, cx);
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
                                            app.sync_menu();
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
                                app.lost_connection(error.message, cx);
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
        self.connection_error = None;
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
            self.missing_quotes.clear();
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
                // Decide once: the wait must belong to the tick that was just
                // taken, or a tick landing on the edge could sleep past the
                // boundary refresh it still owes.
                let tick = chart_tick(clock::now_ms());
                let alive = this
                    .update(cx, |app, cx| {
                        if tick.refresh {
                            app.refresh_intraday_if_open(tick.boundary, cx);
                            app.refresh_kline_if_open(tick.boundary, cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(tick.wait).await;
            }
        })
        .detach();
    }

    pub(crate) fn apply_quote_batch(
        &mut self,
        batch: panban_protocol::QuoteBatch,
        cx: &mut Context<Self>,
    ) {
        if batch.source != self.data_source
            || self
                .quotes_fetched_at
                .is_some_and(|current| batch.fetched_at < current)
        {
            debug!("ignored an older or foreign-source quote batch");
            return;
        }
        if batch.fetched_at > 0 {
            let fresh: std::collections::HashSet<_> = batch
                .quotes
                .iter()
                .filter(|q| !q.delayed_at(batch.fetched_at))
                .map(|q| &q.symbol)
                .collect();
            self.missing_quotes
                .retain(|symbol| self.watchlist.contains(symbol));
            for item in self.watchlist.items() {
                let symbol = &item.symbol;
                if !fresh.contains(symbol) {
                    self.missing_quotes.insert(symbol.clone());
                } else if !batch.cached {
                    self.missing_quotes.remove(symbol);
                }
            }
        }
        for quote in &batch.quotes {
            self.watchlist.update_name(&quote.symbol, &quote.name);
        }
        self.quotes.apply(batch.quotes);
        self.data_source = batch.source;
        self.mock_mode = batch.mock;
        self.quote_stale = batch.stale;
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
                    warn!("failed to switch quote source");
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
    use super::{chart_tick, poll_interval};
    use std::time::Duration;

    /// Wednesday 2026-12-02 00:00 Asia/Shanghai.
    const WEDNESDAY: i64 = 1_796_140_800_000;

    fn at(hour: i64, minute: i64, second: i64) -> i64 {
        WEDNESDAY + ((hour * 60 + minute) * 60 + second) * 1_000
    }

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

    #[test]
    fn chart_ticks_only_inside_the_trading_window() {
        let trading = chart_tick(at(10, 0, 0));
        assert!(trading.refresh);
        assert!(!trading.boundary);
        assert_eq!(trading.wait, Duration::from_secs(3));

        // Lunch: no refresh, sleep straight to 13:00:03.
        let lunch = chart_tick(at(12, 0, 0));
        assert!(!lunch.refresh);
        assert_eq!(lunch.wait, Duration::from_secs(3_603));

        // Pre-open: sleep to 09:15:03 and do not poll in between.
        let preopen = chart_tick(at(9, 0, 0));
        assert!(!preopen.refresh);
        assert_eq!(preopen.wait, Duration::from_secs(903));

        // After the close: sleep to the next day's 09:15:03.
        let after_hours = chart_tick(at(16, 0, 0));
        assert!(!after_hours.refresh);
        assert_eq!(
            after_hours.wait,
            Duration::from_secs(17 * 3600 + 15 * 60 + 3)
        );

        // Friday after close sleeps over the weekend to Monday 09:15:03.
        let friday = at(16, 0, 0) + 2 * 86_400_000;
        let weekend = chart_tick(friday);
        assert!(!weekend.refresh);
        assert_eq!(
            weekend.wait,
            Duration::from_secs(2 * 86_400 + 17 * 3600 + 15 * 60 + 3)
        );
    }

    #[test]
    fn a_session_edge_gets_one_boundary_refresh() {
        // 11:30 lunch close: wait for the provider to settle, refresh once,
        // then sleep to 13:00:03.
        let lunch_pending = chart_tick(at(11, 30, 0));
        assert!(!lunch_pending.refresh);
        assert_eq!(lunch_pending.wait, Duration::from_secs(3));
        assert!(!chart_tick(at(11, 30, 2)).refresh);
        let lunch_edge = chart_tick(at(11, 30, 3));
        assert!(lunch_edge.refresh);
        assert!(lunch_edge.boundary);
        assert_eq!(lunch_edge.wait, Duration::from_secs(5_400));
        // A late timer inside the grace still counts.
        assert!(chart_tick(at(11, 30, 12)).refresh);
        assert!(!chart_tick(at(11, 30, 14)).refresh);

        // 15:00 close: same settle delay, then sleep to the next morning's open.
        let close_pending = chart_tick(at(15, 0, 0));
        assert!(!close_pending.refresh);
        assert_eq!(close_pending.wait, Duration::from_secs(3));
        let close = chart_tick(at(15, 0, 3));
        assert!(close.refresh);
        assert!(close.boundary);
        assert_eq!(close.wait, Duration::from_secs(18 * 3600 + 15 * 60));
        assert!(chart_tick(at(15, 0, 12)).refresh);
        assert!(!chart_tick(at(15, 0, 14)).refresh);

        // 09:15 and 13:00 are already inside a trading window.
        let open = chart_tick(at(9, 15, 0));
        assert!(open.refresh);
        assert!(!open.boundary);
        let afternoon = chart_tick(at(13, 0, 0));
        assert!(afternoon.refresh);
        assert!(!afternoon.boundary);
    }
}
