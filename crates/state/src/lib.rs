//! PanBan's application state, independent of the view modules.
//!
//! One entity owns everything the app remembers, split by domain:
//!
//! * [`quotes`] — the poll loop, feed health and the data-source switch;
//! * [`watchlist`] — rows, ordering, selection and the search that adds them;
//! * [`detail`] — the selected symbol, its tab and the two loaded series;
//! * [`settings`] — what the user can change and what must survive a restart;
//! * [`shell`] — native window handles, the remembered frame, and the requests
//!   the view performs because the state may not open a window;
//! * [`update`] — the update channel's application side.
//!
//! `panban-ui` renders it; only this crate talks to a `MarketData` provider or
//! to SQLite, so a view cannot grow its own I/O. GPUI appears here only as the
//! entity/executor mechanism (`Context`, `cx.spawn`).

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::clock::{self, SessionState, now_ms};
use panban_core::{DataSource, FeedHealth, MarketData, QuoteBook, SearchHit};
use panban_platform::events::{self, PlatformEvent};
use panban_platform::hotkey::{Hotkey, HotkeyHandle};
use panban_platform::tray::TrayHandle;
use panban_storage::{DesktopStore, Store, StoredWindow};
use panban_watchlist::{Symbol, Watchlist};
use tracing::warn;

mod detail;
mod quotes;
mod settings;
mod shell;

use shell::Shell;
mod update;
mod watchlist;

pub use detail::{DetailState, DetailTab, LoadState};
pub use update::UpdateStatus;

/// Default quote polling cadence while the window is visible.
const DEFAULT_REFRESH_SECS: u64 = 3;
/// Cadence the user can pick in settings.
pub const REFRESH_CHOICES: [u64; 4] = [3, 5, 10, 30];
/// A hidden widget polls at most this slowly, whatever the chosen cadence.
const HIDDEN_REFRESH_SECS: u64 = 15;

/// A window-level action the state cannot perform itself.
///
/// The view drains these after a notification, in push order, and performs each
/// one through `cx.defer`. Draining is a pure dequeue, so the window work lands
/// on the next effect pass and no request can observe another one's result; the
/// queue order is therefore not load-bearing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiRequest {
    /// The floating window's density profile changed; rebuild it.
    RecreateMainWindow,
    /// The tray asked for the settings panel.
    OpenSettings,
    /// Something asked for the add-a-stock palette; only a view can open it.
    OpenSearch,
}

/// Builds the transport for a data source. Kept as a closure so `core` never
/// depends on a provider and the UI can swap sources at runtime.
pub type ProviderFactory = Arc<dyn Fn(DataSource) -> Option<Arc<dyn MarketData>>>;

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

/// The three looks the watchlist can wear.
///
/// A style is a whole palette, not a colour knob: each one answers "how loud is
/// this widget" differently, and nothing else about the layout changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisplayStyle {
    /// A-share convention at full saturation: red up, green down.
    Standard,
    /// The same convention drained of saturation; the price goes neutral.
    #[default]
    Discreet,
    /// No hue at all: the sign carries the direction.
    Minimal,
}

impl DisplayStyle {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Discreet, Self::Minimal];

    pub fn id(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Discreet => "discreet",
            Self::Minimal => "minimal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "标准",
            Self::Discreet => "低调",
            Self::Minimal => "极简",
        }
    }

    /// An unknown id (older or newer build) falls back to the default.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.id() == id)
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
    /// Palette for prices and changes.
    pub display_style: DisplayStyle,
    /// Width the user last used in the compact and the standard profile.
    pub compact_width: f32,
    pub standard_width: f32,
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
            display_style: DisplayStyle::default(),
            compact_width: 150.0,
            standard_width: 248.0,
            launch_at_login: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct SearchState {
    pub query: String,
    pub hits: Vec<SearchHit>,
    pub loading: bool,
    pub error: Option<String>,
    /// Drops out-of-order responses.
    pub generation: u64,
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
    /// True while a watchlist row drag is in flight. Escape must cancel the
    /// drag instead of hiding the window: hiding during GPUI's drag session
    /// leaves the preview and hit-testing stuck.
    pub drag_active: bool,
    /// Incremented when Escape asks the main window to cancel the active drag.
    pub drag_cancel: u64,
    /// The adopted windows, the remembered frame and the requests the view has
    /// to perform. One value, so a native handle cannot outlive its GPUI window.
    shell: Shell,
    /// Last local-storage failure. Kept visible because later successful writes
    /// cannot prove that earlier user changes were not lost.
    pub storage_error: Option<String>,
    pub hotkey_label: String,
    pub hotkey_error: Option<String>,
    /// Last launch-at-login failure, surfaced in settings.
    pub autostart_error: Option<String>,
    pub cli_registration: Option<panban_platform::cli_install::CliRegistration>,
    pub cli_message: Option<String>,
    pub last_update_label: String,
    pub session: SessionState,
    pub stored_main_window: Option<StoredWindow>,
    pub stored_detail_window: Option<StoredWindow>,
    store: Option<Store>,
    pub(crate) client: Option<panban_client::Client>,
    pub(crate) desktop: Option<DesktopStore>,
    pub(crate) watchlist_revision: u64,
    quote_subscription_task: Option<Task<()>>,
    storage_write_blocked: bool,
    profile_initialized: bool,
    window_save_task: Option<Task<()>>,
    last_intraday_cache: Option<(Symbol, i64)>,
    _hotkey: Option<HotkeyHandle>,
    _tray: Option<TrayHandle>,
    _window_closed: Subscription,
    _on_quit: Subscription,
    _escape: Subscription,
}

impl PanBanApp {
    /// Builds the state, installs the native entry points, and starts the two
    /// poll loops. A test builds through [`Self::assemble`], which stops after
    /// the state.
    pub fn new(
        client: panban_client::Client,
        desktop: Option<DesktopStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let remote =
            Arc::new(panban_client::RemoteMarketData::new(client.clone())) as Arc<dyn MarketData>;
        let factory: ProviderFactory = Arc::new(move |_| Some(remote.clone()));
        let mut app = Self::assemble(factory, None, cx);
        app.client = Some(client);
        app.desktop = desktop;
        app.storage_error = if app.desktop.is_some() {
            None
        } else {
            Some("Desktop 配置不可用，本次运行不会保存窗口与桌面设置".into())
        };
        app.restore_desktop_state();
        match panban_platform::autostart::registration_state() {
            panban_platform::autostart::RegistrationState::Current => {
                app.settings.launch_at_login = true;
            }
            panban_platform::autostart::RegistrationState::Disabled => {
                app.settings.launch_at_login = false;
            }
            panban_platform::autostart::RegistrationState::Other => {
                let enabled = app.settings.launch_at_login;
                if let Err(error) = panban_platform::autostart::set_enabled(enabled) {
                    app.autostart_error = Some(error);
                }
            }
        }
        app.persist_settings();
        app.sync_menu();
        app.refresh_cli_registration();
        app.install_platform();
        app.start_event_loop(cx);
        app.start_quote_loop(cx);
        app.start_chart_loop(cx);
        app
    }

    /// Everything [`Self::new`] does except the parts that need a real desktop:
    /// the tray, the global hotkey and the two forever loops.
    fn assemble(
        provider_factory: ProviderFactory,
        store: Option<Store>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut storage_error = store
            .is_none()
            .then(|| "本地数据库不可用，本次运行不会保存自选股与设置".to_string());
        let mut storage_write_blocked = false;
        let stored_settings = store
            .as_ref()
            .and_then(|store| match store.load_settings() {
                Ok(settings) => Some(settings),
                Err(error) => {
                    warn!(%error, "failed to load settings");
                    storage_error = Some(format!("读取本地设置失败：{error}"));
                    storage_write_blocked = true;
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
                display_style: DisplayStyle::from_id(&stored.display_style).unwrap_or_default(),
                compact_width: stored.compact_width,
                standard_width: stored.standard_width,
                launch_at_login: stored.launch_at_login,
            })
            .unwrap_or_default();

        let hotkey_label = Hotkey::default().to_string();

        let weak = cx.weak_entity();
        let window_closed = cx.on_window_closed(move |cx, window_id| {
            let _ = weak.update(cx, |app, _| app.window_closed(window_id));
        });
        let on_quit = cx.on_app_quit(|app, _| {
            app.persist_window_if_changed();
            async move {}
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
                if app.shell.main_id() != Some(window_id) {
                    return false;
                }
                if app.drag_active {
                    app.request_drag_cancel(cx);
                    return true;
                }
                if close_shortcut {
                    app.hide_main_window(cx);
                    return true;
                }
                // Nothing in this window is modal any more: the search palette
                // and the settings panel are their own windows and handle their
                // own Escape.
                app.hide_main_window(cx);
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
            drag_active: false,
            drag_cancel: 0,
            shell: Shell::default(),
            hotkey_label,
            hotkey_error: None,
            autostart_error: None,
            cli_registration: None,
            cli_message: None,
            last_update_label: "--:--:--".to_string(),
            session: clock::session_state(now),
            stored_main_window: None,
            stored_detail_window: None,
            store,
            client: None,
            desktop: None,
            watchlist_revision: 0,
            quote_subscription_task: None,
            storage_write_blocked,
            profile_initialized: stored_settings
                .as_ref()
                .is_some_and(|stored| stored.profile_initialized),
            window_save_task: None,
            last_intraday_cache: None,
            storage_error,
            _hotkey: None,
            _tray: None,
            _window_closed: window_closed,
            _on_quit: on_quit,
            _escape: escape,
        };
        let restored = app.restore_persisted_state();
        if restored && app.storage_error.is_none() && !app.profile_initialized {
            let watchlist_ready = if app.watchlist.is_empty() && app.stored_main_window.is_none() {
                app.seed_demo_watchlist();
                app.persist_watchlist()
            } else {
                true
            };
            if watchlist_ready {
                app.profile_initialized = true;
                app.persist_settings();
            }
        }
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
        // The chart pane is always visible, so start on the first stock.
        if app.detail.symbol.is_none()
            && let Some(first) = app.watchlist.items().first().cloned()
        {
            app.open_detail(first.symbol, cx);
        }
        app
    }

    /// Installs the native entry points: the menu-bar/notification-area item and
    /// the global hotkey.
    ///
    /// Both degrade to a warning, because a missing tray item or a shortcut
    /// another app already owns must not stop the window from opening; settings
    /// surfaces the shortcut failure from `hotkey_error`.
    fn install_platform(&mut self) {
        self._tray = match TrayHandle::install() {
            Ok(tray) => Some(tray),
            Err(error) => {
                warn!(%error, "menu-bar entry unavailable");
                None
            }
        };
        self._hotkey = match HotkeyHandle::register(Hotkey::default(), || {
            events::push(PlatformEvent::RestoreInteraction);
        }) {
            Ok(handle) => Some(handle),
            Err(error) => {
                warn!(%error, "global hotkey unavailable");
                None
            }
        };
        self.hotkey_error = self
            ._hotkey
            .is_none()
            .then(|| "快捷键注册失败，请用菜单栏恢复交互".to_string());
    }

    /// Records where the detail window sits, in memory, so reopening it for
    /// another stock keeps the place. The write itself waits for the tick.
    pub fn remember_detail_frame(&mut self, frame: Frame) {
        self.stored_detail_window = Some(StoredWindow {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        });
        self.shell.remember_detail_frame(frame);
    }

    fn schedule_window_save(&mut self, cx: &mut Context<Self>) {
        self.window_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(750))
                .await;
            let _ = this.update(cx, |app, _| app.persist_window_if_changed());
        }));
    }

    pub fn record_detail_frame(&mut self, frame: Frame, cx: &mut Context<Self>) {
        self.remember_detail_frame(frame);
        self.schedule_window_save(cx);
    }

    /// Saves the detail window geometry now, on close.
    pub fn persist_detail_frame(&mut self, frame: Frame) {
        self.remember_detail_frame(frame);
        if let Some(frame) = self.shell.unsaved_detail_frame()
            && self.save_window("detail", frame)
        {
            self.shell.mark_detail_frame_saved(frame);
        }
    }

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
                self.show_main_window(cx);
                self.activate_open_window(cx);
            }
            PlatformEvent::ShowMainWindow => {
                self.show_main_window(cx);
                self.activate_open_window(cx);
            }
            PlatformEvent::HideMainWindow => self.hide_main_window(cx),
            PlatformEvent::ToggleMainWindow => {
                if self.shell.is_hidden() {
                    self.show_main_window(cx);
                    self.activate_open_window(cx);
                } else {
                    self.hide_main_window(cx);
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
            PlatformEvent::OpenSearch => {
                self.show_main_window(cx);
                self.activate_open_window(cx);
                self.open_search(cx);
            }
            PlatformEvent::OpenSettings => {
                self.shell.request(UiRequest::OpenSettings);
                cx.notify();
            }
            PlatformEvent::Quit => cx.quit(),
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

#[cfg(test)]
mod tests;
