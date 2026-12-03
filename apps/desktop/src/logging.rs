//! Logging, panic reporting and the log file's location.
//!
//! A bundle launched from Finder has nowhere for stderr to go, so diagnostics
//! have to reach a file. Every record is written to `panban.log` inside the
//! platform log directory and mirrored to stderr, which keeps `cargo run`
//! readable and gives a shipped build a post-mortem.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing_subscriber::EnvFilter;

/// Rotate once the file grows past this size; one previous file is kept.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// Default filter: everything at info, PanBan's own crates at debug.
///
/// The bare crate names (`info,`) matter: without a default directive,
/// `EnvFilter` disables targets that match no directive, which would hide
/// warnings from dependencies such as reqwest or gpui.
const DEFAULT_FILTER: &str = "info,panban=debug";

#[derive(Clone)]
struct Tee(Arc<Mutex<File>>);

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // A disk error must never take the UI down; stderr still gets the line.
        if let Ok(mut file) = self.0.lock() {
            let _ = file.write_all(buf);
            let _ = file.flush();
        }
        let mut stderr = io::stderr();
        let _ = stderr.write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Ok(mut file) = self.0.lock() {
            let _ = file.flush();
        }
        io::stderr().flush()
    }
}

impl<'a> tracing_subscriber::fmt::writer::MakeWriter<'a> for Tee {
    type Writer = Tee;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Directory that holds `panban.log` for this platform.
pub fn log_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Logs/PanBan"))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("PanBan").join("logs"))
    } else {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state/PanBan"))
    }
}

fn open_log_file(dir: &Path) -> io::Result<File> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("panban.log");
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_LOG_BYTES) {
        let _ = std::fs::rename(&path, dir.join("panban.1.log"));
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Installs the subscriber (file + stderr) and a panic hook.
pub fn init() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));

    let file = log_dir().and_then(|dir| match open_log_file(&dir) {
        Ok(file) => Some((file, dir)),
        Err(error) => {
            eprintln!(
                "panban: cannot open the log file in {}: {error}",
                dir.display()
            );
            None
        }
    });

    match file {
        Some((file, dir)) => {
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_target(false)
                .with_writer(Tee(Arc::new(Mutex::new(file))));
            if subscriber.try_init().is_ok() {
                tracing::info!(path = %dir.join("panban.log").display(), "logging to file");
            }
        }
        None => {
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_target(false)
                .with_writer(std::io::stderr);
            let _ = subscriber.try_init();
        }
    }

    install_panic_hook();
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("<unnamed>");
        // `info` already carries the message and the source location.
        tracing::error!(thread = %name, panic = %info, "panic");
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_live_under_a_panban_directory() {
        // macOS: ~/Library/Logs/PanBan, Windows: %LOCALAPPDATA%\PanBan\logs —
        // the leaf differs, the product directory does not.
        if let Some(dir) = log_dir() {
            let path = dir.to_string_lossy();
            assert!(path.contains("PanBan"), "unexpected log directory: {path}");
        }
    }

    #[test]
    fn oversized_logs_rotate_once() {
        let dir = std::env::temp_dir().join(format!("panban-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let current = dir.join("panban.log");
        std::fs::write(&current, vec![b'x'; (MAX_LOG_BYTES + 1) as usize]).unwrap();

        let file = open_log_file(&dir).unwrap();
        drop(file);

        assert!(dir.join("panban.1.log").exists(), "previous log is kept");
        assert_eq!(std::fs::metadata(&current).unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
