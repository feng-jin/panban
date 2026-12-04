//! The quote feed: health, cadence, the poll loop and the data source switch.
//!
//! The transport lives in the provider crates; this module owns the cadence and
//! the merge rules, so a hidden window can slow down without the UI knowing and
//! a partial refresh never erases good rows.

use std::time::Duration;

use gpui_kit::prelude::*;
use panban_core::clock;
use panban_core::{DataSource, FeedHealth, FeedStatus, QuoteBook};
use tracing::{debug, warn};

use crate::{DetailState, HIDDEN_REFRESH_SECS, PanBanApp, now_ms};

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
                let Some((provider, symbols, hidden, interval)) = this
                    .update(cx, |this, _| {
                        (
                            this.provider.clone(),
                            this.symbols(),
                            this.shell.is_hidden(),
                            this.refresh_interval(),
                        )
                    })
                    .ok()
                else {
                    break;
                };
                cx.background_executor().timer(interval).await;
                detail_tick += 1;
                // A hidden widget has nothing to repaint: poll at most every
                // HIDDEN_REFRESH_SECS to stay a good citizen of a public API.
                let hidden_every = (HIDDEN_REFRESH_SECS / interval.as_secs().max(1)).max(1);
                if hidden && !detail_tick.is_multiple_of(hidden_every as u32) {
                    continue;
                }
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
                        if detail_tick.is_multiple_of(2) {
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
