//! Windows backend: HWND window attributes, a notification-area icon and a
//! system-wide hotkey.
//!
//! None of this has been exercised on real Windows hardware in this
//! environment; it is type-checked against the `windows-sys` bindings and must
//! be validated on a Windows machine before it is called supported.

pub mod hotkey;
pub mod tray;
pub mod window;

pub use window::NativeWindow;
