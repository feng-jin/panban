//! The stock detail pane: selected symbol, tab, loaded series and degradation.
//!
//! A response must match the generation and source captured when the request
//! started, plus the per-series request token, so an older response can never
//! land over newer data. Cached or partially failed refreshes keep their data
//! and publish a visible warning. Refreshes are single-flight and back off
//! after failures; a selection only loads while a detail window is open.

use std::time::Duration;

use gpui_kit::prelude::*;
use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::{DataSource, backoff_interval, clock::now_ms};
use panban_watchlist::Symbol;
use tracing::warn;

use crate::PanBanApp;

/// A daily series is refreshed at most this often while its chart is open.
const KLINE_REFRESH: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Intraday,
    Kline,
}

#[derive(Debug)]
pub enum LoadState<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> LoadState<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            LoadState::Ready(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, LoadState::Loading)
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            LoadState::Failed(message) => Some(message),
            _ => None,
        }
    }
}

fn apply_series_result<T: Clone>(
    state: &mut LoadState<T>,
    warning: &mut Option<String>,
    result: Result<panban_protocol::ChartBatch<T>, panban_client::ClientError>,
    source: DataSource,
    label: &str,
) {
    match result {
        Ok(batch) if batch.source == source => {
            *state = LoadState::Ready(batch.data);
            *warning = batch.warning;
        }
        Ok(_) => apply_series_error(
            state,
            warning,
            format!("daemon 返回了其他数据源的{label}数据"),
            label,
        ),
        Err(error) => apply_series_error(state, warning, error.to_string(), label),
    }
}

fn apply_series_error<T: Clone>(
    state: &mut LoadState<T>,
    warning: &mut Option<String>,
    message: String,
    label: &str,
) {
    if let Some(data) = state.ready().cloned() {
        *state = LoadState::Ready(data);
        *warning = Some(format!("{label}刷新失败：{message}"));
    } else {
        *state = LoadState::Failed(message);
        *warning = None;
    }
}

/// Single-flight and retry bookkeeping for one chart series.
///
/// `begin` hands every request a token; only a response carrying the current
/// token may change the series or clear `in_flight`. A stale response is
/// dropped without touching the newer request's state.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct RefreshGate {
    in_flight: bool,
    token: u64,
    last_attempt_ms: Option<i64>,
    failures: u32,
}

impl RefreshGate {
    /// Starts a request and returns its token, superseding any older one.
    fn begin(&mut self) -> u64 {
        self.token = self.token.wrapping_add(1);
        self.in_flight = true;
        self.token
    }

    /// Invalidates an in-flight request without starting a replacement (a new
    /// generation supersedes it). The stale response is dropped by its token.
    fn cancel(&mut self) {
        self.token = self.token.wrapping_add(1);
        self.in_flight = false;
    }

    /// Records the outcome for `token`. Returns false when a newer request has
    /// superseded it, in which case nothing is changed.
    fn settle(&mut self, token: u64, now: i64, success: bool) -> bool {
        if token != self.token {
            return false;
        }
        self.in_flight = false;
        self.last_attempt_ms = Some(now);
        if success {
            self.failures = 0;
        } else {
            self.failures = self.failures.saturating_add(1);
        }
        true
    }

    /// Whether the next attempt is allowed now, using the same failure
    /// backoff as quote polling (3x, then 10x, capped at five minutes).
    fn due(&self, now: i64, period: Duration) -> bool {
        refresh_due(now, self.last_attempt_ms, self.failures, period)
    }
}

/// True when a series may be fetched again: before the first attempt, or once
/// the period has passed since the last attempt, stretched by consecutive
/// failures (see [`backoff_interval`]).
pub(crate) fn refresh_due(
    now: i64,
    last_attempt_ms: Option<i64>,
    failures: u32,
    period: Duration,
) -> bool {
    match last_attempt_ms {
        None => true,
        Some(last) => {
            now.saturating_sub(last) >= backoff_interval(period, failures).as_millis() as i64
        }
    }
}

#[derive(Debug)]
pub struct DetailState {
    pub symbol: Option<Symbol>,
    pub tab: DetailTab,
    pub adjustment: Adjustment,
    pub intraday: LoadState<IntradayData>,
    pub kline: LoadState<KlineData>,
    pub intraday_warning: Option<String>,
    pub kline_warning: Option<String>,
    pub generation: u64,
    /// Request bookkeeping for the two series; kept per series so one refresh
    /// cannot invalidate the other's in-flight response.
    pub(crate) intraday_refresh: RefreshGate,
    pub(crate) kline_refresh: RefreshGate,
}

impl Default for DetailState {
    fn default() -> Self {
        Self {
            symbol: None,
            tab: DetailTab::Intraday,
            adjustment: Adjustment::Forward,
            intraday: LoadState::Idle,
            kline: LoadState::Idle,
            intraday_warning: None,
            kline_warning: None,
            generation: 0,
            intraday_refresh: RefreshGate::default(),
            kline_refresh: RefreshGate::default(),
        }
    }
}

impl DetailState {
    /// Drops loaded/in-flight series while keeping the user's selected stock,
    /// tab and adjustment. Used when the source or daemon instance changes.
    pub(crate) fn reset_series(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.intraday = LoadState::Idle;
        self.kline = LoadState::Idle;
        self.intraday_warning = None;
        self.kline_warning = None;
        self.intraday_refresh = RefreshGate::default();
        self.kline_refresh = RefreshGate::default();
    }
}

impl PanBanApp {
    pub fn open_detail(&mut self, symbol: Symbol, cx: &mut Context<Self>) {
        let changed = self.detail.symbol.as_ref() != Some(&symbol);
        self.detail.symbol = Some(symbol);
        if changed {
            // Resetting the tokens drops any response still in flight for the
            // old symbol instead of letting it land on the new one.
            self.detail.reset_series();
        }
        // `ensure_selection` runs on every watchlist change, often with no
        // detail window open. Fetching then spends provider quota for a chart
        // nobody can see; the window asks for its initial load when it exists.
        if self.shell.detail().is_some() {
            self.ensure_detail_loaded(cx);
        }
        cx.notify();
    }

    /// Called by a newly created detail window after it attached itself.
    ///
    /// `open_detail` deliberately does not fetch while no detail window
    /// exists, so this is where a freshly opened window gets its first data.
    /// A re-opened window also reloads series whose refresh period has elapsed
    /// while it was hidden.
    pub fn ensure_detail_loaded(&mut self, cx: &mut Context<Self>) {
        if self.detail.symbol.is_none() {
            return;
        }
        match self.detail.tab {
            DetailTab::Intraday => self.refresh_intraday(false, cx),
            DetailTab::Kline => self.refresh_kline(false, cx),
        }
    }

    pub fn select_detail_tab(&mut self, tab: DetailTab, cx: &mut Context<Self>) {
        if self.detail.tab == tab {
            return;
        }
        self.detail.tab = tab;
        self.ensure_detail_loaded(cx);
        cx.notify();
    }

    fn requested_adjustment(&self) -> Adjustment {
        let requested = self.detail.adjustment;
        if self.shared.capabilities.adjustments.contains(&requested) {
            requested
        } else {
            self.shared
                .capabilities
                .adjustments
                .first()
                .copied()
                .unwrap_or(Adjustment::None)
        }
    }

    /// The explicit "retry" action bypasses the refresh gate's failure
    /// backoff; leaving it gated made the button do nothing for up to five
    /// minutes after repeated failures.
    pub fn retry_detail(&mut self, cx: &mut Context<Self>) {
        match self.detail.tab {
            DetailTab::Intraday => self.refresh_intraday(true, cx),
            DetailTab::Kline => self.refresh_kline(true, cx),
        }
        cx.notify();
    }

    pub(crate) fn refresh_kline_if_open(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.shell.detail().is_none() {
            return;
        }
        self.refresh_kline(force, cx);
    }

    fn refresh_kline(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.detail.tab != DetailTab::Kline || self.detail.symbol.is_none() {
            return;
        }
        if self.detail.kline_refresh.in_flight {
            if !force {
                return;
            }
            // A boundary refresh must not be swallowed by a request that
            // started just before the close. Supersede it; its late response
            // is rejected by the token check.
            self.detail.kline_refresh.cancel();
        }
        let now = now_ms();
        if !force && !self.detail.kline_refresh.due(now, KLINE_REFRESH) {
            return;
        }
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        let generation = self.detail.generation;
        let source = self.shared.source;
        let client = self.client.clone();
        let adjustment = self.requested_adjustment();
        if !matches!(self.detail.kline, LoadState::Ready(_)) {
            self.detail.kline = LoadState::Loading;
        }
        self.detail.kline_warning = None;
        let token = self.detail.kline_refresh.begin();
        cx.spawn(async move |this, cx| {
            let result = client.kline(symbol, 240, adjustment, Some(source)).await;
            let _ = this.update(cx, |this, cx| {
                // Do not check the active tab here: the data is still valid for
                // this symbol, and returning before settle() would leave the
                // gate in flight forever after a tab switch.
                if this.detail.generation != generation || this.shared.source != source {
                    return;
                }
                let now = now_ms();
                let success = matches!(&result, Ok(batch) if batch.source == source);
                if !this.detail.kline_refresh.settle(token, now, success) {
                    return;
                }
                if let Err(error) = &result {
                    warn!(%error, "failed to refresh the daily chart");
                }
                apply_series_result(
                    &mut this.detail.kline,
                    &mut this.detail.kline_warning,
                    result,
                    source,
                    "日K",
                );
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn refresh_intraday_if_open(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.shell.detail().is_none() {
            return;
        }
        self.refresh_intraday(force, cx);
    }

    fn refresh_intraday(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.detail.tab != DetailTab::Intraday || self.detail.symbol.is_none() {
            return;
        }
        if self.detail.intraday_refresh.in_flight {
            if !force {
                return;
            }
            self.detail.intraday_refresh.cancel();
        }
        let now = now_ms();
        if !force
            && !self
                .detail
                .intraday_refresh
                .due(now, self.refresh_interval())
        {
            return;
        }
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        let generation = self.detail.generation;
        let source = self.shared.source;
        let client = self.client.clone();
        if !matches!(self.detail.intraday, LoadState::Ready(_)) {
            self.detail.intraday = LoadState::Loading;
        }
        self.detail.intraday_warning = None;
        let token = self.detail.intraday_refresh.begin();
        cx.spawn(async move |this, cx| {
            let result = client.intraday(symbol, Some(source)).await;
            let _ = this.update(cx, |this, cx| {
                // See the K-line handler: a tab switch must not strand the gate.
                if this.detail.generation != generation || this.shared.source != source {
                    return;
                }
                let now = now_ms();
                let success = matches!(&result, Ok(batch) if batch.source == source);
                if !this.detail.intraday_refresh.settle(token, now, success) {
                    return;
                }
                if let Err(error) = &result {
                    warn!(%error, "failed to refresh intraday data");
                }
                apply_series_result(
                    &mut this.detail.intraday,
                    &mut this.detail.intraday_warning,
                    result,
                    source,
                    "分时",
                );
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{LoadState, RefreshGate, refresh_due};
    use panban_core::backoff_interval;
    use std::time::Duration;

    #[test]
    fn a_refresh_is_due_after_its_period() {
        let period = Duration::from_secs(3);
        assert!(refresh_due(10_000, None, 0, period));
        assert!(!refresh_due(12_999, Some(10_000), 0, period));
        assert!(refresh_due(13_000, Some(10_000), 0, period));
    }

    #[test]
    fn failures_stretch_the_refresh_interval_and_the_cap_holds() {
        let period = Duration::from_secs(30);
        // One failure keeps the normal period; two or three stretch it 3x.
        assert!(!refresh_due(39_999, Some(10_000), 1, period));
        assert!(refresh_due(40_000, Some(10_000), 1, period));
        assert!(!refresh_due(99_999, Some(10_000), 2, period));
        assert!(refresh_due(100_000, Some(10_000), 2, period));
        // Further failures are capped at the quote-poll ceiling of 300s.
        assert!(!refresh_due(309_999, Some(10_000), 4, period));
        assert!(refresh_due(310_000, Some(10_000), 4, period));
        assert_eq!(backoff_interval(period, 4), Duration::from_secs(300));
        assert_eq!(backoff_interval(period, 3), Duration::from_secs(90));
    }

    #[test]
    fn a_success_resets_the_failure_backoff() {
        let period = Duration::from_secs(30);
        let mut gate = RefreshGate::default();
        let first = gate.begin();
        assert!(gate.settle(first, 10_000, false));
        assert_eq!(gate.failures, 1);
        let second = gate.begin();
        assert!(gate.settle(second, 15_000, true));
        assert_eq!(gate.failures, 0);
        assert!(!gate.in_flight);
        assert!(gate.due(15_000 + 30_000, period));
        assert!(!gate.due(15_000 + 29_999, period));
    }

    #[test]
    fn only_the_current_request_token_can_land() {
        let mut gate = RefreshGate::default();
        let old = gate.begin();
        let new = gate.begin();
        // The old response is dropped without clearing the new request's
        // in-flight flag or counting its failure against the new one.
        assert!(!gate.settle(old, 1_000, false));
        assert!(gate.in_flight);
        assert_eq!(gate.failures, 0);
        assert!(gate.settle(new, 2_000, true));
        assert!(!gate.in_flight);
        assert_eq!(gate.last_attempt_ms, Some(2_000));
        assert_eq!(gate.failures, 0);
    }

    #[test]
    fn cancelling_an_in_flight_request_does_not_count_as_a_failure() {
        let mut gate = RefreshGate::default();
        let cancelled = gate.begin();
        gate.cancel();
        assert!(!gate.in_flight);
        assert!(!gate.settle(cancelled, 1_000, false));
        assert_eq!(gate.failures, 0);
        let next = gate.begin();
        assert!(gate.settle(next, 2_000, true));
    }

    #[test]
    fn a_failed_refresh_keeps_ready_data_but_a_failed_first_load_is_an_error() {
        use super::apply_series_result;
        use panban_chart::{Adjustment, KlineData};
        use panban_client::ClientError;
        use panban_protocol::ErrorCode;
        use panban_watchlist::{Market, Symbol};

        let data = KlineData {
            symbol: Symbol::new("600519", Market::Shanghai),
            adjustment: Adjustment::None,
            bars: Vec::new(),
        };
        let error = || ClientError::new(ErrorCode::Unavailable, "offline");
        let mut state = LoadState::Ready(data.clone());
        let mut warning = None;
        apply_series_result(
            &mut state,
            &mut warning,
            Err(error()),
            panban_core::DataSource::Sina,
            "日K",
        );
        assert_eq!(state.ready(), Some(&data));
        assert!(warning.is_some_and(|message| message.contains("offline")));

        let mut state: LoadState<KlineData> = LoadState::Idle;
        let mut warning = None;
        apply_series_result(
            &mut state,
            &mut warning,
            Err(error()),
            panban_core::DataSource::Sina,
            "日K",
        );
        assert!(matches!(state, LoadState::Failed(_)));
        assert!(warning.is_none());
    }

    #[test]
    fn opening_detail_without_a_window_defers_the_load_until_the_view_asks() {
        use super::PanBanApp;
        use gpui_kit::{AppContext as _, TestAppContext};
        use panban_watchlist::{Market, Symbol};

        let mut cx = TestAppContext::single();
        let directory = tempfile::tempdir().expect("profile directory");
        let profile = panban_ipc::Profile::new(directory.path()).expect("profile");
        let app = cx.new(|cx| PanBanApp::assemble(panban_client::Client::new(profile), None, cx));
        app.update(&mut cx, |app, cx| {
            app.open_detail(Symbol::new("600519", Market::Shanghai), cx);
            assert!(matches!(app.detail.intraday, LoadState::Idle));
            assert!(matches!(app.detail.kline, LoadState::Idle));

            // A view calls this only after its detail window attached itself.
            app.ensure_detail_loaded(cx);
            assert!(matches!(app.detail.intraday, LoadState::Loading));
        });
    }

    #[test]
    fn the_daily_tab_loads_only_the_daily_series() {
        use super::{DetailTab, PanBanApp};
        use gpui_kit::{AppContext as _, TestAppContext};
        use panban_watchlist::{Market, Symbol};

        let mut cx = TestAppContext::single();
        let directory = tempfile::tempdir().expect("profile directory");
        let profile = panban_ipc::Profile::new(directory.path()).expect("profile");
        let app = cx.new(|cx| PanBanApp::assemble(panban_client::Client::new(profile), None, cx));
        app.update(&mut cx, |app, cx| {
            app.open_detail(Symbol::new("600519", Market::Shanghai), cx);
            app.select_detail_tab(DetailTab::Kline, cx);
            assert!(matches!(app.detail.intraday, LoadState::Idle));
            assert!(matches!(app.detail.kline, LoadState::Loading));
            assert!(app.detail.kline_refresh.in_flight);
            assert!(!app.detail.intraday_refresh.in_flight);
        });
    }
}
