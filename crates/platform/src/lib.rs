//! Native desktop capabilities that GPUI does not expose: window level,
//! per-window alpha, click-through, a tray/menu-bar entry, a global hotkey and
//! detached daemon launch on Windows.
//!
//! This crate deliberately does not depend on GPUI. A window is adopted through
//! the public [`raw_window_handle`] contract, so nothing here relies on GPUI
//! internals or memory layout. Window geometry, dragging and resizing stay in
//! GPUI; they are not duplicated here.
//!
//! Native callbacks only enqueue [`PlatformEvent`] and wake the waiting UI
//! task. They never run application code.

pub mod app_icon;
pub mod autostart;
pub mod cli_install;
pub mod events;
pub mod hotkey;
pub mod instance;
#[cfg(target_os = "windows")]
pub mod process;
pub mod tray;
pub mod window;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
compile_error!("PanBan V1 supports macOS and Windows only");

pub use autostart as login_item;
pub use events::PlatformEvent;
pub use hotkey::{Hotkey, HotkeyError, HotkeyHandle, Key, Modifiers};
pub use tray::{TrayError, TrayHandle};
pub use window::{NativeWindow, WINDOW_TITLE, WindowController, WindowError};

#[cfg(test)]
mod tests {
    use super::{Hotkey, Key, Modifiers};

    #[test]
    fn hotkey_renders_platform_shortcut() {
        let hotkey = Hotkey::new(Modifiers::OptionShift, Key::Space);
        let rendered = hotkey.to_string();
        #[cfg(target_os = "macos")]
        assert_eq!(rendered, "⌥⇧Space");
        #[cfg(target_os = "windows")]
        assert_eq!(rendered, "Ctrl+Shift+Space");
    }
}
