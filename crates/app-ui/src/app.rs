//! Shared application state for every window.
//!
//! One entity owns the watchlist, quotes, feed health and the detail-window
//! selection. Views observe it; only this module talks to a `MarketData`
//! provider. All provider calls are awaited on GPUI's foreground executor, so
//! the UI never blocks on I/O.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::clock::{self, SessionState};
use panban_core::{FeedHealth, FeedStatus, MarketData, QuoteBook, SearchHit};
use panban_platform::events::{self, PlatformEvent};
use panban_platform::hotkey::{Hotkey, HotkeyHandle};
use panban_platform::tray::TrayHandle;
use panban_platform::{Frame, NativeWindow, WindowController};
use panban_watchlist::{Symbol, WatchItem, Watchlist};
use tracing::{debug, error, warn};

use crate::theme;

/// Quote polling cadence while the window is visible.
const QUOTE_INTERVAL: Duration = Duration::from_secs(3);
/// Platform callbacks are drained far more often than quotes refresh.
const EVENT_INTERVAL: Duration = Duration::from_millis(120);

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub always_on_top: bool,
    pub opacity: f32,
    pub passthrough: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            always_on_top: true,
            opacity: 1.0,
            passthrough: false,
        }
    }
}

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

#[derive(Debug, Default)]
pub struct SearchState {
    pub open: bool,
    pub query: String,
    pub hits: Vec<SearchHit>,
    pub loading: bool,
    pub error: Option<String>,
    /// Drops out-of-order responses.
    pub generation: u64,
}

#[derive(Debug)]
pub struct DetailState {
    pub symbol: Option<Symbol>,
    pub tab: DetailTab,
    pub adjustment: Adjustment,
    pub intraday: LoadState<IntradayData>,
    pub kline: LoadState<KlineData>,
    pub generation: u64,
}

impl Default for DetailState {
    fn default() -> Self {
        Self {
            symbol: None,
            tab: DetailTab::Intraday,
            adjustment: Adjustment::Forward,
            intraday: LoadState::Idle,
            kline: LoadState::Idle,
            generation: 0,
        }
    }
}

/// Right-click menu on a watchlist row.
#[derive(Debug, Clone)]
pub struct RowMenu {
    pub symbol: Symbol,
    /// Position inside the window, in logical pixels.
    pub x: f32,
    pub y: f32,
}

pub struct PanBanApp {
    provider: Arc<dyn MarketData>,
    pub watchlist: Watchlist,
    pub quotes: QuoteBook,
    pub health: FeedHealth,
    pub settings: AppSettings,
    pub search: SearchState,
    pub detail: DetailState,
    pub row_menu: Option<RowMenu>,
    pub main_window: Option<NativeWindow>,
    pub hotkey_label: String,
    pub hotkey_error: Option<String>,
    pub last_frame: Option<Frame>,
    pub last_update_label: String,
    pub session: SessionState,
    pub detail_window: Option<AnyWindowHandle>,
    pub settings_window: Option<AnyWindowHandle>,
    _hotkey: Option<HotkeyHandle>,
    _tray: Option<TrayHandle>,
}

impl PanBanApp {
    pub fn new(provider: Arc<dyn MarketData>, cx: &mut Context<Self>) -> Self {
        let hotkey_label = Hotkey::default().to_string();
        let tray = match TrayHandle::install() {
            Ok(tray) => Some(tray),
            Err(error) => {
                warn!(%error, "menu-bar entry unavailable");
                None
            }
        };
        let hotkey = match HotkeyHandle::register(Hotkey::default(), || {
            events::push(PlatformEvent::RestoreInteraction);
        }) {
            Ok(handle) => Some(handle),
            Err(error) => {
                warn!(%error, "global hotkey unavailable");
                None
            }
        };
        let hotkey_error = if hotkey.is_none() {
            Some("快捷键注册失败，请用菜单栏恢复交互".to_string())
        } else {
            None
        };

        let now = now_ms();
        let mut app = Self {
            provider,
            watchlist: Watchlist::default(),
            quotes: QuoteBook::default(),
            health: FeedHealth {
                market_open: clock::is_market_open(now),
                ..Default::default()
            },
            settings: AppSettings::default(),
            search: SearchState::default(),
            detail: DetailState::default(),
            row_menu: None,
            main_window: None,
            hotkey_label,
            hotkey_error,
            last_frame: None,
            last_update_label: "--:--:--".to_string(),
            session: clock::session_state(now),
            detail_window: None,
            settings_window: None,
            _hotkey: hotkey,
            _tray: tray,
        };
        // Phase 2 seeds a short list so the window is usable before storage
        // lands; adding/removing still exercises the real watchlist rules.
        app.seed_demo_watchlist();
        app.start_event_loop(cx);
        app.start_quote_loop(cx);
        app
    }

    fn seed_demo_watchlist(&mut self) {
        for (code, name) in [
            ("600519", "贵州茅台"),
            ("300308", "中际旭创"),
            ("300750", "宁德时代"),
            ("300059", "东方财富"),
        ] {
            if let Some(market) = panban_watchlist::Market::infer_from_code(code) {
                let _ = self.watchlist.add(WatchItem::new(
                    Symbol::new(code, market),
                    name,
                    now_ms() / 1000,
                ));
            }
        }
    }

    pub fn attach_main_window(&mut self, native: NativeWindow) {
        self.main_window = Some(native);
        self.apply_settings();
        self.refresh_frame();
    }

    pub fn symbols(&self) -> Vec<Symbol> {
        self.watchlist
            .items()
            .iter()
            .map(|item| item.symbol.clone())
            .collect()
    }

    pub fn feed_status(&self) -> FeedStatus {
        self.health
            .status(now_ms(), QUOTE_INTERVAL.as_millis() as i64)
    }

    /// Applies always-on-top and opacity to the floating window. Called after
    /// any settings change.
    pub fn apply_settings(&self) {
        let Some(native) = &self.main_window else {
            return;
        };
        if let Err(error) = native.set_always_on_top(self.settings.always_on_top) {
            warn!(%error, "failed to set always-on-top");
        }
        if let Err(error) = native.set_opacity(self.settings.opacity) {
            warn!(%error, "failed to set opacity");
        }
        if let Err(error) = native.set_mouse_passthrough(self.settings.passthrough) {
            warn!(%error, "failed to set mouse passthrough");
        }
    }

    pub fn set_always_on_top(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.always_on_top = enabled;
        self.apply_settings();
        cx.notify();
    }

    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.settings.opacity = opacity.clamp(0.6, 1.0);
        self.apply_settings();
        cx.notify();
    }

    pub fn set_passthrough(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.passthrough = enabled;
        self.apply_settings();
        cx.notify();
    }

    pub fn refresh_frame(&mut self) {
        self.last_frame = self
            .main_window
            .as_ref()
            .and_then(|native| native.frame().ok());
    }

    pub fn frame_summary(&self) -> String {
        match self.last_frame {
            Some(frame) => format!(
                "{} × {} · {}, {}",
                frame.width, frame.height, frame.x, frame.y
            ),
            None => "不可用".to_string(),
        }
    }

    /// Hides the floating window (the menu-bar entry brings it back).
    pub fn hide_main_window(&self) {
        if let Some(native) = &self.main_window
            && let Err(error) = native.hide()
        {
            error!(%error, "failed to hide the window");
        }
    }

    fn show_main_window(&self) {
        if let Some(native) = &self.main_window
            && let Err(error) = native.show()
        {
            error!(%error, "failed to show the window");
        }
    }

    pub fn add_symbol(&mut self, hit: &SearchHit, cx: &mut Context<Self>) {
        let item = WatchItem::new(hit.symbol.clone(), hit.name.clone(), now_ms() / 1000);
        match self.watchlist.add(item) {
            Ok(()) => {
                self.search.open = false;
                self.search.query.clear();
                self.search.hits.clear();
                debug!(symbol = %hit.symbol, "added to watchlist");
                self.request_quotes_now(cx);
            }
            Err(error) => {
                self.search.error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    pub fn remove_symbol(&mut self, symbol: &Symbol, cx: &mut Context<Self>) {
        if let Err(error) = self.watchlist.remove(symbol) {
            warn!(%error, "failed to remove from watchlist");
        }
        self.quotes.remove(symbol);
        self.row_menu = None;
        if self.detail.symbol.as_ref() == Some(symbol) {
            self.detail = DetailState::default();
        }
        cx.notify();
    }

    pub fn open_row_menu(&mut self, symbol: Symbol, x: f32, y: f32, cx: &mut Context<Self>) {
        self.row_menu = Some(RowMenu { symbol, x, y });
        cx.notify();
    }

    pub fn close_row_menu(&mut self, cx: &mut Context<Self>) {
        if self.row_menu.take().is_some() {
            cx.notify();
        }
    }

    pub fn open_search(&mut self, cx: &mut Context<Self>) {
        self.search.open = true;
        self.search.hits.clear();
        self.search.error = None;
        self.row_menu = None;
        cx.notify();
    }

    pub fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search.open = false;
        self.search.query.clear();
        self.search.hits.clear();
        self.search.error = None;
        cx.notify();
    }

    pub fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search.query = query.clone();
        self.search.generation = self.search.generation.wrapping_add(1);
        let generation = self.search.generation;
        if query.trim().is_empty() {
            self.search.hits.clear();
            self.search.loading = false;
            self.search.error = None;
            cx.notify();
            return;
        }
        self.search.loading = true;
        let provider = self.provider.clone();
        cx.spawn(async move |this, cx| {
            // Small debounce so typing a name does not fire a request per key.
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let stale = this
                .update(cx, |this, _| this.search.generation != generation)
                .unwrap_or(true);
            if stale {
                return;
            }
            let result = provider.search(query.as_str()).await;
            let _ = this.update(cx, |this, cx| {
                if this.search.generation != generation {
                    return;
                }
                this.search.loading = false;
                match result {
                    Ok(hits) => {
                        this.search.hits = hits;
                        this.search.error = None;
                    }
                    Err(error) => {
                        this.search.hits.clear();
                        this.search.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn open_detail(&mut self, symbol: Symbol, cx: &mut Context<Self>) {
        self.row_menu = None;
        let changed = self.detail.symbol.as_ref() != Some(&symbol);
        self.detail.symbol = Some(symbol);
        if changed {
            self.detail.tab = DetailTab::Intraday;
            self.detail.intraday = LoadState::Idle;
            self.detail.kline = LoadState::Idle;
        }
        self.load_detail(cx);
        cx.notify();
    }

    pub fn select_detail_tab(&mut self, tab: DetailTab, cx: &mut Context<Self>) {
        if self.detail.tab == tab {
            return;
        }
        self.detail.tab = tab;
        if tab == DetailTab::Kline && matches!(self.detail.kline, LoadState::Idle) {
            self.load_kline(cx);
        }
        cx.notify();
    }

    fn request_quotes_now(&mut self, cx: &mut Context<Self>) {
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

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        self.detail.generation = self.detail.generation.wrapping_add(1);
        let generation = self.detail.generation;
        self.detail.intraday = LoadState::Loading;
        if self.detail.tab == DetailTab::Kline && matches!(self.detail.kline, LoadState::Idle) {
            self.detail.kline = LoadState::Loading;
        }
        let provider = self.provider.clone();
        let adjustment = self.detail.adjustment;
        cx.spawn(async move |this, cx| {
            let intraday = provider.intraday(&symbol).await;
            let kline = if matches!(
                this.update(cx, |this, _| this.detail.tab),
                Ok(DetailTab::Kline)
            ) {
                Some(provider.kline(&symbol, 240, adjustment).await)
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation {
                    return;
                }
                this.detail.intraday = match intraday {
                    Ok(data) => LoadState::Ready(data.sanitize()),
                    Err(error) => LoadState::Failed(error.to_string()),
                };
                if let Some(kline) = kline {
                    this.detail.kline = match kline {
                        Ok(data) => LoadState::Ready(data.sanitize()),
                        Err(error) => LoadState::Failed(error.to_string()),
                    };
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
        let generation = self.detail.generation;
        let provider = self.provider.clone();
        let adjustment = self.detail.adjustment;
        self.detail.kline = LoadState::Loading;
        cx.spawn(async move |this, cx| {
            let result = provider.kline(&symbol, 240, adjustment).await;
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation {
                    return;
                }
                this.detail.kline = match result {
                    Ok(data) => LoadState::Ready(data.sanitize()),
                    Err(error) => LoadState::Failed(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_intraday_if_open(&mut self, cx: &mut Context<Self>) {
        if self.detail.tab != DetailTab::Intraday || self.detail.symbol.is_none() {
            return;
        }
        if self.detail.intraday.is_loading() {
            return;
        }
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        let generation = self.detail.generation;
        let provider = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let result = provider.intraday(&symbol).await;
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation || this.detail.tab != DetailTab::Intraday {
                    return;
                }
                if let Ok(data) = result {
                    this.detail.intraday = LoadState::Ready(data.sanitize());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_event_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVENT_INTERVAL).await;
                let pending = events::drain();
                let tick = this
                    .update(cx, |this, cx| this.handle_tick(pending, cx))
                    .is_ok();
                if !tick {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_tick(&mut self, pending: Vec<PlatformEvent>, cx: &mut Context<Self>) {
        for event in pending {
            match event {
                PlatformEvent::RestoreInteraction => {
                    if self.settings.passthrough {
                        self.settings.passthrough = false;
                        self.apply_settings();
                        cx.notify();
                    }
                    self.show_main_window();
                }
                PlatformEvent::ShowMainWindow => self.show_main_window(),
                PlatformEvent::HideMainWindow => self.hide_main_window(),
                PlatformEvent::Quit => cx.quit(),
            }
        }
        self.session = clock::session_state(now_ms());
        self.health.market_open = self.session.is_open();
    }

    fn start_quote_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut detail_tick = 0u32;
            loop {
                cx.background_executor().timer(QUOTE_INTERVAL).await;
                let Some((provider, symbols)) = this
                    .update(cx, |this, _| (this.provider.clone(), this.symbols()))
                    .ok()
                else {
                    break;
                };
                if !symbols.is_empty() {
                    let result = provider.quotes(&symbols).await;
                    let alive = this
                        .update(cx, |this, cx| this.apply_quote_result(result, cx))
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
                detail_tick += 1;
                let refreshed = this
                    .update(cx, |this, cx| {
                        this.refresh_frame();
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

    /// Colour for a price change, following the A-share convention.
    pub fn change_color(direction: panban_core::Direction) -> u32 {
        match direction {
            panban_core::Direction::Up => theme::UP,
            panban_core::Direction::Down => theme::DOWN,
            panban_core::Direction::Flat => theme::TEXT_MUTED,
        }
    }
}
