//! Logging, panic reporting and the log file's location.
//!
//! A bundle launched from Finder has nowhere for stderr to go, so diagnostics
//! have to reach a file. Every record is written to `panban.log` inside the
//! platform log directory and mirrored to stderr, which keeps `cargo run`
//! readable and gives a shipped build a post-mortem.
//!
//! The file rotates on its own at `MAX_LOG_BYTES`, keeping one previous copy,
//! so a window left running for weeks cannot fill the user's disk.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing::{error, info};
use tracing_subscriber::EnvFilter;

/// Rotate once the file grows past this size; one previous file is kept.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
/// The rotated copy. One is enough: it covers the run that just ended, and
/// keeping more only costs the user disk.
const ROTATED_LOG_NAME: &str = "panban.1.log";

/// Default filter: dependencies at info, with PanBan debug logging enabled only
/// for development builds. `RUST_LOG` can override either default.
///
/// The bare crate names (`info,`) matter: without a default directive,
/// `EnvFilter` disables targets that match no directive, which would hide
/// warnings from dependencies such as reqwest or gpui.
#[cfg(debug_assertions)]
const DEFAULT_FILTER: &str = "info,panban=debug";
#[cfg(not(debug_assertions))]
const DEFAULT_FILTER: &str = "info";

#[derive(Clone)]
struct Tee(Arc<Mutex<RotatingFile>>);

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // A disk error must never take the UI down; stderr still gets the line.
        if let Ok(mut file) = self.0.lock() {
            let _ = file.write(buf);
        }
        let mut stderr = io::stderr();
        let _ = stderr.write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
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

/// `panban.log`, rotating by itself once it reaches `MAX_LOG_BYTES`.
///
/// A tray app can run for weeks, so checking the size only at startup would let
/// the file grow without bound; the check has to happen while writing, too.
struct RotatingFile {
    dir: PathBuf,
    file: Option<File>,
    written: u64,
    limit: u64,
}

impl RotatingFile {
    fn open(dir: &Path) -> io::Result<Self> {
        Self::with_limit(dir, MAX_LOG_BYTES)
    }

    fn with_limit(dir: &Path, limit: u64) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let mut log = Self {
            dir: dir.to_path_buf(),
            file: None,
            written: 0,
            limit,
        };
        log.reopen()?;
        Ok(log)
    }

    fn path(&self) -> PathBuf {
        self.dir.join("panban.log")
    }

    /// Opens the current file, moving an oversized leftover aside first.
    fn reopen(&mut self) -> io::Result<()> {
        let path = self.path();
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > self.limit) {
            self.move_aside();
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        self.written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        self.file = Some(file);
        Ok(())
    }

    fn write(&mut self, buf: &[u8]) -> io::Result<()> {
        // `written > 0` keeps a single oversized record from rotating forever.
        if self.written > 0 && self.written + buf.len() as u64 > self.limit {
            self.rotate();
        }
        if let Some(file) = self.file.as_mut() {
            file.write_all(buf)?;
            self.written += buf.len() as u64;
        }
        Ok(())
    }

    /// Closes the file, moves it aside and starts a new one. Windows refuses to
    /// rename an open file, so the handle goes first.
    fn rotate(&mut self) {
        drop(self.file.take());
        self.move_aside();
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path())
            .ok();
        self.written = 0;
    }

    fn move_aside(&self) {
        let rotated = self.dir.join(ROTATED_LOG_NAME);
        let _ = std::fs::remove_file(&rotated);
        let _ = std::fs::rename(self.path(), rotated);
    }
}

/// Installs the subscriber (file + stderr) and a panic hook.
pub fn init() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));

    let file = log_dir().and_then(|dir| match RotatingFile::open(&dir) {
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
                info!(path = %dir.join("panban.log").display(), "logging to file");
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
        error!(thread = %name, panic = %info, "panic");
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

        let log = RotatingFile::open(&dir).unwrap();
        drop(log);

        assert!(dir.join(ROTATED_LOG_NAME).exists(), "previous log is kept");
        assert_eq!(std::fs::metadata(&current).unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_log_rotates_at_the_limit() {
        let dir = std::env::temp_dir().join(format!("panban-log-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut log = RotatingFile::with_limit(&dir, 100).unwrap();

        // 11 bytes a line, so the tenth write crosses 100.
        for _ in 0..10 {
            log.write(b"0123456789\n").unwrap();
        }

        assert!(dir.join(ROTATED_LOG_NAME).exists(), "rotation keeps a copy");
        let current = std::fs::metadata(dir.join("panban.log")).unwrap().len();
        assert!(
            current <= 100,
            "the live file stays under the limit: {current}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
