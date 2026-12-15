//! Artwork compiled into the binary.
//!
//! `cargo run` produces a bare executable with no `.app` bundle around it, so
//! the Dock would show a generic binary icon and the status item would fall
//! back to a text title. Embedding the exported PNG and PDF at build time makes
//! a development run look exactly like the shipped app, without duplicating the
//! assets on disk.

/// No-op outside macOS: Windows takes the executable icon from `build.rs`.
pub fn install() {
    imp::install();
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::AnyThread;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{MainThreadMarker, NSData};
    use tracing::{debug, warn};

    /// Icon used by the Dock and the app switcher. Reuses the 1024px master,
    /// the same artwork `assets/icon.icns` is built from.
    pub fn install() {
        let Some(mtm) = MainThreadMarker::new() else {
            warn!("app icon must be installed on the main thread");
            return;
        };
        let bytes = include_bytes!("../../../assets/icon.png");
        let data = unsafe {
            NSData::dataWithBytes_length(bytes.as_ptr() as *const std::ffi::c_void, bytes.len())
        };
        let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
            warn!("embedded app icon could not be decoded");
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        unsafe { app.setApplicationIconImage(Some(&image)) };
        // Read it back: a silently ignored assignment would otherwise only show
        // up as a generic Dock tile.
        let applied = app.applicationIconImage().map(|image| image.size());
        debug!(?applied, "dock icon installed");
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn install() {}
}
