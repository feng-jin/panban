//! Settings, persistence and the tray snapshot: everything the user can change
//! and everything that has to survive a restart.
//!
//! The settings window calls the setters; they keep live state, native window
//! attributes, SQLite and the tray snapshot in sync where each applies.

use gpui_kit::prelude::*;
use panban_platform::tray::{MenuState, set_menu_state};
use panban_storage::{DesktopSettings, MAX_OPACITY, MIN_OPACITY, StoredSettings};
use panban_watchlist::Watchlist;
use tracing::warn;

use crate::{AppSettings, DisplayStyle, PanBanApp, UiRequest};

impl PanBanApp {
    /// Loads persistent state and reports whether first-run initialization may
    /// safely write defaults. A failed read must never be treated as empty data.
    pub(crate) fn restore_persisted_state(&mut self) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        let mut complete = true;
        match store.load_watchlist() {
            Ok(items) if !items.is_empty() => {
                self.watchlist = Watchlist::new(items);
            }
            Ok(_) => {}
            Err(error) => {
                warn!(%error, "failed to load the watchlist");
                self.storage_error = Some(format!("读取本地自选股失败：{error}"));
                self.storage_write_blocked = true;
                complete = false;
            }
        }
        match store.load_window("main") {
            Ok(window) => self.stored_main_window = window,
            Err(error) => {
                warn!(%error, "failed to load window state");
                self.storage_error = Some(format!("读取窗口位置失败：{error}"));
                self.storage_write_blocked = true;
                complete = false;
            }
        }
        match store.load_window("detail") {
            Ok(window) => self.stored_detail_window = window,
            Err(error) => {
                warn!(%error, "failed to load detail window state");
                self.storage_error = Some(format!("读取详情窗口位置失败：{error}"));
                self.storage_write_blocked = true;
                complete = false;
            }
        }
        complete
    }

    pub(crate) fn restore_desktop_state(&mut self) {
        let Some(desktop) = &self.desktop else {
            return;
        };
        let settings = desktop.settings().clone();
        self.settings = AppSettings {
            always_on_top: settings.always_on_top,
            opacity: settings.opacity,
            passthrough: false,
            compact: settings.compact,
            locked: settings.locked,
            refresh_secs: self.settings.refresh_secs,
            display_style: DisplayStyle::from_id(&settings.display_style).unwrap_or_default(),
            compact_width: settings.compact_width,
            standard_width: settings.standard_width,
            launch_at_login: settings.launch_at_login,
        };
        self.detail_opacity = settings.detail_opacity;
        self.stored_main_window = desktop.load_window("main");
        self.stored_detail_window = desktop.load_window("detail");
        if settings.passthrough {
            self.settings.passthrough = false;
            self.persist_settings();
        }
    }

    fn desktop_settings(&self) -> DesktopSettings {
        DesktopSettings {
            always_on_top: self.settings.always_on_top,
            opacity: self.settings.opacity,
            detail_opacity: self.detail_opacity,
            passthrough: self.settings.passthrough,
            compact: self.settings.compact,
            locked: self.settings.locked,
            display_style: self.settings.display_style.id().into(),
            compact_width: self.settings.compact_width,
            standard_width: self.settings.standard_width,
            launch_at_login: self.settings.launch_at_login,
        }
    }

    pub fn persist_settings(&mut self) -> bool {
        let settings = self.desktop_settings();
        if let Some(desktop) = self.desktop.as_mut() {
            return match desktop.save_settings(&settings) {
                Ok(()) => true,
                Err(error) => {
                    warn!(%error, "failed to persist desktop settings");
                    self.storage_error = Some(format!("保存 Desktop 设置失败：{error}"));
                    false
                }
            };
        }
        if self.storage_write_blocked {
            self.storage_error.get_or_insert_with(|| {
                "本地数据读取失败，本次运行已停止写入以避免覆盖旧数据".to_string()
            });
            return false;
        }
        let Some(store) = &mut self.store else {
            self.storage_error.get_or_insert_with(|| {
                "本地数据库不可用，本次运行不会保存自选股与设置".to_string()
            });
            return false;
        };
        let settings = StoredSettings {
            always_on_top: self.settings.always_on_top,
            opacity: self.settings.opacity,
            passthrough: self.settings.passthrough,
            detail_opacity: self.detail_opacity,
            compact: self.settings.compact,
            locked: self.settings.locked,
            refresh_secs: self.settings.refresh_secs,
            display_style: self.settings.display_style.id().to_string(),
            compact_width: self.settings.compact_width,
            standard_width: self.settings.standard_width,
            launch_at_login: self.settings.launch_at_login,
            profile_initialized: self.profile_initialized,
            data_source: self.data_source.id().to_string(),
        };
        match store.save_settings(&settings) {
            Ok(()) => true,
            Err(error) => {
                warn!(%error, "failed to persist settings");
                self.storage_error = Some(format!("保存本地设置失败：{error}"));
                false
            }
        }
    }

    pub fn sync_menu(&self) {
        let status = self.feed_status();
        let status_label =
            if status == panban_core::FeedStatus::Closed && !self.watchlist.is_empty() {
                self.session.label()
            } else {
                status.label()
            };
        set_menu_state(MenuState {
            visible: !self.shell.is_hidden(),
            always_on_top: self.settings.always_on_top,
            passthrough: self.settings.passthrough,
            locked: self.settings.locked,
            summary: format!("{} 只 · {}", self.watchlist.len(), status_label),
            hotkey: self.hotkey_label.clone(),
        });
    }

    /// Applies changed native window attributes. Called after relevant settings change.
    pub fn apply_settings(&mut self) {
        self.shell.apply(&self.settings);
    }

    /// The watchlist palette. Nothing native to apply: the views repaint.
    pub fn set_display_style(&mut self, style: crate::DisplayStyle, cx: &mut Context<Self>) {
        if self.settings.display_style == style {
            return;
        }
        self.settings.display_style = style;
        self.persist_settings();
        cx.notify();
    }

    pub fn set_always_on_top(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.always_on_top = enabled;
        self.apply_settings();
        self.persist_settings();
        self.sync_menu();
        cx.notify();
    }

    /// Legible opacity range, so a view never needs the storage crate for it.
    pub fn opacity_bounds() -> (f32, f32) {
        (MIN_OPACITY, MAX_OPACITY)
    }

    /// Live preview while a slider is dragged: applies to the window but does
    /// not touch SQLite, which would otherwise be one transaction per pointer
    /// move.
    pub fn preview_detail_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        if !opacity.is_finite() {
            return;
        }
        self.detail_opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        cx.notify();
    }

    pub fn set_detail_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.preview_detail_opacity(opacity, cx);
        self.persist_settings();
    }

    pub fn preview_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        if !opacity.is_finite() {
            return;
        }
        self.settings.opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        self.apply_settings();
        cx.notify();
    }

    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.preview_opacity(opacity, cx);
        self.persist_settings();
    }

    /// Switches between the compact and standard floating-window profiles.
    ///
    /// `Window::resize` cannot also preserve the right-edge anchor because this
    /// GPUI version has no public origin setter, so the view rebuilds the window.
    pub fn set_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        if self.settings.compact == compact {
            return;
        }
        // Remember the width the user had in the profile being left before the
        // flag flips, so switching back restores it instead of the preset.
        if let Some(frame) = self.shell.frame() {
            let width = frame.width as f32;
            if self.settings.compact {
                self.settings.compact_width = width;
            } else {
                self.settings.standard_width = width;
            }
        }
        self.settings.compact = compact;
        self.persist_settings();
        self.shell.request(UiRequest::RecreateMainWindow);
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
        if let Some(client) = self.client.clone() {
            let seconds = self.settings.refresh_secs;
            cx.spawn(async move |this, cx| {
                let result = client.set_refresh_secs(seconds).await;
                let _ = this.update(cx, |app, cx| match result {
                    Ok(settings) => {
                        app.settings.refresh_secs = settings.refresh_secs;
                        app.restart_quote_subscription(cx);
                    }
                    Err(error) => {
                        app.source_error = Some(error.message);
                    }
                });
            })
            .detach();
        } else {
            self.persist_settings();
        }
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

    pub fn reset_general_settings(&mut self, cx: &mut Context<Self>) {
        let defaults = AppSettings::default();
        self.set_always_on_top(defaults.always_on_top, cx);
        self.set_passthrough(defaults.passthrough, cx);
        if self.settings.launch_at_login != defaults.launch_at_login {
            self.set_launch_at_login(defaults.launch_at_login, cx);
        }
        self.set_refresh_secs(defaults.refresh_secs, cx);
    }

    pub fn reset_appearance_settings(&mut self, cx: &mut Context<Self>) {
        let defaults = AppSettings::default();
        self.set_compact(defaults.compact, cx);
        self.set_locked(defaults.locked, cx);
        self.set_opacity(defaults.opacity, cx);
        self.set_detail_opacity(1.0, cx);
        self.set_display_style(defaults.display_style, cx);
    }

    pub fn refresh_cli_registration(&mut self) {
        match panban_platform::cli_install::registration() {
            Ok(registration) => self.cli_registration = Some(registration),
            Err(error) => {
                warn!(%error, "failed to read the CLI registration");
                self.cli_registration = None;
                self.cli_message = Some(error);
            }
        }
    }

    pub fn install_cli(&mut self, cx: &mut Context<Self>) {
        let replace_existing = self.cli_registration.as_ref().is_some_and(|registration| {
            registration.state == panban_platform::cli_install::CliRegistrationState::Other
        });
        match panban_platform::cli_install::install(replace_existing) {
            Ok(message) => self.cli_message = Some(message),
            Err(error) => {
                warn!(%error, "failed to install the CLI");
                self.cli_message = Some(error);
            }
        }
        self.refresh_cli_registration();
        cx.notify();
    }

    pub fn remove_cli(&mut self, cx: &mut Context<Self>) {
        match panban_platform::cli_install::remove() {
            Ok(message) => self.cli_message = Some(message),
            Err(error) => {
                warn!(%error, "failed to remove the CLI");
                self.cli_message = Some(error);
            }
        }
        self.refresh_cli_registration();
        cx.notify();
    }
}
