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
use panban_core::clock::now_ms;
use panban_watchlist::Symbol;
use tracing::warn;

use crate::PanBanApp;
use crate::quotes::poll_interval;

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
/// failures (see [`poll_interval`]).
pub(crate) fn refresh_due(
    now: i64,
    last_attempt_ms: Option<i64>,
    failures: u32,
    period: Duration,
) -> bool {
    match last_attempt_ms {
        None => true,
        Some(last) => {
            now.saturating_sub(last) >= poll_interval(period, false, failures).as_millis() as i64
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
    pub kline_loaded_at: Option<i64>,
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
            kline_loaded_at: None,
            generation: 0,
            intraday_refresh: RefreshGate::default(),
            kline_refresh: RefreshGate::default(),
        }
    }
}

impl PanBanApp {
    pub fn open_detail(&mut self, symbol: Symbol, cx: &mut Context<Self>) {
        let changed = self.detail.symbol.as_ref() != Some(&symbol);
        self.detail.symbol = Some(symbol);
        if changed {
            self.detail.intraday = LoadState::Idle;
            self.detail.kline = LoadState::Idle;
            self.detail.intraday_warning = None;
            self.detail.kline_warning = None;
            self.detail.kline_loaded_at = None;
            // Resetting the tokens drops any response still in flight for the
            // old symbol instead of letting it land on the new one.
            self.detail.intraday_refresh = RefreshGate::default();
            self.detail.kline_refresh = RefreshGate::default();
        }
        // `ensure_selection` runs on every watchlist change, often with no
        // detail window open. Fetching then spends provider quota for a chart
        // nobody can see; the window asks for its initial load when it exists.
        if self.shell.detail().is_some() {
            self.load_detail(cx);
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
        let now = now_ms();
        let needs_intraday = !matches!(self.detail.intraday, LoadState::Ready(_))
            || self
                .detail
                .intraday_refresh
                .due(now, self.refresh_interval());
        let needs_kline = self.detail.tab == DetailTab::Kline
            && (!matches!(self.detail.kline, LoadState::Ready(_))
                || self.detail.kline_refresh.due(now, KLINE_REFRESH));
        if needs_intraday || needs_kline {
            self.load_detail(cx);
        }
    }

    pub fn select_detail_tab(&mut self, tab: DetailTab, cx: &mut Context<Self>) {
        if self.detail.tab == tab {
            return;
        }
        self.detail.tab = tab;
        match tab {
            DetailTab::Kline => {
                if matches!(self.detail.kline, LoadState::Idle) {
                    self.detail.kline = LoadState::Loading;
                }
                self.load_kline(cx);
            }
            DetailTab::Intraday => {
                // Switching back after the close has no chart-loop tick to
                // wait for, so refresh here when the cadence says it is due.
                self.refresh_intraday_if_open(false, cx);
            }
        }
        cx.notify();
    }

    fn requested_adjustment(&self) -> Adjustment {
        let requested = self.detail.adjustment;
        if self.source_capabilities.adjustments.contains(&requested) {
            requested
        } else {
            self.source_capabilities
                .adjustments
                .first()
                .copied()
                .unwrap_or(Adjustment::None)
        }
    }

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        self.detail.generation = self.detail.generation.wrapping_add(1);
        let generation = self.detail.generation;
        let source = self.data_source;
        self.detail.intraday = LoadState::Loading;
        self.detail.intraday_warning = None;
        let load_kline = self.detail.tab == DetailTab::Kline;
        if load_kline {
            if matches!(self.detail.kline, LoadState::Idle) {
                self.detail.kline = LoadState::Loading;
            }
            self.detail.kline_warning = None;
        }
        let client = self.client.clone();
        let adjustment = self.requested_adjustment();
        // This generation supersedes anything still in flight for the old
        // symbol/source/tab; cancel it before starting the new requests so a
        // stale response cannot keep `in_flight` stuck or land later.
        self.detail.intraday_refresh.cancel();
        self.detail.kline_refresh.cancel();
        let intraday_token = self.detail.intraday_refresh.begin();
        let kline_token = load_kline.then(|| self.detail.kline_refresh.begin());
        cx.spawn(async move |this, cx| {
            let intraday = client.intraday(symbol.clone(), Some(source)).await;
            let kline = if load_kline {
                Some(client.kline(symbol, 240, adjustment, Some(source)).await)
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation || this.data_source != source {
                    return;
                }
                let now = now_ms();
                let intraday_ok = matches!(&intraday, Ok(batch) if batch.source == source);
                if this
                    .detail
                    .intraday_refresh
                    .settle(intraday_token, now, intraday_ok)
                {
                    this.detail.intraday = match intraday {
                        Ok(batch) if batch.source == source => {
                            this.detail.intraday_warning = batch.warning;
                            LoadState::Ready(batch.data)
                        }
                        Ok(_) => {
                            this.detail.intraday_warning = None;
                            LoadState::Failed("daemon 返回了其他数据源的分时数据".into())
                        }
                        Err(error) => {
                            warn!(%error, "failed to load intraday data");
                            this.detail.intraday_warning = None;
                            LoadState::Failed(error.to_string())
                        }
                    };
                }
                if let Some(kline) = kline {
                    let kline_ok = matches!(&kline, Ok(batch) if batch.source == source);
                    if let Some(token) = kline_token
                        && this.detail.kline_refresh.settle(token, now, kline_ok)
                    {
                        this.detail.kline = match kline {
                            Ok(batch) if batch.source == source => {
                                this.detail.kline_warning = batch.warning;
                                this.detail.kline_loaded_at = Some(now);
                                LoadState::Ready(batch.data)
                            }
                            Ok(_) => {
                                this.detail.kline_warning = None;
                                LoadState::Failed("daemon 返回了其他数据源的日K数据".into())
                            }
                            Err(error) => {
                                warn!(%error, "failed to load daily bars");
                                this.detail.kline_warning = None;
                                LoadState::Failed(error.to_string())
                            }
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_kline(&mut self, cx: &mut Context<Self>) {
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        // Switching tabs back and forth must not stack a second request on top
        // of the one already in flight for this series.
        if self.detail.kline_refresh.in_flight {
            return;
        }
        let generation = self.detail.generation;
        let source = self.data_source;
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
                if this.detail.generation != generation || this.data_source != source {
                    return;
                }
                let now = now_ms();
                let success = matches!(&result, Ok(batch) if batch.source == source);
                if !this.detail.kline_refresh.settle(token, now, success) {
                    return;
                }
                match result {
                    Ok(batch) if batch.source == source => {
                        this.detail.kline_warning = batch.warning;
                        this.detail.kline = LoadState::Ready(batch.data);
                        this.detail.kline_loaded_at = Some(now);
                    }
                    Ok(_) => {
                        this.detail.kline_warning = Some("daemon 返回了其他数据源的日K数据".into());
                    }
                    Err(error) => {
                        warn!(%error, "failed to refresh daily bars");
                        if let Some(data) = this.detail.kline.ready().cloned() {
                            this.detail.kline_warning = Some(format!("日K刷新失败：{error}"));
                            this.detail.kline = LoadState::Ready(data);
                        } else {
                            this.detail.kline = LoadState::Failed(error.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn refresh_kline_if_open(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.shell.detail().is_none()
            || self.detail.tab != DetailTab::Kline
            || self.detail.symbol.is_none()
        {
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
        if !force && matches!(self.detail.kline, LoadState::Loading | LoadState::Idle) {
            return;
        }
        let now = now_ms();
        if !force && !self.detail.kline_refresh.due(now, KLINE_REFRESH) {
            return;
        }
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        let generation = self.detail.generation;
        let source = self.data_source;
        let client = self.client.clone();
        let adjustment = self.requested_adjustment();
        let token = self.detail.kline_refresh.begin();
        cx.spawn(async move |this, cx| {
            let result = client.kline(symbol, 240, adjustment, Some(source)).await;
            let _ = this.update(cx, |this, cx| {
                // Do not check the active tab here: the data is still valid for
                // this symbol, and returning before settle() would leave the
                // gate in flight forever after a tab switch.
                if this.detail.generation != generation || this.data_source != source {
                    return;
                }
                let now = now_ms();
                let success = matches!(&result, Ok(batch) if batch.source == source);
                if !this.detail.kline_refresh.settle(token, now, success) {
                    return;
                }
                match result {
                    Ok(batch) if batch.source == source => {
                        this.detail.kline_warning = batch.warning;
                        this.detail.kline = LoadState::Ready(batch.data);
                        this.detail.kline_loaded_at = Some(now);
                    }
                    Ok(_) => {
                        this.detail.kline_warning = Some("daemon 返回了其他数据源的日K数据".into());
                    }
                    Err(error) => {
                        warn!(%error, "failed to refresh the daily chart");
                        this.detail.kline_warning = Some(format!("日K刷新失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn refresh_intraday_if_open(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.shell.detail().is_none()
            || self.detail.tab != DetailTab::Intraday
            || self.detail.symbol.is_none()
        {
            return;
        }
        if self.detail.intraday_refresh.in_flight {
            if !force {
                return;
            }
            self.detail.intraday_refresh.cancel();
        }
        if !force && self.detail.intraday.is_loading() {
            return;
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
        let source = self.data_source;
        let client = self.client.clone();
        let token = self.detail.intraday_refresh.begin();
        cx.spawn(async move |this, cx| {
            let result = client.intraday(symbol, Some(source)).await;
            let _ = this.update(cx, |this, cx| {
                // See the K-line handler: a tab switch must not strand the gate.
                if this.detail.generation != generation || this.data_source != source {
                    return;
                }
                let now = now_ms();
                let success = matches!(&result, Ok(batch) if batch.source == source);
                if !this.detail.intraday_refresh.settle(token, now, success) {
                    return;
                }
                match result {
                    Ok(batch) if batch.source == source => {
                        this.detail.intraday_warning = batch.warning;
                        this.detail.intraday = LoadState::Ready(batch.data);
                    }
                    Ok(_) => {
                        this.detail.intraday_warning =
                            Some("daemon 返回了其他数据源的分时数据".into());
                    }
                    Err(error) => {
                        warn!(%error, "background intraday refresh failed");
                        this.detail.intraday_warning = Some(format!("分时刷新失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{LoadState, RefreshGate, refresh_due};
    use crate::quotes::poll_interval;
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
        assert_eq!(poll_interval(period, false, 4), Duration::from_secs(300));
        assert_eq!(poll_interval(period, false, 3), Duration::from_secs(90));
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
}
