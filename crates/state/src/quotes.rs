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

use crate::{DetailState, HIDDEN_REFRESH_SECS, PanBanApp};

/// Wake this long after a session edge, so a print published at the edge is
/// actually in the response. The closing price is set at 15:00; a tick at
/// 15:00:00 would still see 14:59.
const SETTLE_MS: u64 = 3_000;
/// The longest an idle loop sleeps. It sends no request on these wake-ups; the
/// cap only stops a clock change or a resumed machine from parking the loop
/// outside the next session.
const IDLE_WAKE_MS: u64 = 600_000;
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

    /// Waits for native UI actions without polling: `next_event` parks the
    /// foreground task and a native callback wakes it, so the GPUI event loop is
    /// woken exactly when an action arrives.
    pub(crate) fn start_quote_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut detail_tick = 0u32;
            // The session of the previous tick. A change means the market has
            // just opened or closed, which is worth one refresh on its own:
            // the closing price is published at the edge, not before it.
            let mut last_session: Option<clock::SessionState> = None;
            loop {
                let Some((provider, symbols, wait, should_poll, trading, session_changed)) = this
                    .update(cx, |this, _| {
                        let now = now_ms();
                        let session = clock::session_state(now);
                        let trading = clock::in_trading_window(now);
                        let session_changed = last_session != Some(session);
                        let edge_in = (clock::next_window_edge(now) - now).max(0) as u64;
                        let wait = if trading {
                            let cadence = poll_interval(
                                this.refresh_interval(),
                                this.shell.is_hidden(),
                                this.health.consecutive_failures,
                            );
                            // Never sleep past the edge: the last tick of the
                            // window has to land just after it.
                            (cadence.as_millis() as u64).min(edge_in + SETTLE_MS)
                        } else {
                            // Nothing to fetch between windows; sleep to the
                            // next edge and send nothing in between.
                            (edge_in + SETTLE_MS).min(IDLE_WAKE_MS)
                        };
                        let should_poll = trading || session_changed;
                        last_session = Some(session);
                        (
                            this.provider.clone(),
                            this.symbols(),
                            Duration::from_millis(wait),
                            should_poll,
                            trading,
                            session_changed,
                        )
                    })
                    .ok()
                else {
                    break;
                };
                if should_poll && !symbols.is_empty() {
                    let result = provider.quotes(&symbols).await;
                    let alive = this
                        .update(cx, |this, cx| this.apply_quote_result(result, cx))
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
                if trading {
                    detail_tick += 1;
                }
                let refreshed = this
                    .update(cx, |this, cx| {
                        this.sync_menu();
                        // The intraday series only moves during continuous
                        // trading, so there is nothing to refresh otherwise.
                        // The session edge is the exception: the closing price
                        // prints at 15:00, and both charts need one refresh
                        // after it or the day ends on the 14:5x print.
                        if (trading && detail_tick.is_multiple_of(2)) || session_changed {
                            this.refresh_intraday_if_open(cx);
                            this.refresh_kline_if_open(session_changed, cx);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !refreshed {
                    break;
                }
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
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
