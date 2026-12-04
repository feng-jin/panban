//! Settings, persistence and the tray snapshot: everything the user can change
//! and everything that has to survive a restart.
//!
//! The settings window calls the setters; each one applies the change to the
//! live window, writes SQLite and republishes the tray snapshot, so no caller
//! has to remember that sequence.

use gpui_kit::prelude::*;
use panban_platform::tray::{MenuState, set_menu_state};
use panban_storage::{MAX_OPACITY, MIN_OPACITY, StoredSettings};
use panban_watchlist::Watchlist;
use tracing::warn;

use crate::{PanBanApp, UiRequest};

impl PanBanApp {
    /// Loads the watchlist and the main window frame from SQLite. Settings are
    /// read before construction because they decide which provider to build.
    pub(crate) fn restore_persisted_state(&mut self) {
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
            display_style: self.settings.display_style.id().to_string(),
            compact_width: self.settings.compact_width,
            standard_width: self.settings.standard_width,
            launch_at_login: self.settings.launch_at_login,
            data_source: self.data_source.id().to_string(),
        };
        if let Err(error) = store.save_settings(&settings) {
            warn!(%error, "failed to persist settings");
        }
    }

    pub fn sync_menu(&self) {
        set_menu_state(MenuState {
            visible: !self.shell.is_hidden(),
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

    /// Runs the update check on a background thread and reports back here.
    /// Legible opacity range, so a view never needs the storage crate for it.
    pub fn opacity_bounds() -> (f32, f32) {
        (MIN_OPACITY, MAX_OPACITY)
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

    /// Switches between the compact and standard floating-window profiles.
    ///
    /// GPUI cannot resize a window's layout profile in place, so the view
    /// rebuilds the window; the state only records the request.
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
}
