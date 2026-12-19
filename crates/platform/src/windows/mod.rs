//! Windows backend: HWND window attributes, a notification-area icon and a
//! system-wide hotkey.

pub mod cli;
pub mod hotkey;
pub mod tray;
pub mod window;

pub use window::NativeWindow;
