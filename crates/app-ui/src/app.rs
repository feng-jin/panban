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
use panban_core::{DataSource, FeedHealth, FeedStatus, MarketData, QuoteBook, SearchHit};
use panban_platform::events::{self, PlatformEvent};
use panban_platform::hotkey::{Hotkey, HotkeyHandle};
use panban_platform::tray::TrayHandle;
use panban_platform::{Frame, NativeWindow, WindowController};
use panban_storage::{Store, StoredSettings, StoredWindow};
use panban_watchlist::{Symbol, WatchItem, Watchlist};
use tracing::{debug, error, warn};

use crate::theme;

/// Quote polling cadence while the window is visible.
const QUOTE_INTERVAL: Duration = Duration::from_secs(3);
/// Platform callbacks are drained far more often than quotes refresh.
const EVENT_INTERVAL: Duration = Duration::from_millis(120);

/// Builds the transport for a data source. Kept as a closure so `app-core` never
/// depends on a provider and the UI can swap sources at runtime.
pub type ProviderFactory = Arc<dyn Fn(DataSource) -> Option<Arc<dyn MarketData>>>;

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

#[derive(Debug, Clone, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        notes: String,
        asset: panban_updater::Asset,
    },
    Downloading {
        version: String,
    },
    Ready {
        version: String,
    },
    Installed {
        version: String,
    },
    Failed(String),
}

pub struct PanBanApp {
    provider: Arc<dyn MarketData>,
    provider_factory: ProviderFactory,
    pub data_source: DataSource,
    /// True when no provider could be built and the deterministic mock is used.
    mock_mode: bool,
    /// Last failed attempt to switch sources, shown in settings.
    pub source_error: Option<String>,
    pub watchlist: Watchlist,
    pub quotes: QuoteBook,
    pub health: FeedHealth,
    pub settings: AppSettings,
    /// Independent opacity for the detail window.
    pub detail_opacity: f32,
    pub update: UpdateStatus,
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
    pub stored_main_window: Option<StoredWindow>,
    pub stored_detail_window: Option<StoredWindow>,
    /// Whether the floating window is currently ordered out.
    hidden: bool,
    store: Option<Store>,
    last_saved_frame: Option<Frame>,
    _hotkey: Option<HotkeyHandle>,
    _tray: Option<TrayHandle>,
}

impl PanBanApp {
    pub fn new(
        provider_factory: ProviderFactory,
        store: Option<Store>,
        cx: &mut Context<Self>,
    ) -> Self {
        let stored_settings = store
            .as_ref()
            .and_then(|store| match store.load_settings() {
                Ok(settings) => Some(settings),
                Err(error) => {
                    warn!(%error, "failed to load settings");
                    None
                }
            });
        let data_source = stored_settings
            .as_ref()
            .and_then(|settings| DataSource::parse(&settings.data_source))
            .unwrap_or_default();
        let (provider, mock_mode, source_error) = match provider_factory(data_source) {
            Some(provider) => (provider, false, None),
            None => {
                warn!(source = data_source.id(), "数据源不可用，回退到模拟数据");
                (
                    Arc::new(panban_core::mock::MockMarketData::new()) as Arc<dyn MarketData>,
                    true,
                    Some(format!(
                        "{} 初始化失败，当前使用模拟数据",
                        data_source.label()
                    )),
                )
            }
        };
        let settings = stored_settings
            .as_ref()
            .map(|stored| AppSettings {
                always_on_top: stored.always_on_top,
                opacity: stored.opacity,
                // Click-through is never restored silently.
                passthrough: false,
            })
            .unwrap_or_default();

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
            provider_factory,
            data_source,
            mock_mode,
            source_error,
            watchlist: Watchlist::default(),
            quotes: QuoteBook::default(),
            health: FeedHealth {
                market_open: clock::is_market_open(now),
                ..Default::default()
            },
            settings,
            update: UpdateStatus::Idle,
            detail_opacity: stored_settings
                .as_ref()
                .map(|stored| stored.detail_opacity)
                .unwrap_or(1.0),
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
            stored_main_window: None,
            stored_detail_window: None,
            hidden: false,
            store,
            last_saved_frame: None,
            _hotkey: hotkey,
            _tray: tray,
        };
        app.restore_persisted_state();
        // Click-through is deliberately not restored; make the file say so
        // instead of leaving a stale `true` that never takes effect.
        if stored_settings
            .as_ref()
            .is_some_and(|stored| stored.passthrough)
        {
            app.settings.passthrough = false;
            app.persist_settings();
        }
        if app.watchlist.is_empty() && app.stored_main_window.is_none() {
            // A brand-new profile: seed a short list so the first launch is not
            // an empty box. Deleting them all is persisted and not re-seeded.
            app.seed_demo_watchlist();
            app.persist_watchlist();
        }
        // The chart pane is always visible, so start on the first stock.
        if app.detail.symbol.is_none()
            && let Some(first) = app.watchlist.items().first().cloned()
        {
            app.open_detail(first.symbol, cx);
        }
        app.start_event_loop(cx);
        app.start_quote_loop(cx);
        app
    }

    /// Loads the watchlist and the main window frame from SQLite. Settings are
    /// read before construction because they decide which provider to build.
    fn restore_persisted_state(&mut self) {
        let Some(store) = &self.store else {
            return;
        };
        match store.load_watchlist() {
            Ok(items) if !items.is_empty() => {
                self.watchlist = Watchlist::new(items);
            }
            Ok(_) => {}
            Err(error) => warn!(%error, "failed to load the watchlist"),
        }
        match store.load_window("main") {
            Ok(window) => self.stored_main_window = window,
            Err(error) => warn!(%error, "failed to load window state"),
        }
        match store.load_window("detail") {
            Ok(window) => self.stored_detail_window = window,
            Err(error) => warn!(%error, "failed to load detail window state"),
        }
    }

    fn persist_watchlist(&mut self) {
        let Some(store) = &mut self.store else {
            return;
        };
        if let Err(error) = store.save_watchlist(self.watchlist.items()) {
            warn!(%error, "failed to persist the watchlist");
        }
    }

    /// Saves the detail window geometry so it reopens where the user left it.
    pub fn persist_detail_frame(&mut self, frame: Frame) {
        let Some(store) = &mut self.store else {
            return;
        };
        let window = StoredWindow {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        };
        if let Err(error) = store.save_window("detail", window) {
            warn!(%error, "failed to save detail window state");
        }
    }

    pub fn persist_settings(&mut self) {
        let Some(store) = &mut self.store else {
            return;
        };
        let settings = StoredSettings {
            always_on_top: self.settings.always_on_top,
            opacity: self.settings.opacity,
            passthrough: self.settings.passthrough,
            detail_opacity: self.detail_opacity,
            data_source: self.data_source.id().to_string(),
        };
        if let Err(error) = store.save_settings(&settings) {
            warn!(%error, "failed to persist settings");
        }
    }

    /// Writes the current window frame when it changed since the last save.
    pub fn persist_window_if_changed(&mut self) {
        let Some(frame) = self
            .main_window
            .as_ref()
            .and_then(|native| native.frame().ok())
        else {
            return;
        };
        if self.last_saved_frame == Some(frame) {
            return;
        }
        self.last_saved_frame = Some(frame);
        let Some(store) = &mut self.store else {
            return;
        };
        if let Err(error) = store.save_window(
            "main",
            StoredWindow {
                x: frame.x,
                y: frame.y,
                width: frame.width,
                height: frame.height,
            },
        ) {
            warn!(%error, "failed to persist window state");
        }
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

    /// Height that hugs the current content: header + rows + footer.
    /// The window is always two rows tall; more stocks scroll inside the list.
    pub fn desired_height(&self) -> u32 {
        36 + 8 + 2 * 46 + 26
    }

    /// Keeps exactly one valid selection: the current one, otherwise the first
    /// row. Called after every watchlist change so expanding never shows blank.
    pub fn ensure_selection(&mut self, cx: &mut Context<Self>) {
        let valid = self
            .detail
            .symbol
            .as_ref()
            .is_some_and(|symbol| self.watchlist.contains(symbol));
        if valid {
            return;
        }
        let first = self
            .watchlist
            .items()
            .first()
            .map(|item| item.symbol.clone());
        match first {
            Some(symbol) => self.open_detail(symbol, cx),
            None => {
                self.detail = DetailState::default();
                cx.notify();
            }
        }
    }

    /// Opens the standalone detail window (context menu only; a normal click
    /// stays inline).
    pub fn open_detached(&mut self, symbol: Symbol, cx: &mut Context<Self>) {
        self.open_detail(symbol, cx);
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
        self.persist_settings();
        cx.notify();
    }

    /// Runs the update check on a background thread and reports back here.
    pub fn check_updates(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update, UpdateStatus::Checking) {
            return;
        }
        self.update = UpdateStatus::Checking;
        cx.notify();
        let current = env!("CARGO_PKG_VERSION").to_string();
        let task = cx.background_executor().spawn(async move {
            let client = match panban_updater::client::UpdateClient::new() {
                Ok(client) => client,
                Err(error) => return UpdateStatus::Failed(error.to_string()),
            };
            match client.check(&current) {
                Ok(panban_updater::client::CheckOutcome::UpToDate) => UpdateStatus::UpToDate,
                Ok(panban_updater::client::CheckOutcome::Available(available)) => {
                    UpdateStatus::Available {
                        version: available.manifest.version.clone(),
                        notes: available.manifest.notes.clone(),
                        asset: available.asset.clone(),
                    }
                }
                Err(error) => UpdateStatus::Failed(error.to_string()),
            }
        });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            let _ = this.update(cx, |app, cx| {
                app.update = status;
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads the staged update and swaps it in; the caller restarts after.
    pub fn download_and_apply(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::Available { version, asset, .. } = self.update.clone() else {
            return;
        };
        self.update = UpdateStatus::Downloading {
            version: version.clone(),
        };
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let client =
                panban_updater::client::UpdateClient::new().map_err(|error| error.to_string())?;
            let bytes = client.download(&asset).map_err(|error| error.to_string())?;
            panban_updater::installer::current()
                .install(&bytes)
                .map_err(|error| error.to_string())?;
            Ok::<String, String>(version)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                app.update = match result {
                    Ok(version) => UpdateStatus::Installed { version },
                    Err(error) => UpdateStatus::Failed(error),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts the freshly installed build and exits this process.
    pub fn relaunch_after_update(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update, UpdateStatus::Installed { .. }) {
            let _ = panban_updater::installer::current().relaunch();
            cx.quit();
        }
    }

    pub fn set_detail_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.detail_opacity = opacity.clamp(0.3, 1.0);
        self.persist_settings();
        cx.notify();
    }

    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.settings.opacity = opacity.clamp(0.6, 1.0);
        self.apply_settings();
        self.persist_settings();
        cx.notify();
    }

    pub fn set_passthrough(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.passthrough = enabled;
        self.apply_settings();
        self.persist_settings();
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
    pub fn hide_main_window(&mut self) {
        if let Some(native) = &self.main_window
            && let Err(error) = native.hide()
        {
            error!(%error, "failed to hide the window");
        }
        self.hidden = true;
    }

    fn show_main_window(&mut self) {
        if let Some(native) = &self.main_window
            && let Err(error) = native.show()
        {
            error!(%error, "failed to show the window");
        }
        self.hidden = false;
    }

    pub fn add_symbol(&mut self, hit: &SearchHit, cx: &mut Context<Self>) {
        let item = WatchItem::new(hit.symbol.clone(), hit.name.clone(), now_ms() / 1000);
        match self.watchlist.add(item) {
            Ok(()) => {
                self.search.open = false;
                self.search.query.clear();
                self.search.hits.clear();
                debug!(symbol = %hit.symbol, "added to watchlist");
                self.persist_watchlist();
                self.ensure_selection(cx);
                self.request_quotes_now(cx);
            }
            Err(error) => {
                self.search.error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    /// Moves a stock one slot up or down and persists the new order.
    pub fn move_symbol(&mut self, symbol: &Symbol, delta: isize, cx: &mut Context<Self>) {
        let Some(from) = self
            .watchlist
            .items()
            .iter()
            .position(|item| &item.symbol == symbol)
        else {
            return;
        };
        let to = from as isize + delta;
        if to < 0 || to >= self.watchlist.len() as isize {
            return;
        }
        if self.watchlist.reorder(from, to as usize) {
            self.persist_watchlist();
            self.row_menu = None;
            cx.notify();
        }
    }

    pub fn remove_symbol(&mut self, symbol: &Symbol, cx: &mut Context<Self>) {
        if let Err(error) = self.watchlist.remove(symbol) {
            warn!(%error, "failed to remove from watchlist");
        }
        self.quotes.remove(symbol);
        self.persist_watchlist();
        self.row_menu = None;
        if self.detail.symbol.as_ref() == Some(symbol) {
            self.detail = DetailState::default();
        }
        self.ensure_selection(cx);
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
            if let Some(symbol) = self.detail.symbol.clone()
                && let Some(data) = self.cached_kline(&symbol)
            {
                self.detail.kline = LoadState::Ready(data);
            }
            if matches!(self.detail.kline, LoadState::Idle) {
                self.load_kline(cx);
            }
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

    /// Loads an intraday snapshot from SQLite when it is fresh enough to paint
    /// immediately; the network refresh still runs afterwards.
    fn cached_intraday(&self, symbol: &Symbol) -> Option<IntradayData> {
        let store = self.store.as_ref()?;
        store.load_intraday(symbol, 60_000, now_ms()).ok().flatten()
    }

    fn cached_kline(&self, symbol: &Symbol) -> Option<KlineData> {
        let store = self.store.as_ref()?;
        store
            .load_kline(symbol, self.detail.adjustment, 6 * 3600 * 1000, now_ms())
            .ok()
            .flatten()
    }

    fn cache_intraday(&mut self, data: &IntradayData) {
        let Some(store) = &mut self.store else {
            return;
        };
        if let Err(error) = store.save_intraday(data, now_ms()) {
            warn!(%error, "failed to cache intraday data");
        }
    }

    fn cache_kline(&mut self, data: &KlineData) {
        let Some(store) = &mut self.store else {
            return;
        };
        if let Err(error) = store.save_kline(data, now_ms()) {
            warn!(%error, "failed to cache kline data");
        }
    }

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        self.detail.generation = self.detail.generation.wrapping_add(1);
        let generation = self.detail.generation;
        self.detail.intraday = match self.cached_intraday(&symbol) {
            Some(data) => LoadState::Ready(data),
            None => LoadState::Loading,
        };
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
                    Ok(data) => {
                        let data = data.sanitize();
                        this.cache_intraday(&data);
                        LoadState::Ready(data)
                    }
                    Err(error) => LoadState::Failed(error.to_string()),
                };
                if let Some(kline) = kline {
                    this.detail.kline = match kline {
                        Ok(data) => {
                            let data = data.sanitize();
                            this.cache_kline(&data);
                            LoadState::Ready(data)
                        }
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
                    Ok(data) => {
                        let data = data.sanitize();
                        this.cache_kline(&data);
                        LoadState::Ready(data)
                    }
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
                    let data = data.sanitize();
                    this.cache_intraday(&data);
                    this.detail.intraday = LoadState::Ready(data);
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
                PlatformEvent::Key(panban_platform::events::AppKey::Escape) => {
                    if self.search.open {
                        self.close_search(cx);
                    } else if self.row_menu.is_some() {
                        self.close_row_menu(cx);
                    } else {
                        self.hide_main_window();
                    }
                }
                PlatformEvent::Key(_) => {}
                PlatformEvent::Mouse(event) => {
                    tracing::debug!(?event, "platform mouse");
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
                detail_tick += 1;
                let Some((provider, symbols, hidden)) = this
                    .update(cx, |this, _| {
                        (this.provider.clone(), this.symbols(), this.hidden)
                    })
                    .ok()
                else {
                    break;
                };
                // A hidden widget has nothing to repaint: poll once every 15s
                // instead of every 3s to stay a good citizen of a public API.
                if hidden && !detail_tick.is_multiple_of(5) {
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
                        this.refresh_frame();
                        this.persist_window_if_changed();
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
    pub fn provider_label(&self) -> &'static str {
        if self.mock_mode {
            "模拟数据"
        } else {
            self.data_source.label()
        }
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

    pub fn change_color(direction: panban_core::Direction) -> u32 {
        match direction {
            panban_core::Direction::Up => theme::UP,
            panban_core::Direction::Down => theme::DOWN,
            panban_core::Direction::Flat => theme::TEXT_MUTED,
        }
    }
}
