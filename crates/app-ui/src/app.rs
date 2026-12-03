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
use panban_platform::tray::{MenuState, TrayHandle, set_menu_state};
use panban_platform::{NativeWindow, WindowController};
use panban_storage::{MAX_OPACITY, MIN_OPACITY, Store, StoredSettings, StoredWindow};
use panban_watchlist::{Symbol, WatchItem, Watchlist};
use tracing::{debug, error, warn};

use crate::metrics::MainLayout;
use crate::theme;

/// Default quote polling cadence while the window is visible.
const DEFAULT_REFRESH_SECS: u64 = 3;
/// Cadence the user can pick in settings.
pub const REFRESH_CHOICES: [u64; 4] = [3, 5, 10, 30];
/// A hidden widget polls at most this slowly, whatever the chosen cadence.
const HIDDEN_REFRESH_SECS: u64 = 15;

/// Builds the transport for a data source. Kept as a closure so `app-core` never
/// depends on a provider and the UI can swap sources at runtime.
pub type ProviderFactory = Arc<dyn Fn(DataSource) -> Option<Arc<dyn MarketData>>>;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// A window frame in logical points with a top-left origin in the global
/// desktop coordinate space. GPUI's [`Window::bounds`] is the only source; the
/// platform layer no longer performs a second coordinate conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    pub fn from_bounds(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: f32::from(bounds.origin.x).round() as i32,
            y: f32::from(bounds.origin.y).round() as i32,
            width: f32::from(bounds.size.width).round().max(1.0) as u32,
            height: f32::from(bounds.size.height).round().max(1.0) as u32,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub always_on_top: bool,
    pub opacity: f32,
    pub passthrough: bool,
    /// Compact floating-window profile: smaller window, rows and type.
    pub compact: bool,
    /// Drag lock: the floating window ignores title-bar drags.
    pub locked: bool,
    /// Quote refresh cadence, in seconds.
    pub refresh_secs: u64,
    /// Start PanBan when the user logs in.
    pub launch_at_login: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            always_on_top: true,
            opacity: 1.0,
            passthrough: false,
            compact: true,
            locked: false,
            refresh_secs: DEFAULT_REFRESH_SECS,
            launch_at_login: false,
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
    /// True while a watchlist row drag is in flight. Escape must cancel the
    /// drag instead of hiding the window: hiding during GPUI's drag session
    /// leaves the preview and hit-testing stuck.
    pub drag_active: bool,
    /// Incremented when Escape asks the main window to cancel the active drag.
    pub drag_cancel: u64,
    pub main_window: Option<NativeWindow>,
    /// Identity of the adopted native window, used to drop the handle when GPUI
    /// reports the window closed. Without it the HWND/NSWindow would outlive the
    /// GPUI window.
    main_window_id: Option<WindowId>,
    /// GPUI handle of the floating window, used to resize it live when the
    /// compact profile changes.
    main_window_handle: Option<AnyWindowHandle>,
    pub hotkey_label: String,
    pub hotkey_error: Option<String>,
    /// Last launch-at-login failure, surfaced in settings.
    pub autostart_error: Option<String>,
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
    _window_closed: Subscription,
    _escape: Subscription,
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
                compact: stored.compact,
                locked: stored.locked,
                refresh_secs: stored.refresh_secs,
                launch_at_login: stored.launch_at_login,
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

        let weak = cx.weak_entity();
        let window_closed = cx.on_window_closed(move |cx, window_id| {
            let _ = weak.update(cx, |app, _| app.window_closed(window_id));
        });

        // A window-wide interceptor, not an element key listener: Escape must
        // work even when nothing is focused. It is scoped to the floating window
        // so Escape in Settings/Detail never hides the main window.
        let escape_weak = cx.weak_entity();
        let escape = cx.intercept_keystrokes(move |event, window, cx| {
            let close_shortcut =
                event.keystroke.key == "w" && event.keystroke.modifiers.secondary(cx);
            if event.keystroke.key != "escape" && !close_shortcut {
                return;
            }
            let window_id = window.window_handle().window_id();
            let Some(entity) = escape_weak.upgrade() else {
                return;
            };
            let handled = entity.update(cx, |app, cx| {
                if app.main_window_id != Some(window_id) {
                    return false;
                }
                if app.drag_active {
                    app.request_drag_cancel(cx);
                    return true;
                }
                if close_shortcut {
                    app.hide_main_window();
                    return true;
                }
                let (search_open, menu_open) = (app.search.open, app.row_menu.is_some());
                if search_open {
                    app.close_search(cx);
                } else if menu_open {
                    app.close_row_menu(cx);
                } else {
                    app.hide_main_window();
                }
                true
            });
            if handled {
                cx.stop_propagation();
            }
        });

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
            drag_active: false,
            drag_cancel: 0,
            main_window: None,
            main_window_id: None,
            main_window_handle: None,
            hotkey_label,
            hotkey_error,
            autostart_error: None,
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
            _window_closed: window_closed,
            _escape: escape,
        };
        app.restore_persisted_state();
        // The login item on disk is the truth, so a registration removed by
        // hand cannot leave the switch lying.
        let registered = panban_platform::autostart::is_enabled();
        if app.settings.launch_at_login != registered {
            app.settings.launch_at_login = registered;
            app.persist_settings();
        }
        app.sync_menu();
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
            compact: self.settings.compact,
            locked: self.settings.locked,
            refresh_secs: self.settings.refresh_secs,
            launch_at_login: self.settings.launch_at_login,
            data_source: self.data_source.id().to_string(),
        };
        if let Err(error) = store.save_settings(&settings) {
            warn!(%error, "failed to persist settings");
        }
    }

    /// Writes the current window frame when it changed since the last save.
    pub fn persist_window_if_changed(&mut self) {
        let Some(frame) = self.last_frame else {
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

    pub fn attach_main_window(&mut self, native: NativeWindow, handle: AnyWindowHandle) {
        self.main_window = Some(native);
        self.main_window_id = Some(handle.window_id());
        self.main_window_handle = Some(handle);
        self.apply_settings();
    }

    /// Drops native handles whose GPUI window no longer exists.
    fn window_closed(&mut self, window_id: WindowId) {
        if self.main_window_id == Some(window_id) {
            self.main_window = None;
            self.main_window_id = None;
            self.main_window_handle = None;
            self.last_frame = None;
        }
        if self
            .detail_window
            .is_some_and(|handle| handle.window_id() == window_id)
        {
            self.detail_window = None;
        }
        if self
            .settings_window
            .is_some_and(|handle| handle.window_id() == window_id)
        {
            self.settings_window = None;
        }
    }

    /// Records the latest GPUI window bounds. Persisted later by the quote tick
    /// so dragging does not write SQLite on every pointer move.
    pub fn record_frame(&mut self, bounds: Bounds<Pixels>) {
        self.last_frame = Some(Frame::from_bounds(bounds));
    }

    /// Height that hugs the current content for the active density profile.
    /// The window is always two rows tall; more stocks scroll inside the list.
    pub fn desired_height(&self) -> u32 {
        MainLayout::for_compact(self.settings.compact).window_height()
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
            .status(now_ms(), self.refresh_interval().as_millis() as i64)
    }

    /// Quote cadence chosen in settings, clamped so a bad config cannot make
    /// the app hammer a public endpoint.
    pub fn refresh_interval(&self) -> Duration {
        Duration::from_secs(self.settings.refresh_secs.clamp(1, 60))
    }

    /// Everything the tray menu shows, pushed to the platform layer whenever it
    /// changes. Native menus read it when they open.
    pub fn sync_menu(&self) {
        set_menu_state(MenuState {
            visible: !self.hidden,
            always_on_top: self.settings.always_on_top,
            passthrough: self.settings.passthrough,
            locked: self.settings.locked,
            summary: format!(
                "{} 只 · {}",
                self.watchlist.len(),
                self.feed_status().label()
            ),
            hotkey: self.hotkey_label.clone(),
        });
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
        self.sync_menu();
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

    /// Whether this build can replace itself in place. The settings window
    /// asks before offering an install button it cannot honour.
    pub fn can_self_update() -> bool {
        panban_updater::installer::current().supports_in_place_install()
    }

    /// Downloads the staged update and swaps it in; the caller restarts after.
    pub fn download_and_apply(&mut self, cx: &mut Context<Self>) {
        if !Self::can_self_update() {
            self.update = UpdateStatus::Failed("当前平台暂不支持应用内安装".to_string());
            cx.notify();
            return;
        }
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

    /// Live preview while a slider is dragged: applies to the window but does
    /// not touch SQLite, which would otherwise be one transaction per pointer
    /// move.
    pub fn preview_detail_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.detail_opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        cx.notify();
    }

    pub fn set_detail_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.preview_detail_opacity(opacity, cx);
        self.persist_settings();
    }

    pub fn preview_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.settings.opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        self.apply_settings();
        cx.notify();
    }

    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.preview_opacity(opacity, cx);
        self.persist_settings();
    }

    /// Switches between the compact and standard floating-window profiles and
    /// resizes the live window to the matching logical size.
    pub fn set_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        if self.settings.compact == compact {
            return;
        }
        self.settings.compact = compact;
        self.persist_settings();

        let layout = MainLayout::for_compact(compact);
        let new_size = size(px(layout.width), px(layout.window_height() as f32));
        let Some(handle) = self.main_window_handle else {
            cx.notify();
            return;
        };
        let Ok(current) = handle.update(cx, |_, window, _| window.bounds()) else {
            cx.notify();
            return;
        };
        let displays: Vec<Bounds<Pixels>> = cx
            .displays()
            .iter()
            .map(|display| display.visible_bounds())
            .collect();
        let target = clamp_reopened_bounds(current, new_size, &displays);
        let was_hidden = self.hidden;
        // GPUI has no programmatic window move. Recreate the window at the
        // right-edge-anchored bounds so switching density at the screen edge
        // cannot leave the wider profile half off-screen. Defer it: creating a
        // window updates PanBanApp, which is not allowed inside this update.
        let app = cx.entity();
        cx.defer(move |cx| {
            if let Err(error) = handle.update(cx, |_, window, _| window.remove_window()) {
                warn!(%error, "failed to close the floating window for a density change");
                return;
            }
            if let Err(error) = crate::main_window::open(app.clone(), Some(target), false, cx) {
                warn!(%error, "failed to reopen the floating window after a density change");
            } else if was_hidden {
                app.update(cx, |app, _| app.hide_main_window());
            }
        });
        cx.notify();
    }

    pub fn set_passthrough(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.passthrough = enabled;
        self.apply_settings();
        self.persist_settings();
        self.sync_menu();
        cx.notify();
    }

    /// Drag lock. Kept in settings rather than the window layer: GPUI owns
    /// dragging, the lock is just a guard in the drag handler.
    pub fn set_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        self.settings.locked = locked;
        self.persist_settings();
        self.sync_menu();
        cx.notify();
    }

    pub fn set_refresh_secs(&mut self, secs: u64, cx: &mut Context<Self>) {
        if self.settings.refresh_secs == secs {
            return;
        }
        self.settings.refresh_secs = secs.clamp(1, 60);
        self.persist_settings();
        self.sync_menu();
        cx.notify();
    }

    pub fn set_launch_at_login(&mut self, enabled: bool, cx: &mut Context<Self>) {
        match panban_platform::autostart::set_enabled(enabled) {
            Ok(()) => {
                self.settings.launch_at_login = enabled;
                self.autostart_error = None;
                self.persist_settings();
            }
            Err(error) => {
                warn!(%error, "failed to change launch-at-login");
                self.autostart_error = Some(error);
            }
        }
        cx.notify();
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
        self.sync_menu();
    }

    /// Raises the settings window when it is open, otherwise the floating
    /// window. `App::activate` alone leaves an inactive app's windows ordered
    /// behind the previously frontmost app on macOS.
    fn activate_open_window(&self, cx: &mut Context<Self>) {
        let handle = self.settings_window.or(self.main_window_handle);
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    fn show_main_window(&mut self) {
        if let Some(native) = &self.main_window
            && let Err(error) = native.show()
        {
            error!(%error, "failed to show the window");
        }
        self.hidden = false;
        self.sync_menu();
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

    /// Moves `symbol` into `gap`, where `gap` is the slot before `gap` rows
    /// (0..=len). Returns whether the order changed.
    pub fn move_symbol_to_gap(
        &mut self,
        symbol: &Symbol,
        gap: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(from) = self
            .watchlist
            .items()
            .iter()
            .position(|item| &item.symbol == symbol)
        else {
            return false;
        };
        let len = self.watchlist.len();
        let gap = gap.min(len);
        // Removing the source shifts everything below it up by one slot.
        let to = if from < gap { gap - 1 } else { gap };
        let to = to.min(len.saturating_sub(1));
        if self.watchlist.reorder(from, to) {
            debug!(symbol = %symbol, from, to, "reordered watchlist");
            self.persist_watchlist();
            self.row_menu = None;
            cx.notify();
            true
        } else {
            false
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

    /// Cancels a row drag from the Escape interceptor without hiding the
    /// window. The main window clears its preview on the next observation.
    pub fn request_drag_cancel(&mut self, cx: &mut Context<Self>) {
        self.drag_active = false;
        self.drag_cancel = self.drag_cancel.wrapping_add(1);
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
        // Results belong to the previous query: keeping them would let Enter or
        // a click add a stock the user is no longer looking at while the
        // debounce is still running.
        self.search.hits.clear();
        self.search.error = None;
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

    /// Waits for native UI actions without polling: `next_event` parks the
    /// foreground task and a native callback wakes it, so the GPUI event loop is
    /// woken exactly when an action arrives.
    fn start_event_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let event = events::next_event().await;
                let handled = this
                    .update(cx, |this, cx| this.handle_platform_event(event, cx))
                    .is_ok();
                if !handled {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_platform_event(&mut self, event: PlatformEvent, cx: &mut Context<Self>) {
        match event {
            PlatformEvent::RestoreInteraction => {
                if self.settings.passthrough {
                    self.settings.passthrough = false;
                    self.apply_settings();
                    self.persist_settings();
                    cx.notify();
                }
                self.show_main_window();
                self.activate_open_window(cx);
            }
            PlatformEvent::ShowMainWindow => {
                self.show_main_window();
                self.activate_open_window(cx);
            }
            PlatformEvent::HideMainWindow => self.hide_main_window(),
            PlatformEvent::ToggleMainWindow => {
                if self.hidden {
                    self.show_main_window();
                    self.activate_open_window(cx);
                } else {
                    self.hide_main_window();
                }
            }
            PlatformEvent::ToggleAlwaysOnTop => {
                let enabled = !self.settings.always_on_top;
                self.set_always_on_top(enabled, cx);
            }
            PlatformEvent::TogglePassthrough => {
                let enabled = !self.settings.passthrough;
                self.set_passthrough(enabled, cx);
            }
            PlatformEvent::ToggleLocked => {
                let locked = !self.settings.locked;
                self.set_locked(locked, cx);
            }
            PlatformEvent::CheckForUpdates => self.check_updates(cx),
            PlatformEvent::OpenSettings => {
                // `settings_window::show` re-enters this entity through
                // `Entity::update`, so let the current update unwind first.
                let app = cx.entity();
                cx.defer(move |cx| {
                    if let Err(error) = crate::settings_window::show(app, cx) {
                        warn!(%error, "failed to open settings window");
                    }
                });
            }
            PlatformEvent::Quit => cx.quit(),
        }
    }

    fn start_quote_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut detail_tick = 0u32;
            loop {
                let Some((provider, symbols, hidden, interval)) = this
                    .update(cx, |this, _| {
                        (
                            this.provider.clone(),
                            this.symbols(),
                            this.hidden,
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

/// Whether a persisted window frame still lands on a connected display.
///
/// A frame saved on a monitor the user has unplugged must not reopen the window
/// off-screen; both the floating and the detail window use this check.
pub fn frame_is_reachable(
    window: &panban_storage::StoredWindow,
    displays: &[Bounds<Pixels>],
    min_width: u32,
    min_height: u32,
) -> bool {
    if window.width < min_width || window.height < min_height {
        return false;
    }
    let saved = Bounds::new(
        point(px(window.x as f32), px(window.y as f32)),
        size(px(window.width as f32), px(window.height as f32)),
    );
    displays.iter().any(|display| {
        saved.origin.x < display.origin.x + display.size.width
            && saved.origin.x + saved.size.width > display.origin.x
            && saved.origin.y < display.origin.y + display.size.height
            && saved.origin.y + saved.size.height > display.origin.y
    })
}

/// Keeps the right edge anchored when the density profile changes, then
/// clamps the proposed frame to the display containing the window. Reopening at
/// these bounds is how the app avoids a second native geometry API.
fn clamp_reopened_bounds(
    current: Bounds<Pixels>,
    new_size: Size<Pixels>,
    displays: &[Bounds<Pixels>],
) -> Bounds<Pixels> {
    let center_x = f32::from(current.origin.x) + f32::from(current.size.width) * 0.5;
    let center_y = f32::from(current.origin.y) + f32::from(current.size.height) * 0.5;
    let display = displays
        .iter()
        .find(|display| {
            center_x >= f32::from(display.origin.x)
                && center_x <= f32::from(display.origin.x + display.size.width)
                && center_y >= f32::from(display.origin.y)
                && center_y <= f32::from(display.origin.y + display.size.height)
        })
        .or_else(|| displays.first());

    let proposed_x = f32::from(current.origin.x + current.size.width) - f32::from(new_size.width);
    let proposed_y = f32::from(current.origin.y);
    let Some(display) = display else {
        return Bounds::new(point(px(proposed_x), px(proposed_y)), new_size);
    };

    let margin = 28.0;
    let min_x = f32::from(display.origin.x) + margin;
    let max_x =
        f32::from(display.origin.x + display.size.width) - f32::from(new_size.width) - margin;
    let min_y = f32::from(display.origin.y) + margin;
    let max_y =
        f32::from(display.origin.y + display.size.height) - f32::from(new_size.height) - margin;
    Bounds::new(
        point(
            px(proposed_x.clamp(min_x, max_x.max(min_x))),
            px(proposed_y.clamp(min_y, max_y.max(min_y))),
        ),
        new_size,
    )
}

#[cfg(test)]
mod tests {
    use super::{Frame, clamp_reopened_bounds};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn density_toggle_keeps_the_right_edge_inside_the_display() {
        let display = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let compact = Bounds::new(point(px(1742.0), px(58.0)), size(px(150.0), px(126.0)));
        let standard = clamp_reopened_bounds(compact, size(px(248.0), px(162.0)), &[display]);
        assert_eq!(f32::from(standard.origin.x), 1644.0);
        assert_eq!(f32::from(standard.origin.y), 58.0);
        let back = clamp_reopened_bounds(standard, size(px(150.0), px(126.0)), &[display]);
        assert_eq!(f32::from(back.origin.x), 1742.0);
    }

    #[test]
    fn frame_rounds_gpui_bounds_to_logical_points() {
        let frame = Frame::from_bounds(Bounds::new(
            point(px(-12.4), px(18.6)),
            size(px(248.2), px(0.0)),
        ));
        assert_eq!(
            frame,
            Frame {
                x: -12,
                y: 19,
                width: 248,
                height: 1,
            }
        );
    }
}
