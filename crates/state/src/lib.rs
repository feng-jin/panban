//! PanBan's application state, independent of the view modules.
//!
//! One entity owns everything the app remembers, split by domain:
//!
//! * [`quotes`] — the daemon subscription, feed health and data-source switch;
//! * [`watchlist`] — rows, ordering, selection and the search that adds them;
//! * [`detail`] — the selected symbol, its tab and the two loaded series;
//! * [`settings`] — what the user can change and what must survive a restart;
//! * [`shell`] — native window handles, the remembered frame, and the requests
//!   the view performs because the state may not open a window;
//! * [`update`] — the update channel's application side.
//!
//! `panban-ui` renders it; this crate is the only Desktop owner of the daemon
//! client and `DesktopStore`, so a view cannot grow its own I/O. GPUI appears
//! here only as the entity/executor mechanism (`Context`, `cx.spawn`).

use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::clock::{self, SessionState, now_ms};
use panban_core::{DEFAULT_REFRESH_SECS, DataSource, FeedHealth, QuoteBook, SearchHit};
use panban_platform::events::{self, PlatformEvent};
use panban_platform::hotkey::{Hotkey, HotkeyHandle};
use panban_platform::tray::TrayHandle;
use panban_watchlist::Watchlist;
use tracing::warn;

mod desktop;
mod detail;
mod quotes;
mod settings;
mod shell;

use shell::Shell;
mod update;
mod watchlist;

pub use desktop::{DesktopSettings, DesktopStore, MAX_OPACITY, MIN_OPACITY, StoredWindow};
pub use detail::{DetailState, DetailTab, LoadState};
pub use update::{UpdateStatus, cleanup_update_leftovers};

/// Cadence the user can pick in settings.
pub const REFRESH_CHOICES: [u64; 4] = [3, 5, 10, 30];
/// A hidden widget polls at most this slowly, whatever the chosen cadence.
const HIDDEN_REFRESH_SECS: u64 = 15;

/// Exactly one of these may be opening or visible alongside the watchlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelKind {
    Search,
    Detail,
    Settings,
    Menu,
    Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsPage {
    #[default]
    General,
    Appearance,
    Feed,
    About,
}

/// Window operations carried out by the view, including when the main window is hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiRequest {
    ClosePanel(AnyWindowHandle),
    /// The floating window's density profile changed; rebuild it.
    RecreateMainWindow,
    /// The tray asked for the settings panel.
    OpenSettings,
    /// The tray's Check for updates item: show the About page, where update
    /// progress is rendered.
    OpenSettingsAbout,
    /// Something asked for the add-a-stock palette; only a view can open it.
    OpenSearch,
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

/// The three looks the watchlist can wear.
///
/// A style is a whole palette, not a colour knob: each one answers "how loud is
/// this widget" differently, and nothing else about the layout changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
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

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "标准",
            Self::Discreet => "低调",
            Self::Minimal => "极简",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub always_on_top: bool,
    pub opacity: f32,
    pub passthrough: bool,
    /// Narrow two-line rows. The wider profile uses one line per stock.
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
            compact: false,
            locked: false,
            refresh_secs: DEFAULT_REFRESH_SECS,
            display_style: DisplayStyle::default(),
            compact_width: 150.0,
            standard_width: 192.0,
            launch_at_login: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct SearchState {
    pub query: String,
    pub hits: Vec<SearchHit>,
    pub loading: bool,
    /// Failure of the search request itself, shown in the palette. Watchlist
    /// write failures live in `PanBanApp::watchlist_error` instead.
    pub error: Option<String>,
    /// Drops out-of-order responses.
    pub generation: u64,
}

#[derive(Default)]
struct SharedState {
    source: DataSource,
    capabilities: panban_protocol::SourceCapabilities,
    mock: bool,
    revision: u64,
}

#[derive(Default)]
struct ConnectionState {
    watchlist_loaded: bool,
    error: Option<String>,
    instance_id: Option<String>,
    sequence: u64,
}

struct QuoteState {
    book: QuoteBook,
    missing: std::collections::HashSet<panban_watchlist::Symbol>,
    health: FeedHealth,
    fetched_at: Option<i64>,
    stale: bool,
    last_update_label: String,
    session: SessionState,
}

impl QuoteState {
    fn new(now: i64) -> Self {
        Self {
            book: QuoteBook::default(),
            missing: Default::default(),
            health: FeedHealth {
                market_open: clock::is_market_open(now),
                ..Default::default()
            },
            fetched_at: None,
            stale: false,
            last_update_label: "--:--:--".into(),
            session: clock::session_state(now),
        }
    }
}

pub struct PanBanApp {
    shared: SharedState,
    connection: ConnectionState,
    quote: QuoteState,
    /// Last failed attempt to switch sources, shown in settings.
    pub source_error: Option<String>,
    pub window_error: Option<String>,
    pub watchlist: Watchlist,
    pub settings: AppSettings,
    /// Independent opacity for the detail window.
    pub detail_opacity: f32,
    pub update: UpdateStatus,
    pub search: SearchState,
    /// Last failed watchlist write (add, remove, reorder, undo), shown by the
    /// floating window itself. Search failures stay in `search.error`: the
    /// palette may be closed when a write fails.
    pub watchlist_error: Option<String>,
    last_removed: Option<watchlist::RemovedWatchItem>,
    undo_generation: u64,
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
    /// Set while the first daemon snapshot after an update is being checked.
    /// The old bundle is removed only after a daemon with this app's version
    /// has opened the database and returned that snapshot.
    pub(crate) update_cleanup_confirmed: bool,
    pub hotkey_label: String,
    pub hotkey_error: Option<String>,
    /// Tray/menu-bar install failure, shown beside the shortcut status.
    pub tray_error: Option<String>,
    /// Last launch-at-login failure, surfaced in settings.
    pub autostart_error: Option<String>,
    pub cli_registration: Option<panban_platform::cli_install::CliRegistration>,
    pub cli_message: Option<String>,
    pub cli_error: Option<String>,
    /// Last page requested for the settings window. The view mirrors this so
    /// an already-open window can switch pages without being recreated.
    pub settings_page: SettingsPage,
    pub stored_main_window: Option<StoredWindow>,
    pub stored_detail_window: Option<StoredWindow>,
    pub stored_settings_window: Option<StoredWindow>,
    pub(crate) client: panban_client::Client,
    pub(crate) desktop: Option<DesktopStore>,
    /// Set when another process removed `desktop.json` while this instance was
    /// running. Persisting the in-memory copy would resurrect a reset profile.
    pub(crate) desktop_reset: bool,
    /// Monotonic token for daemon-backed settings writes so an older response
    /// cannot overwrite the newest choice or restart the quote subscription.
    shared_write_generation: u64,
    opacity_previewed: bool,
    detail_opacity_previewed: bool,
    pub(crate) watchlist_revision: u64,
    quote_subscription_task: Option<Task<()>>,
    window_save_task: Option<Task<()>>,
    _hotkey: Option<HotkeyHandle>,
    _tray: Option<TrayHandle>,
    _window_closed: Subscription,
    _on_quit: Subscription,
    _escape: Subscription,
}

impl PanBanApp {
    pub fn data_source(&self) -> DataSource {
        self.shared.source
    }

    pub fn quotes(&self) -> &QuoteBook {
        &self.quote.book
    }

    pub fn connection_error(&self) -> Option<&str> {
        self.connection.error.as_deref()
    }

    pub fn watchlist_loaded(&self) -> bool {
        self.connection.watchlist_loaded
    }

    pub fn last_update_label(&self) -> &str {
        &self.quote.last_update_label
    }

    pub fn session(&self) -> SessionState {
        self.quote.session
    }

    /// The label to show next to the quote status. During a weekday closure
    /// inferred from provider data, the wall clock still says "交易中" but the
    /// honest label is the exchange being closed.
    pub fn session_label(&self) -> &'static str {
        let session = self.quote.session;
        if session.is_open() && !self.quote.health.market_open {
            "休市"
        } else {
            session.label()
        }
    }

    /// Builds the single daemon-backed state, then installs native entry points
    /// and starts the subscription loops.
    pub fn new(
        client: panban_client::Client,
        desktop: Option<DesktopStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut app = Self::assemble(client, desktop, cx);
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

    /// Builds the same production state without native entry points or forever
    /// loops, so headless tests exercise the daemon-backed composition too.
    fn assemble(
        client: panban_client::Client,
        desktop: Option<DesktopStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let storage_error = desktop
            .is_none()
            .then(|| "Desktop 配置不可用，本次运行不会保存窗口与桌面设置".to_string());
        let hotkey_label = Hotkey::default().to_string();

        let weak = cx.weak_entity();
        let window_closed = cx.on_window_closed(move |cx, window_id| {
            let _ = weak.update(cx, |app, cx| {
                app.window_closed(window_id);
                cx.notify();
            });
        });
        let on_quit = cx.on_app_quit(|app, _| {
            app.commit_previews();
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
                if !close_shortcut && app.panel_kind().is_some() {
                    app.dismiss_panel(cx);
                    return true;
                }
                app.hide_main_window(cx);
                true
            });
            if handled {
                cx.stop_propagation();
            }
        });

        let now = now_ms();
        let mut app = Self {
            shared: SharedState::default(),
            connection: ConnectionState::default(),
            quote: QuoteState::new(now),
            source_error: None,
            window_error: None,
            watchlist: Watchlist::default(),
            settings: AppSettings::default(),
            update: UpdateStatus::Idle,
            detail_opacity: 1.0,
            search: SearchState::default(),
            watchlist_error: None,
            last_removed: None,
            undo_generation: 0,
            detail: DetailState::default(),
            drag_active: false,
            drag_cancel: 0,
            shell: Shell::default(),
            hotkey_label,
            hotkey_error: None,
            tray_error: None,
            autostart_error: None,
            cli_registration: None,
            cli_message: None,
            cli_error: None,
            settings_page: SettingsPage::default(),
            stored_main_window: None,
            stored_detail_window: None,
            stored_settings_window: None,
            client,
            desktop,
            desktop_reset: false,
            shared_write_generation: 0,
            opacity_previewed: false,
            detail_opacity_previewed: false,
            watchlist_revision: 0,
            quote_subscription_task: None,
            window_save_task: None,
            storage_error,
            update_cleanup_confirmed: false,
            _hotkey: None,
            _tray: None,
            _window_closed: window_closed,
            _on_quit: on_quit,
            _escape: escape,
        };
        app.restore_desktop_state();
        app.sync_menu();
        app
    }

    /// Installs the native entry points: the menu-bar/notification-area item and
    /// the global hotkey.
    ///
    /// Both degrade to a warning, because a missing tray item or a shortcut
    /// another app already owns must not stop the window from opening; settings
    /// surfaces the shortcut failure from `hotkey_error`.
    fn install_platform(&mut self) {
        self._hotkey = match HotkeyHandle::register(Hotkey::default(), || {
            events::push(PlatformEvent::ToggleMainWindow);
        }) {
            Ok(handle) => Some(handle),
            Err(error) => {
                warn!(%error, "global hotkey unavailable");
                None
            }
        };
        // The tray reads the shortcut hint when it installs its tooltip.
        self.sync_menu();
        self._tray = match TrayHandle::install() {
            Ok(tray) => Some(tray),
            Err(error) => {
                warn!(%error, "menu-bar entry unavailable");
                self.tray_error = Some(format!("托盘入口不可用：{error}"));
                None
            }
        };
        self.hotkey_error = self._hotkey.is_none().then(|| {
            if self._tray.is_some() {
                "快捷键不可用，请从托盘显示或收起".to_owned()
            } else {
                "快捷键和托盘均不可用，已禁用穿透".to_owned()
            }
        });
        self.sync_menu();
    }

    /// Remember the user's chart size. Reopening anchors it to the watchlist.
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

    pub fn record_settings_frame(&mut self, frame: Frame, cx: &mut Context<Self>) {
        self.stored_settings_window = Some(StoredWindow {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        });
        self.shell.remember_settings_frame(frame);
        self.schedule_window_save(cx);
    }

    pub fn persist_settings_frame(&mut self, frame: Frame) {
        self.stored_settings_window = Some(StoredWindow {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        });
        self.shell.remember_settings_frame(frame);
        if let Some(frame) = self.shell.unsaved_settings_frame()
            && self.save_window("settings", frame)
        {
            self.shell.mark_settings_frame_saved(frame);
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
            PlatformEvent::RestoreInteraction | PlatformEvent::ShowMainWindow => {
                self.dismiss_panel(cx);
                self.show_main_window(cx);
            }
            PlatformEvent::HideMainWindow => self.hide_main_window(cx),
            PlatformEvent::ToggleMainWindow => {
                if self.shell.any_visible() {
                    self.hide_main_window(cx);
                } else {
                    self.show_main_window(cx);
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
            PlatformEvent::CheckForUpdates => {
                self.shell.request(UiRequest::OpenSettingsAbout);
                self.check_updates(cx);
                cx.notify();
            }
            PlatformEvent::OpenSearch => self.open_search_from_command(cx),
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
    window: &StoredWindow,
    displays: &[Bounds<Pixels>],
    min_width: u32,
    min_height: u32,
) -> bool {
    if window.width < min_width || window.height < min_height {
        return false;
    }
    // A one-pixel intersection is still "reachable" geometrically but is not
    // usable: the title strip may be off-screen and the user cannot grab the
    // window. Require at least a usable horizontal slice and the whole top
    // drag strip to be inside one display.
    const MIN_VISIBLE_WIDTH: f32 = 80.0;
    const TITLE_BAR_HEIGHT: f32 = 24.0;
    let x = window.x as f32;
    let y = window.y as f32;
    let width = window.width as f32;
    let height = window.height as f32;
    let visible_width = MIN_VISIBLE_WIDTH.min(width);
    let title_height = TITLE_BAR_HEIGHT.min(height);
    displays.iter().any(|display| {
        let display_x = f32::from(display.origin.x);
        let display_y = f32::from(display.origin.y);
        let display_right = display_x + f32::from(display.size.width);
        let display_bottom = display_y + f32::from(display.size.height);
        let overlap = (x + width).min(display_right) - x.max(display_x);
        overlap >= visible_width && y >= display_y && y + title_height <= display_bottom
    })
}

#[cfg(test)]
mod tests;
