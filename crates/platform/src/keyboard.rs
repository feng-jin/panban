//! Local key monitor: semantic keys are captured before the system input
//! method can swallow them and delivered through the platform event queue.

pub use crate::events::AppKey;

#[cfg(target_os = "macos")]
pub use macos::install_local_key_monitor;

#[cfg(target_os = "windows")]
pub use windows::install_local_key_monitor;

/// Installs the monitor for the given native window. Idempotent.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn install_local_key_monitor<R: raw_window_handle::HasWindowHandle>(
    _window: &R,
) -> Result<(), crate::window::WindowError> {
    Ok(())
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicBool, Ordering};

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSEvent, NSEventMask};
    use raw_window_handle::HasWindowHandle;

    use crate::events::{self, PlatformEvent};
    use crate::events::{AppKey, MouseEvent, MouseKind};
    use crate::window::WindowError;

    static INSTALLED: AtomicBool = AtomicBool::new(false);

    pub fn install_local_key_monitor<R: HasWindowHandle>(window: &R) -> Result<(), WindowError> {
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let handle = window
            .window_handle()
            .map_err(|error| WindowError::Native(error.to_string()))?;
        let raw = handle.as_raw();
        let raw_window_handle::RawWindowHandle::AppKit(appkit) = raw else {
            return Err(WindowError::UnsupportedHandle("expected an AppKit view"));
        };
        let ns_view = unsafe { appkit.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
        let Some(ns_window) = ns_view.window() else {
            return Err(WindowError::Native("view has no window".into()));
        };
        let target = Retained::as_ptr(&ns_window) as usize;

        let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            let event_ref = unsafe { event.as_ref() };
            // A local monitor only sees this application's events, so no window
            // filter is needed; the UI decides what each event means.
            let _ = target;
            let kind = match event_ref.r#type() {
                objc2_app_kit::NSEventType::LeftMouseDown => Some(MouseKind::Down),
                objc2_app_kit::NSEventType::LeftMouseDragged => Some(MouseKind::Drag),
                objc2_app_kit::NSEventType::LeftMouseUp => Some(MouseKind::Up),
                _ => None,
            };
            if let Some(kind) = kind {
                let mtm = unsafe { objc2::MainThreadMarker::new_unchecked() };
                let point = event_ref.locationInWindow();
                let height = event_ref
                    .window(mtm)
                    .map(|window| window.frame().size.height)
                    .unwrap_or(0.0);
                events::push(PlatformEvent::Mouse(MouseEvent {
                    kind,
                    x: point.x as f32,
                    y: (height - point.y) as f32,
                }));
                return NonNull::as_ptr(event);
            }
            // Only keys the UI fully handles may be consumed; everything else
            // (Enter while typing, arrows) passes through untouched.
            tracing::debug!(key_code = event_ref.keyCode(), "local key monitor");
            let key = match event_ref.keyCode() {
                53 => Some(AppKey::Escape),
                _ => None,
            };
            match key {
                Some(key) => {
                    events::push(PlatformEvent::Key(key));
                    std::ptr::null_mut()
                }
                None => NonNull::as_ptr(event),
            }
        });

        // SAFETY: main-thread AppKit call with a live window and a static block.
        let monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::KeyDown
                    | NSEventMask::LeftMouseDown
                    | NSEventMask::LeftMouseDragged
                    | NSEventMask::LeftMouseUp,
                &block,
            )
        };
        if let Some(monitor) = monitor {
            // The monitor must outlive the install call; leaking one object is
            // cheaper than teaching the whole crate about main-thread statics.
            std::mem::forget(monitor);
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use raw_window_handle::HasWindowHandle;

    use crate::window::WindowError;

    /// Windows needs a subclassed WndProc; not wired yet, so the UI keeps using
    /// GPUI's key handling there.
    pub fn install_local_key_monitor<R: HasWindowHandle>(_window: &R) -> Result<(), WindowError> {
        Ok(())
    }
}
