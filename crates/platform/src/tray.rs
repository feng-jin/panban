use std::sync::Mutex;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum TrayError {
    #[error("the tray entry is only available on the main thread")]
    NotMainThread,
    #[error("the system tray is unavailable: {0}")]
    Unavailable(String),
}

/// Snapshot of everything the tray menu shows. The UI publishes it whenever one
/// of these values changes; the native menu reads it when it opens (macOS) or
/// is built (Windows), so checkmarks never go stale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuState {
    /// Only shown inside the open menu.
    pub summary: String,
    pub can_search: bool,
    /// Whether any window is visible or about to open.
    pub visible: bool,
    pub always_on_top: bool,
    pub passthrough: bool,
    pub locked: bool,
    /// Rendered global shortcut, e.g. "⌥⇧Space"; empty when the hotkey failed.
    pub hotkey: String,
}

impl Default for MenuState {
    fn default() -> Self {
        Self {
            visible: true,
            summary: String::new(),
            can_search: true,
            always_on_top: true,
            passthrough: false,
            locked: false,
            hotkey: String::new(),
        }
    }
}

static MENU_STATE: Mutex<Option<MenuState>> = Mutex::new(None);

/// Publishes what the tray menu should show. Cheap enough to call from the
/// quote tick.
pub fn set_menu_state(state: MenuState) {
    match MENU_STATE.lock() {
        Ok(mut slot) => *slot = Some(state),
        Err(poisoned) => *poisoned.into_inner() = Some(state),
    }
}

/// Last published state, or the defaults before the UI has pushed once.
pub fn menu_state() -> MenuState {
    match MENU_STATE.lock() {
        Ok(slot) => slot.clone().unwrap_or_default(),
        Err(poisoned) => poisoned.into_inner().clone().unwrap_or_default(),
    }
}

/// A menu-bar (macOS) or notification-area (Windows) entry that mirrors the
/// window actions users need when the window itself is hidden or click-through.
///
/// The menu always offers show/hide, the three window toggles and quit, so a
/// click-through window can never trap the user.
pub struct TrayHandle {
    // Kept alive for as long as the application holds the tray entry.
    _inner: imp::TrayRegistration,
}

impl TrayHandle {
    pub fn install() -> Result<Self, TrayError> {
        Ok(Self {
            _inner: imp::install()?,
        })
    }
}

#[cfg(target_os = "macos")]
use crate::macos::tray as imp;

#[cfg(target_os = "windows")]
use crate::windows::tray as imp;
