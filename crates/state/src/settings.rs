//! Settings, persistence and the tray snapshot: everything the user can change
//! and everything that has to survive a restart.
//!
//! The settings window calls the setters. Desktop-only values are written to
//! `desktop.json`; shared source and cadence changes go through the daemon.

use gpui_kit::prelude::*;
use panban_platform::tray::{MenuState, set_menu_state};
use tracing::warn;

use crate::{AppSettings, DesktopSettings, MAX_OPACITY, MIN_OPACITY, PanBanApp, UiRequest};

impl PanBanApp {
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
            display_style: settings.display_style,
            compact_width: settings.compact_width,
            standard_width: settings.standard_width,
            launch_at_login: settings.launch_at_login,
        };
        self.detail_opacity = settings.detail_opacity;
        self.stored_main_window = desktop.load_window("main");
        self.stored_detail_window = desktop.load_window("detail");
        self.stored_settings_window = desktop.load_window("settings");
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
            display_style: self.settings.display_style,
            compact_width: self.settings.compact_width,
            standard_width: self.settings.standard_width,
            launch_at_login: self.settings.launch_at_login,
        }
    }

    pub fn persist_settings(&mut self) -> bool {
        if self.desktop_read_only() {
            self.note_storage_unavailable();
            return false;
        }
        let settings = self.desktop_settings();
        let result = self
            .desktop
            .as_mut()
            .expect("desktop is available when not read-only")
            .save_settings(&settings);
        match result {
            Ok(()) => true,
            Err(error) => self.note_desktop_error(error),
        }
    }

    pub fn desktop_read_only(&self) -> bool {
        self.desktop.is_none() || self.desktop_reset
    }

    fn note_storage_unavailable(&mut self) {
        if self.desktop_reset {
            self.storage_error = Some("Desktop 配置已被外部重置，请重启桌面端".into());
        } else {
            self.storage_error.get_or_insert_with(|| {
                "Desktop 配置不可用，本次运行不会保存窗口与桌面设置".to_string()
            });
        }
    }

    fn note_desktop_error(&mut self, error: crate::desktop::DesktopError) -> bool {
        if matches!(error, crate::desktop::DesktopError::Reset) {
            self.desktop_reset = true;
        }
        warn!(%error, "failed to persist desktop settings");
        self.storage_error = Some(format!("保存 Desktop 设置失败：{error}"));
        false
    }

    fn apply_desktop_settings(&mut self, settings: DesktopSettings) {
        self.settings.always_on_top = settings.always_on_top;
        self.settings.opacity = settings.opacity;
        self.settings.passthrough = settings.passthrough;
        self.settings.compact = settings.compact;
        self.settings.locked = settings.locked;
        self.settings.display_style = settings.display_style;
        self.settings.compact_width = settings.compact_width;
        self.settings.standard_width = settings.standard_width;
        self.settings.launch_at_login = settings.launch_at_login;
        self.detail_opacity = settings.detail_opacity;
    }

    fn commit_desktop_settings(&mut self, settings: DesktopSettings) -> bool {
        if self.desktop_read_only() {
            self.note_storage_unavailable();
            return false;
        }
        let result = self
            .desktop
            .as_mut()
            .expect("desktop is available when not read-only")
            .save_settings(&settings);
        match result {
            Ok(()) => {
                self.apply_desktop_settings(settings);
                true
            }
            Err(error) => self.note_desktop_error(error),
        }
    }

    /// Writes the value a slider last previewed, so closing the settings
    /// window mid-drag cannot leave an uncommitted preview in memory.
    pub fn commit_previews(&mut self) {
        if !self.opacity_previewed && !self.detail_opacity_previewed {
            return;
        }
        let settings = self.desktop_settings();
        if self.commit_desktop_settings(settings) {
            self.opacity_previewed = false;
            self.detail_opacity_previewed = false;
        }
    }

    pub fn sync_menu(&self) {
        set_menu_state(MenuState {
            visible: self.shell.any_visible(),
            can_search: self.can_open_search(),
            summary: if self.watchlist.is_empty() {
                self.feed_summary()
            } else {
                format!("{} 只 · {}", self.watchlist.len(), self.feed_summary())
            },
            always_on_top: self.settings.always_on_top,
            passthrough: self.settings.passthrough,
            locked: self.settings.locked,
            hotkey: if self._hotkey.is_some() {
                self.hotkey_label.clone()
            } else {
                String::new()
            },
        });
    }

    /// Applies changed native window attributes. Called after relevant settings change.
    pub fn apply_settings(&mut self) {
        let mut error = self.shell.apply_main(&self.settings);
        if let Some(next) = self
            .shell
            .apply_panel(self.detail_opacity, self.settings.always_on_top)
        {
            error.get_or_insert(next);
        }
        if let Some(error) = error {
            self.window_error = Some(error);
        }
    }

    /// The watchlist palette. Nothing native to apply: the views repaint.
    pub fn set_display_style(&mut self, style: crate::DisplayStyle, cx: &mut Context<Self>) {
        if self.settings.display_style == style {
            return;
        }
        let mut settings = self.desktop_settings();
        settings.display_style = style;
        self.commit_desktop_settings(settings);
        cx.notify();
    }

    pub fn set_always_on_top(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.always_on_top == enabled {
            return;
        }
        let mut settings = self.desktop_settings();
        settings.always_on_top = enabled;
        if !self.commit_desktop_settings(settings) {
            cx.notify();
            return;
        }
        self.apply_settings();
        self.sync_menu();
        cx.notify();
    }

    /// Legible opacity range, so a view never needs the storage crate for it.
    pub fn opacity_bounds() -> (f32, f32) {
        (MIN_OPACITY, MAX_OPACITY)
    }

    /// Live preview while a slider is dragged: applies to the window but does
    /// not write `desktop.json` once per pointer move.
    pub fn preview_detail_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        if !opacity.is_finite() {
            return;
        }
        if self.desktop_read_only() {
            self.note_storage_unavailable();
            cx.notify();
            return;
        }
        self.detail_opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        self.detail_opacity_previewed = true;
        self.apply_panel_settings();
        cx.notify();
    }

    pub fn set_detail_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        if !opacity.is_finite() {
            return;
        }
        let mut settings = self.desktop_settings();
        settings.detail_opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        if !self.commit_desktop_settings(settings) {
            cx.notify();
            return;
        }
        self.detail_opacity_previewed = false;
        self.apply_panel_settings();
        cx.notify();
    }

    pub fn preview_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        if !opacity.is_finite() {
            return;
        }
        if self.desktop_read_only() {
            self.note_storage_unavailable();
            cx.notify();
            return;
        }
        self.settings.opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        self.opacity_previewed = true;
        self.apply_settings();
        cx.notify();
    }

    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        if !opacity.is_finite() {
            return;
        }
        let mut settings = self.desktop_settings();
        settings.opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        if !self.commit_desktop_settings(settings) {
            cx.notify();
            return;
        }
        self.opacity_previewed = false;
        self.apply_settings();
        cx.notify();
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
                // The width is committed with the profile change below.
                let mut settings = self.desktop_settings();
                settings.compact_width = width;
                self.commit_desktop_settings(settings);
            } else {
                let mut settings = self.desktop_settings();
                settings.standard_width = width;
                self.commit_desktop_settings(settings);
            }
        }
        let mut settings = self.desktop_settings();
        settings.compact = compact;
        if !self.commit_desktop_settings(settings) {
            cx.notify();
            return;
        }
        self.shell.request(UiRequest::RecreateMainWindow);
        cx.notify();
    }

    pub fn set_passthrough(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled && self._hotkey.is_none() && self._tray.is_none() {
            self.hotkey_error = Some("快捷键和托盘均不可用，已禁用穿透".into());
            cx.notify();
            return;
        }
        let mut settings = self.desktop_settings();
        settings.passthrough = enabled;
        if !self.commit_desktop_settings(settings) {
            cx.notify();
            return;
        }
        self.apply_settings();
        self.sync_menu();
        cx.notify();
    }

    /// Drag lock. Kept in settings rather than the window layer: GPUI owns
    /// dragging, the lock is just a guard in the drag handler.
    pub fn set_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        let mut settings = self.desktop_settings();
        settings.locked = locked;
        if !self.commit_desktop_settings(settings) {
            cx.notify();
            return;
        }
        self.sync_menu();
        cx.notify();
    }

    pub fn set_refresh_secs(&mut self, secs: u64, cx: &mut Context<Self>) {
        let seconds = panban_core::clamp_refresh_secs(secs);
        if self.settings.refresh_secs == seconds {
            return;
        }
        self.shared_write_generation = self.shared_write_generation.wrapping_add(1);
        let generation = self.shared_write_generation;
        // Display the daemon-confirmed interval, including on a failed write.
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = client.set_refresh_secs(seconds).await;
            let _ = this.update(cx, |app, cx| match result {
                _ if app.shared_write_generation != generation => {}
                Ok(settings) => {
                    if app.apply_shared_settings(settings, cx) {
                        app.restart_quote_subscription(cx);
                    }
                }
                Err(error) => {
                    warn!("failed to change refresh interval");
                    app.source_error = Some(error.message);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn set_launch_at_login(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let previous = self.desktop_settings();
        let mut settings = previous.clone();
        settings.launch_at_login = enabled;
        if !self.commit_desktop_settings(settings) {
            cx.notify();
            return;
        }
        if let Err(error) = panban_platform::autostart::set_enabled(enabled) {
            warn!(%error, "failed to change launch-at-login");
            self.commit_desktop_settings(previous);
            self.autostart_error = Some(error);
        } else {
            self.autostart_error = None;
        }
        cx.notify();
    }

    pub fn reset_general_settings(&mut self, cx: &mut Context<Self>) {
        let defaults = AppSettings::default();
        let previous = self.desktop_settings();
        let mut settings = previous.clone();
        settings.always_on_top = defaults.always_on_top;
        settings.passthrough = defaults.passthrough;
        settings.launch_at_login = defaults.launch_at_login;
        settings.locked = defaults.locked;
        if previous.launch_at_login != defaults.launch_at_login
            && let Err(error) = panban_platform::autostart::set_enabled(defaults.launch_at_login)
        {
            warn!(%error, "failed to reset launch-at-login");
            self.autostart_error = Some(error);
            cx.notify();
            return;
        }
        if !self.commit_desktop_settings(settings) {
            if previous.launch_at_login != defaults.launch_at_login {
                let _ = panban_platform::autostart::set_enabled(previous.launch_at_login);
            }
            cx.notify();
            return;
        }
        self.autostart_error = None;
        self.apply_settings();
        self.sync_menu();
        cx.notify();
    }

    pub fn reset_appearance_settings(&mut self, cx: &mut Context<Self>) {
        let defaults = AppSettings::default();
        let previous = self.desktop_settings();
        let mut settings = previous.clone();
        settings.compact = defaults.compact;
        settings.opacity = defaults.opacity;
        settings.detail_opacity = 1.0;
        settings.display_style = defaults.display_style;
        if !self.commit_desktop_settings(settings) {
            cx.notify();
            return;
        }
        self.opacity_previewed = false;
        self.detail_opacity_previewed = false;
        self.apply_settings();
        if previous.compact != defaults.compact {
            self.shell.request(UiRequest::RecreateMainWindow);
        }
        cx.notify();
    }

    pub fn refresh_cli_registration(&mut self) {
        match panban_platform::cli_install::registration() {
            Ok(registration) => self.cli_registration = Some(registration),
            Err(error) => {
                warn!(%error, "failed to read the CLI registration");
                self.cli_registration = None;
                self.cli_message = None;
                self.cli_error = Some(error);
            }
        }
    }

    pub fn install_cli(&mut self, cx: &mut Context<Self>) {
        let replace_existing = self.cli_registration.as_ref().is_some_and(|registration| {
            registration.state == panban_platform::cli_install::CliRegistrationState::Other
        });
        match panban_platform::cli_install::install(replace_existing) {
            Ok(message) => {
                self.cli_message = Some(message);
                self.cli_error = None;
            }
            Err(error) => {
                warn!(%error, "failed to install the CLI");
                self.cli_message = None;
                self.cli_error = Some(error);
            }
        }
        self.refresh_cli_registration();
        cx.notify();
    }

    pub fn remove_cli(&mut self, cx: &mut Context<Self>) {
        match panban_platform::cli_install::remove() {
            Ok(message) => {
                self.cli_message = Some(message);
                self.cli_error = None;
            }
            Err(error) => {
                warn!(%error, "failed to remove the CLI");
                self.cli_message = None;
                self.cli_error = Some(error);
            }
        }
        self.refresh_cli_registration();
        cx.notify();
    }
}
