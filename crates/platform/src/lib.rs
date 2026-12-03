//! Native desktop capabilities that GPUI does not expose: window level,
//! per-window alpha, click-through, a tray/menu-bar entry and a global hotkey.
//!
//! This crate deliberately does not depend on GPUI. A window is adopted through
//! the public [`raw_window_handle`] contract, so nothing here relies on GPUI
//! internals or memory layout.

pub mod events;
pub mod hotkey;
pub mod keyboard;
pub mod tray;
pub mod window;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
compile_error!("PanBan V1 supports macOS and Windows only");

pub use events::PlatformEvent;
pub use hotkey::{Hotkey, HotkeyError, HotkeyHandle, Key, Modifiers};
pub use tray::{TrayError, TrayHandle};
pub use window::{Frame, NativeWindow, WindowController, WindowError};

#[cfg(test)]
mod tests {
    use super::{Hotkey, Key, Modifiers, PlatformEvent, events};

    #[test]
    fn hotkey_renders_platform_shortcut() {
        let hotkey = Hotkey::new(Modifiers::OptionShift, Key::Space);
        let rendered = hotkey.to_string();
        #[cfg(target_os = "macos")]
        assert_eq!(rendered, "⌥ + ⇧ + Space");
        #[cfg(target_os = "windows")]
        assert_eq!(rendered, "Ctrl + Shift + Space");
    }

    #[test]
    fn events_keep_arrival_order_across_threads() {
        events::drain();
        let mut handles = Vec::new();
        for index in 0..4u8 {
            handles.push(std::thread::spawn(move || {
                events::push(if index % 2 == 0 {
                    PlatformEvent::ShowMainWindow
                } else {
                    PlatformEvent::HideMainWindow
                });
            }));
        }
        for handle in handles {
            handle.join().expect("producer thread should not panic");
        }
        let drained = events::drain();
        assert_eq!(drained.len(), 4);
        assert!(drained.contains(&PlatformEvent::ShowMainWindow));
        assert!(drained.contains(&PlatformEvent::HideMainWindow));
        assert!(events::drain().is_empty(), "drain must empty the queue");
    }
}
