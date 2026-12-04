//! The quote feed: health, cadence, the poll loop and the data source switch.
//!
//! The transport lives in the provider crates; this module owns the cadence and
//! the merge rules, so a hidden window can slow down without the UI knowing and
//! a partial refresh never erases good rows.

use std::time::Duration;

use gpui_kit::prelude::*;
use panban_core::clock::{self, SessionState};
use panban_core::{DataSource, FeedHealth, FeedStatus, QuoteBook};
use tracing::{debug, warn};

use crate::{DetailState, HIDDEN_REFRESH_SECS, PanBanApp, now_ms};

/// A closed market still needs a heartbeat: it is how the loop notices the open.
/// One request every two minutes instead of twenty-one thousand a night.
const CLOSED_REFRESH_SECS: u64 = 120;
/// After-hours fixed-price trading moves volume, not price.
const AFTER_HOURS_REFRESH_SECS: u64 = 10;
/// Even a failing provider is retried this often, so recovery is quick.
const MAX_BACKOFF_SECS: u64 = 300;

/// How long to wait before the next poll.
///
/// The loop exists to show a price that moves. When nothing can move - before
/// the open, over lunch, after the close, on a weekend - a slow heartbeat is
/// enough, and it is what keeps a 3 s setting from becoming 21,000 requests
/// overnight against a public endpoint.
///
/// Repeated failures back off instead of hammering a provider that is already
/// unhappy; the cap keeps recovery to a few minutes.
pub fn poll_interval(
    chosen: Duration,
    hidden: bool,
    session: SessionState,
    failures: u32,
) -> Duration {
    let mut interval = if hidden {
        chosen.max(Duration::from_secs(HIDDEN_REFRESH_SECS))
    } else {
        chosen
    };
    interval = match session {
        // Prices move.
        SessionState::Morning | SessionState::Afternoon => interval,
        // An auction can print at any moment.
        SessionState::CallAuction | SessionState::ClosingAuction => interval,
        // Volume moves, the price does not.
        SessionState::AfterHoursTrading => {
            interval.max(Duration::from_secs(AFTER_HOURS_REFRESH_SECS))
        }
        // Nothing moves.
        SessionState::Weekend
        | SessionState::PreOpen
        | SessionState::Lunch
        | SessionState::AfterHours => interval.max(Duration::from_secs(CLOSED_REFRESH_SECS)),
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
                self.health.record_success(now);
                self.last_update_label = clock::format_clock(now);
                debug!(updated, "quotes refreshed");
            }
            Err(error) => {
                warn!(%error, "quote refresh failed");
                self.health.record_failure();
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
            loop {
                let Some((provider, symbols, interval, trading)) = this
                    .update(cx, |this, _| {
                        let session = clock::session_state(now_ms());
                        (
                            this.provider.clone(),
                            this.symbols(),
                            poll_interval(
                                this.refresh_interval(),
                                this.shell.is_hidden(),
                                session,
                                this.health.consecutive_failures,
                            ),
                            session.is_open(),
                        )
                    })
                    .ok()
                else {
                    break;
                };
                cx.background_executor().timer(interval).await;
                detail_tick += 1;
                if !symbols.is_empty() {
                    let result = provider.quotes(&symbols).await;
                    let alive = this
                        .update(cx, |this, cx| this.apply_quote_result(result, cx))
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
                let refreshed = this
                    .update(cx, |this, cx| {
                        this.persist_window_if_changed();
                        this.sync_menu();
                        // The intraday series only moves during continuous
                        // trading, so there is nothing to refresh otherwise.
                        if trading && detail_tick.is_multiple_of(2) {
                            this.refresh_intraday_if_open(cx);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !refreshed {
                    break;
                }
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
    use panban_core::clock::SessionState;
    use std::time::Duration;

    fn secs(interval: Duration) -> u64 {
        interval.as_secs()
    }

    #[test]
    fn a_live_market_polls_at_the_chosen_cadence() {
        for session in [
            SessionState::Morning,
            SessionState::Afternoon,
            SessionState::CallAuction,
            SessionState::ClosingAuction,
        ] {
            assert_eq!(
                secs(poll_interval(Duration::from_secs(3), false, session, 0)),
                3,
                "{session:?} must keep the chosen cadence"
            );
        }
    }

    #[test]
    fn nothing_moves_outside_the_session() {
        for session in [
            SessionState::PreOpen,
            SessionState::Lunch,
            SessionState::AfterHours,
            SessionState::Weekend,
        ] {
            assert_eq!(
                secs(poll_interval(Duration::from_secs(3), false, session, 0)),
                120,
                "{session:?} must fall back to the heartbeat"
            );
        }
    }

    #[test]
    fn after_hours_keeps_a_short_interval() {
        assert_eq!(
            secs(poll_interval(
                Duration::from_secs(3),
                false,
                SessionState::AfterHoursTrading,
                0
            )),
            10
        );
        // A slow setting is not sped up by it.
        assert_eq!(
            secs(poll_interval(
                Duration::from_secs(30),
                false,
                SessionState::AfterHoursTrading,
                0
            )),
            30
        );
    }

    #[test]
    fn a_hidden_window_keeps_its_floor() {
        assert_eq!(
            secs(poll_interval(
                Duration::from_secs(3),
                true,
                SessionState::Morning,
                0
            )),
            15
        );
        // Already slower than the floor.
        assert_eq!(
            secs(poll_interval(
                Duration::from_secs(30),
                true,
                SessionState::Morning,
                0
            )),
            30
        );
    }

    #[test]
    fn repeated_failures_back_off_and_recover() {
        let chosen = Duration::from_secs(3);
        assert_eq!(
            secs(poll_interval(chosen, false, SessionState::Morning, 1)),
            3
        );
        assert_eq!(
            secs(poll_interval(chosen, false, SessionState::Morning, 2)),
            9
        );
        assert_eq!(
            secs(poll_interval(chosen, false, SessionState::Morning, 5)),
            30
        );
        // Capped, so a provider that comes back is noticed within minutes.
        assert_eq!(
            secs(poll_interval(
                Duration::from_secs(60),
                false,
                SessionState::Weekend,
                9
            )),
            300
        );
    }
}
