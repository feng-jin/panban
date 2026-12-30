#![forbid(unsafe_code)]

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use panban_protocol::MAX_FRAME_BYTES;
use serde::{Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{Framed, LengthDelimitedCodec};

const DATABASE_FILE_NAME: &str = "panban.sqlite3";
const DESKTOP_FILE_NAME: &str = "desktop.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    root: PathBuf,
}

impl Profile {
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        let profile = Self { root: root.into() };
        #[cfg(unix)]
        let root_existed = profile.root.try_exists()?;
        std::fs::create_dir_all(profile.run_dir())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if !root_existed {
                std::fs::set_permissions(&profile.root, std::fs::Permissions::from_mode(0o700))?;
            }
            std::fs::set_permissions(profile.run_dir(), std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(profile)
    }

    pub fn default_location() -> io::Result<Self> {
        Self::new(Self::default_base()?.join("PanBan"))
    }

    fn default_base() -> io::Result<PathBuf> {
        #[cfg(target_os = "macos")]
        let base = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Library/Application Support"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is unset"))?;
        #[cfg(target_os = "windows")]
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is unset"))?;
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is unset"))?;
        Ok(base)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn database_path(&self) -> PathBuf {
        self.root.join(DATABASE_FILE_NAME)
    }

    pub fn desktop_path(&self) -> PathBuf {
        self.root.join(DESKTOP_FILE_NAME)
    }

    pub fn lock_path(&self) -> PathBuf {
        self.root.join("daemon.lock")
    }

    pub fn stop_marker_path(&self) -> PathBuf {
        self.root.join("daemon.stopped")
    }

    /// Last daemon startup failure. Written after the profile lock is held so
    /// clients can explain why the helper exited (incompatible schema, bind
    /// failure) instead of reporting a generic connection error.
    pub fn startup_error_path(&self) -> PathBuf {
        self.root.join("daemon.error")
    }

    pub fn run_dir(&self) -> PathBuf {
        self.root.join("run")
    }

    /// Pre-migration snapshots left in this profile. Read-only: doctor uses
    /// this to point at recovery resources without opening the database.
    pub fn migration_backups(&self) -> io::Result<Vec<PathBuf>> {
        let mut backups = Vec::new();
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && is_migration_backup(&entry.file_name().to_string_lossy())
            {
                backups.push(entry.path());
            }
        }
        backups.sort();
        Ok(backups)
    }

    pub fn acquire_lock(&self) -> io::Result<ProfileLock> {
        let file = File::create(self.lock_path())?;
        file.try_lock()?;
        Ok(ProfileLock { _file: file })
    }

    /// Removes only resettable user data. The caller stops the daemon first;
    /// this lock excludes another daemon while files are being removed.
    pub fn reset_local_data(&self) -> io::Result<()> {
        let _lock = self.acquire_lock()?;
        for path in [
            self.database_path(),
            self.root.join(format!("{DATABASE_FILE_NAME}-wal")),
            self.root.join(format!("{DATABASE_FILE_NAME}-shm")),
            self.root.join(format!("{DATABASE_FILE_NAME}-journal")),
            self.desktop_path(),
            self.startup_error_path(),
        ] {
            remove_file_retry(&path)?;
        }
        // Schema migrations keep sibling backups of the database while it was
        // older. They contain the same watchlist and settings, so a reset that
        // promises to clear local data must remove them too.
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() && is_migration_backup(&entry.file_name().to_string_lossy()) {
                remove_file_retry(&path)?;
            }
        }
        Ok(())
    }
}

/// On Windows a daemon that has just released the profile lock may still be
/// exiting with the SQLite file handle open. Deletion then fails with a
/// sharing violation; retry briefly while the process finishes exiting. Unix
/// unlink is not affected by an open descriptor.
fn remove_file_retry(path: &Path) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if is_transient_remove_error(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(windows)]
fn is_transient_remove_error(error: &io::Error) -> bool {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(not(windows))]
fn is_transient_remove_error(_error: &io::Error) -> bool {
    false
}

fn is_migration_backup(name: &str) -> bool {
    // Only names produced by `backup_before_migration`: `<db>.v<number>.bak`
    // and its numeric retry suffixes. A user's own `<db>.manual.bak`,
    // `<db>.20261229.bak` or `<db>.v3.bak.notes` must survive a reset.
    let Some(rest) = name.strip_prefix(&format!("{DATABASE_FILE_NAME}.v")) else {
        return false;
    };
    let Some((version, suffix)) = rest.split_once(".bak") else {
        return false;
    };
    if version.is_empty() || !version.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    if suffix.is_empty() {
        return true;
    }
    let Some(number) = suffix.strip_prefix('.') else {
        return false;
    };
    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
}

pub struct ProfileLock {
    _file: File,
}

#[derive(Debug, Clone)]
pub struct Endpoint {
    profile: Profile,
}

impl Endpoint {
    pub fn new(profile: Profile) -> Self {
        Self { profile }
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    #[cfg(unix)]
    fn address(&self) -> PathBuf {
        self.profile.run_dir().join("panban.sock")
    }

    #[cfg(windows)]
    fn address(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.profile.root().hash(&mut hasher);
        format!(r"\\.\pipe\panban-{:016x}", hasher.finish())
    }
}

pub trait AsyncConnection: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T> AsyncConnection for T where T: AsyncRead + AsyncWrite + Unpin + Send {}
pub type BoxedConnection = Box<dyn AsyncConnection>;

pub struct Connection {
    frames: Framed<BoxedConnection, LengthDelimitedCodec>,
}

impl Connection {
    fn new(io: BoxedConnection) -> Self {
        let codec = LengthDelimitedCodec::builder()
            .max_frame_length(MAX_FRAME_BYTES)
            .new_codec();
        Self {
            frames: Framed::new(io, codec),
        }
    }

    pub async fn connect(endpoint: &Endpoint) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let stream = tokio::net::UnixStream::connect(endpoint.address()).await?;
            Ok(Self::new(Box::new(stream)))
        }
        #[cfg(windows)]
        {
            let stream =
                tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint.address())?;
            Ok(Self::new(Box::new(stream)))
        }
    }

    pub async fn send<T: Serialize>(&mut self, value: &T) -> io::Result<()> {
        let bytes = serde_json::to_vec(value).map_err(invalid_data)?;
        self.frames.send(bytes::Bytes::from(bytes)).await
    }

    pub async fn receive<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        let Some(frame) = self.frames.next().await else {
            return Ok(None);
        };
        let frame = frame?;
        serde_json::from_slice(&frame)
            .map(Some)
            .map_err(invalid_data)
    }
}

fn invalid_data(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

pub enum Listener {
    #[cfg(unix)]
    Unix {
        listener: tokio::net::UnixListener,
        path: PathBuf,
    },
    #[cfg(windows)]
    Windows {
        pipe_name: String,
        server: tokio::net::windows::named_pipe::NamedPipeServer,
    },
}

impl Listener {
    pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let path = endpoint.address();
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
            let listener = tokio::net::UnixListener::bind(&path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            }
            Ok(Self::Unix { listener, path })
        }
        #[cfg(windows)]
        {
            let pipe_name = endpoint.address();
            let server = tokio::net::windows::named_pipe::ServerOptions::new()
                .first_pipe_instance(true)
                .create(&pipe_name)?;
            Ok(Self::Windows { pipe_name, server })
        }
    }

    pub async fn accept(&mut self) -> io::Result<Connection> {
        match self {
            #[cfg(unix)]
            Self::Unix { listener, .. } => {
                let (stream, _) = listener.accept().await?;
                Ok(Connection::new(Box::new(stream)))
            }
            #[cfg(windows)]
            Self::Windows { pipe_name, server } => {
                server.connect().await?;
                let next = tokio::net::windows::named_pipe::ServerOptions::new()
                    .create(pipe_name.as_str())?;
                let current = std::mem::replace(server, next);
                Ok(Connection::new(Box::new(current)))
            }
        }
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let Self::Unix { path, .. } = self;
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_have_separate_endpoints_and_databases() {
        let directory = tempfile::tempdir().unwrap();
        let first = Profile::new(directory.path().join("first")).unwrap();
        let second = Profile::new(directory.path().join("second")).unwrap();
        assert_ne!(first.database_path(), second.database_path());
        assert_ne!(first.lock_path(), second.lock_path());
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_profile_root_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("existing");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();

        let profile = Profile::new(&root).unwrap();

        assert_eq!(profile.root(), root);
        assert_eq!(
            std::fs::metadata(root).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            std::fs::metadata(profile.run_dir())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    #[test]
    fn profile_lock_is_exclusive_and_released() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let lock = profile.acquire_lock().unwrap();
        assert!(profile.acquire_lock().is_err());
        drop(lock);
        assert!(profile.acquire_lock().is_ok());
    }

    #[test]
    fn migration_backups_lists_only_snapshot_files() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        for name in [
            "panban.sqlite3.v3.bak",
            "panban.sqlite3.v3.bak.1",
            "panban.sqlite3.manual.bak",
            "panban.sqlite3.v3.bak.notes",
        ] {
            std::fs::write(profile.root().join(name), b"data").unwrap();
        }
        let backups: Vec<_> = profile
            .migration_backups()
            .unwrap()
            .into_iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            backups,
            ["panban.sqlite3.v3.bak", "panban.sqlite3.v3.bak.1"]
        );
    }

    #[test]
    fn reset_removes_only_local_data_while_holding_the_profile_lock() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let database = profile.database_path();
        let desktop = profile.desktop_path();
        let log = profile.root().join("panban.log");
        for path in [
            database.clone(),
            profile.root().join("panban.sqlite3-wal"),
            profile.root().join("panban.sqlite3-shm"),
            profile.root().join("panban.sqlite3-journal"),
            profile.root().join("panban.sqlite3.v3.bak"),
            profile.root().join("panban.sqlite3.v3.bak.1"),
            profile.root().join("panban.sqlite3.manual.bak"),
            profile.root().join("panban.sqlite3.20261229.bak"),
            profile.root().join("panban.sqlite3.v3.bak.notes"),
            desktop.clone(),
            log.clone(),
        ] {
            std::fs::write(path, b"data").unwrap();
        }

        let lock = profile.acquire_lock().unwrap();
        assert!(profile.reset_local_data().is_err());
        assert!(database.exists());
        drop(lock);

        profile.reset_local_data().unwrap();
        assert!(!database.exists());
        assert!(!desktop.exists());
        assert!(!profile.root().join("panban.sqlite3-wal").exists());
        assert!(!profile.root().join("panban.sqlite3-shm").exists());
        assert!(!profile.root().join("panban.sqlite3-journal").exists());
        assert!(!profile.root().join("panban.sqlite3.v3.bak").exists());
        assert!(!profile.root().join("panban.sqlite3.v3.bak.1").exists());
        assert!(profile.root().join("panban.sqlite3.manual.bak").exists());
        assert!(profile.root().join("panban.sqlite3.20261229.bak").exists());
        assert!(profile.root().join("panban.sqlite3.v3.bak.notes").exists());
        assert!(log.exists());
        assert!(profile.acquire_lock().is_ok());
    }

    #[tokio::test]
    async fn framed_messages_round_trip_after_cancelling_accept() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile);
        let mut listener = Listener::bind(&endpoint).unwrap();
        tokio::select! {
            _ = listener.accept() => panic!("accept completed without a client"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
        }
        let server = tokio::spawn(async move {
            let mut connection = listener.accept().await.unwrap();
            let value: panban_protocol::Request = connection.receive().await.unwrap().unwrap();
            connection.send(&value).await.unwrap();
        });
        let mut client = Connection::connect(&endpoint).await.unwrap();
        let request = panban_protocol::Request::new("r1", panban_protocol::Operation::Ping);
        client.send(&request).await.unwrap();
        let response: panban_protocol::Request = client.receive().await.unwrap().unwrap();
        assert_eq!(response.request_id, "r1");
        server.await.unwrap();
    }
}
