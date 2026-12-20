//! SQLite persistence: watchlist, settings, window geometry and quote caches.
//!
//! Migrations are explicit and versioned with `PRAGMA user_version` so a
//! schema change is a numbered step instead of a best-effort `CREATE TABLE IF
//! NOT EXISTS` soup. The database is a local file in the platform config
//! directory; there is no database service.

use std::path::{Path, PathBuf};

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_watchlist::{Market, Symbol, WatchItem};
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;
use tracing::{debug, warn};

mod desktop;
pub use desktop::{DesktopSettings, DesktopStore};

pub const CURRENT_SCHEMA_VERSION: i64 = 3;
/// Bump when cached payloads change shape; old rows are then ignored.
pub const CACHE_PAYLOAD_VERSION: i64 = 1;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("无法打开本地数据库：{0}")]
    Open(String),
    #[error("数据库读写失败：{0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("缓存数据损坏：{0}")]
    Corrupt(String),
    #[error("数据已在其他客户端变化，请重新加载后重试")]
    Conflict,
    #[error("数据库版本 {0} 高于当前应用支持的版本")]
    UnsupportedVersion(i64),
    #[error("无法确定数据目录：{0}")]
    NoDataDirectory(String),
}

/// Shared opacity floor for every window. Below half opacity the dark panel
/// loses text/grid contrast on light desktops; the UI must not offer it.
pub const MIN_OPACITY: f32 = 0.5;
pub const MAX_OPACITY: f32 = 1.0;

/// Sane bounds for a remembered window width; the view applies the profile's
/// own minimum and preset on top.
const MIN_WINDOW_WIDTH: f32 = 100.0;
const MAX_WINDOW_WIDTH: f32 = 4000.0;

fn finite_clamped(value: f32, fallback: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredSettings {
    pub always_on_top: bool,
    pub opacity: f32,
    pub passthrough: bool,
    /// Opacity of the stock detail window (the list keeps `opacity`).
    pub detail_opacity: f32,
    /// Compact floating-window profile: smaller window, rows and type.
    pub compact: bool,
    /// Drag lock for the floating window.
    pub locked: bool,
    /// Quote refresh cadence in seconds.
    pub refresh_secs: u64,
    /// `standard`, `discreet` or `minimal`; unknown values fall back.
    pub display_style: String,
    /// Width the user last used in each density profile, so toggling density
    /// does not throw their custom width away.
    pub compact_width: f32,
    pub standard_width: f32,
    /// Registered to start when the user logs in.
    pub launch_at_login: bool,
    /// Whether first-run initialization completed. Prevents an intentionally
    /// empty watchlist from being seeded again after restart.
    pub profile_initialized: bool,
    /// `eastmoney` or `sina`; unknown values fall back to the default.
    pub data_source: String,
}

impl Default for StoredSettings {
    fn default() -> Self {
        Self {
            always_on_top: true,
            opacity: 1.0,
            passthrough: false,
            detail_opacity: 1.0,
            compact: true,
            locked: false,
            refresh_secs: 3,
            display_style: "discreet".to_string(),
            compact_width: 150.0,
            standard_width: 248.0,
            launch_at_login: false,
            profile_initialized: false,
            data_source: "sina".to_string(),
        }
    }
}

/// Position and size of a window in the global top-left coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredWindow {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchlistState {
    pub revision: u64,
    pub items: Vec<WatchItem>,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| StorageError::Open(format!("{}: {error}", parent.display())))?;
        }
        let conn = Connection::open(path)
            .map_err(|error| StorageError::Open(format!("{}: {error}", path.display())))?;
        Self::from_connection(conn)
    }

    pub fn open_readonly(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > CURRENT_SCHEMA_VERSION {
            return Err(StorageError::UnsupportedVersion(version));
        }
        Ok(Self { conn })
    }

    pub fn copy_for_migration(&self, target: &Path) -> Result<(), StorageError> {
        let target = target.to_string_lossy().into_owned();
        self.conn.execute("VACUUM INTO ?", params![target])?;
        Ok(())
    }

    /// The default database path for this platform.
    pub fn default_path() -> Result<PathBuf, StorageError> {
        #[cfg(target_os = "macos")]
        let base = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Library/Application Support"))
            .ok_or_else(|| StorageError::NoDataDirectory("HOME is unset".into()))?;
        #[cfg(target_os = "windows")]
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| StorageError::NoDataDirectory("APPDATA is unset".into()))?;
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| StorageError::NoDataDirectory("HOME is unset".into()))?;

        Ok(base.join("PanBan").join("panban.sqlite3"))
    }

    pub fn open_default() -> Result<Self, StorageError> {
        let mut store = Self::open(Self::default_path()?)?;
        // Cached series for symbols the user stopped watching would otherwise
        // stay in the file for the lifetime of the install.
        let cutoff = panban_core::clock::now_ms() - 30 * 24 * 60 * 60 * 1000;
        if let Err(error) = store.prune_caches(cutoff) {
            warn!(%error, "failed to prune the quote caches");
        }
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(conn: Connection) -> Result<Self, StorageError> {
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        // Two instances (or a backup tool) can hold the write lock for a moment.
        // Waiting is better than losing a watchlist edit to SQLITE_BUSY.
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// Applies every migration while holding SQLite's write lock. Reading the
    /// version before that lock would let two first-run processes migrate twice.
    pub fn migrate(&mut self) -> Result<(), StorageError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > CURRENT_SCHEMA_VERSION {
            return Err(StorageError::UnsupportedVersion(version));
        }
        if version < 1 {
            tx.execute_batch(
                r#"
                CREATE TABLE watchlist (
                    code        TEXT    NOT NULL,
                    market      TEXT    NOT NULL,
                    name        TEXT    NOT NULL,
                    position    INTEGER NOT NULL,
                    added_at    INTEGER NOT NULL,
                    PRIMARY KEY (code, market)
                );
                CREATE TABLE settings (
                    key   TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );
                CREATE TABLE window_state (
                    name       TEXT PRIMARY KEY,
                    x          INTEGER NOT NULL,
                    y          INTEGER NOT NULL,
                    width      INTEGER NOT NULL,
                    height     INTEGER NOT NULL
                );
                "#,
            )?;
        }
        if version < 2 {
            tx.execute_batch(
                r#"
                CREATE TABLE kline_cache (
                    symbol      TEXT    NOT NULL,
                    adjustment  INTEGER NOT NULL,
                    payload     TEXT    NOT NULL,
                    fetched_at  INTEGER NOT NULL,
                    version     INTEGER NOT NULL,
                    PRIMARY KEY (symbol, adjustment)
                );
                CREATE TABLE intraday_cache (
                    symbol      TEXT    PRIMARY KEY,
                    payload     TEXT    NOT NULL,
                    fetched_at  INTEGER NOT NULL,
                    version     INTEGER NOT NULL
                );
                "#,
            )?;
        }
        if version < 3 {
            tx.execute_batch(
                r#"
                CREATE TABLE domain_state (
                    name        TEXT    PRIMARY KEY,
                    revision    INTEGER NOT NULL
                );
                INSERT INTO domain_state(name, revision) VALUES
                    ('watchlist', 0), ('settings', 0);
                DROP TABLE kline_cache;
                DROP TABLE intraday_cache;
                CREATE TABLE kline_cache (
                    source                  TEXT    NOT NULL,
                    symbol                  TEXT    NOT NULL,
                    timeframe               TEXT    NOT NULL,
                    requested_adjustment    INTEGER NOT NULL,
                    actual_adjustment       INTEGER NOT NULL,
                    coverage_start          INTEGER,
                    coverage_end            INTEGER,
                    latest_bar_at           INTEGER,
                    bar_count               INTEGER NOT NULL,
                    payload                 TEXT    NOT NULL,
                    fetched_at              INTEGER NOT NULL,
                    version                 INTEGER NOT NULL,
                    PRIMARY KEY (source, symbol, timeframe, requested_adjustment)
                );
                CREATE TABLE intraday_cache (
                    source          TEXT    NOT NULL,
                    symbol          TEXT    NOT NULL,
                    trade_date      TEXT    NOT NULL,
                    latest_point_at INTEGER,
                    point_count     INTEGER NOT NULL,
                    payload         TEXT    NOT NULL,
                    fetched_at      INTEGER NOT NULL,
                    version         INTEGER NOT NULL,
                    PRIMARY KEY (source, symbol, trade_date)
                );
                "#,
            )?;
        }
        tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64, StorageError> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    // ---- watchlist -------------------------------------------------------

    pub fn load_watchlist(&self) -> Result<Vec<WatchItem>, StorageError> {
        let mut statement = self
            .conn
            .prepare("SELECT code, market, name, added_at FROM watchlist ORDER BY position ASC")?;
        let rows = statement.query_map([], |row| {
            let code: String = row.get(0)?;
            let market: String = row.get(1)?;
            let name: String = row.get(2)?;
            let added_at: i64 = row.get(3)?;
            Ok((code, market, name, added_at))
        })?;

        let mut items = Vec::new();
        for row in rows {
            let (code, market, name, added_at) = row?;
            let Some(market) = market_from_key(&market) else {
                warn!(%code, %market, "skipping watchlist row with unknown market");
                continue;
            };
            items.push(WatchItem::new(Symbol::new(code, market), name, added_at));
        }
        Ok(items)
    }

    pub fn load_watchlist_state(&self) -> Result<WatchlistState, StorageError> {
        Ok(WatchlistState {
            revision: domain_revision(&self.conn, "watchlist")?,
            items: self.load_watchlist()?,
        })
    }

    pub fn add_watchlist(&mut self, item: &WatchItem) -> Result<WatchlistState, StorageError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "INSERT OR IGNORE INTO watchlist(code, market, name, position, added_at)
             SELECT ?1, ?2, ?3, COALESCE(MAX(position) + 1, 0), ?4 FROM watchlist",
            params![
                item.symbol.code,
                market_key(item.symbol.market),
                item.name,
                item.added_at
            ],
        )?;
        if changed == 1 {
            bump_domain_revision(&tx, "watchlist")?;
        }
        let state = watchlist_state(&tx)?;
        tx.commit()?;
        Ok(state)
    }

    pub fn remove_watchlist(&mut self, symbol: &Symbol) -> Result<WatchlistState, StorageError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "DELETE FROM watchlist WHERE code = ? AND market = ?",
            params![symbol.code, market_key(symbol.market)],
        )?;
        if changed == 1 {
            bump_domain_revision(&tx, "watchlist")?;
        }
        let state = watchlist_state(&tx)?;
        tx.commit()?;
        Ok(state)
    }

    pub fn restore_watchlist(
        &mut self,
        item: &WatchItem,
        position: usize,
    ) -> Result<WatchlistState, StorageError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM watchlist WHERE code = ? AND market = ?)",
            params![item.symbol.code, market_key(item.symbol.market)],
            |row| row.get(0),
        )?;
        if !exists {
            let count: i64 =
                tx.query_row("SELECT COUNT(*) FROM watchlist", [], |row| row.get(0))?;
            let position = position.min(count.max(0) as usize);
            tx.execute(
                "UPDATE watchlist SET position = position + 1 WHERE position >= ?",
                params![position as i64],
            )?;
            tx.execute(
                "INSERT INTO watchlist(code, market, name, position, added_at) VALUES (?, ?, ?, ?, ?)",
                params![
                    item.symbol.code,
                    market_key(item.symbol.market),
                    item.name,
                    position as i64,
                    item.added_at
                ],
            )?;
            bump_domain_revision(&tx, "watchlist")?;
        }
        let state = watchlist_state(&tx)?;
        tx.commit()?;
        Ok(state)
    }

    pub fn reorder_watchlist(
        &mut self,
        symbols: &[Symbol],
        base_revision: u64,
    ) -> Result<WatchlistState, StorageError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if domain_revision(&tx, "watchlist")? != base_revision {
            return Err(StorageError::Conflict);
        }
        let mut expected = watchlist_state(&tx)?.items;
        expected.sort_by_key(|item| symbol_key(&item.symbol));
        let mut requested = symbols.to_vec();
        requested.sort_by_key(symbol_key);
        let expected: Vec<String> = expected
            .iter()
            .map(|item| symbol_key(&item.symbol))
            .collect();
        let requested: Vec<String> = requested.iter().map(symbol_key).collect();
        if expected != requested {
            return Err(StorageError::Conflict);
        }
        for (position, symbol) in symbols.iter().enumerate() {
            tx.execute(
                "UPDATE watchlist SET position = ? WHERE code = ? AND market = ?",
                params![position as i64, symbol.code, market_key(symbol.market)],
            )?;
        }
        bump_domain_revision(&tx, "watchlist")?;
        let state = watchlist_state(&tx)?;
        tx.commit()?;
        Ok(state)
    }

    /// Replaces the stored list in one transaction, so the order is preserved
    /// exactly as the user sees it.
    pub fn save_watchlist(&mut self, items: &[WatchItem]) -> Result<(), StorageError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM watchlist", [])?;
        {
            let mut statement = tx.prepare(
                "INSERT INTO watchlist (code, market, name, position, added_at) VALUES (?, ?, ?, ?, ?)",
            )?;
            for (position, item) in items.iter().enumerate() {
                statement.execute(params![
                    item.symbol.code,
                    market_key(item.symbol.market),
                    item.name,
                    position as i64,
                    item.added_at,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---- settings --------------------------------------------------------

    pub fn load_settings(&self) -> Result<StoredSettings, StorageError> {
        let mut settings = StoredSettings::default();
        let mut statement = self.conn.prepare("SELECT key, value FROM settings")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (key, value) = row?;
            match key.as_str() {
                "always_on_top" => settings.always_on_top = value == "true",
                "opacity" => {
                    if let Ok(opacity) = value.parse::<f32>() {
                        settings.opacity =
                            finite_clamped(opacity, settings.opacity, MIN_OPACITY, MAX_OPACITY);
                    }
                }
                "passthrough" => settings.passthrough = value == "true",
                "detail_opacity" => {
                    if let Ok(opacity) = value.parse::<f32>() {
                        settings.detail_opacity = finite_clamped(
                            opacity,
                            settings.detail_opacity,
                            MIN_OPACITY,
                            MAX_OPACITY,
                        );
                    }
                }
                "compact" => settings.compact = value == "true",
                "locked" => settings.locked = value == "true",
                "display_style" => settings.display_style = value,
                "refresh_secs" => {
                    if let Ok(secs) = value.parse::<u64>() {
                        settings.refresh_secs = secs.clamp(1, 60);
                    }
                }
                "compact_width" => {
                    if let Ok(width) = value.parse::<f32>() {
                        settings.compact_width = finite_clamped(
                            width,
                            settings.compact_width,
                            MIN_WINDOW_WIDTH,
                            MAX_WINDOW_WIDTH,
                        );
                    }
                }
                "standard_width" => {
                    if let Ok(width) = value.parse::<f32>() {
                        settings.standard_width = finite_clamped(
                            width,
                            settings.standard_width,
                            MIN_WINDOW_WIDTH,
                            MAX_WINDOW_WIDTH,
                        );
                    }
                }
                "launch_at_login" => settings.launch_at_login = value == "true",
                "profile_initialized" => settings.profile_initialized = value == "true",
                "data_source" if !value.trim().is_empty() => settings.data_source = value,
                other => debug!(key = other, "ignoring unknown setting"),
            }
        }
        settings.opacity = finite_clamped(
            settings.opacity,
            StoredSettings::default().opacity,
            MIN_OPACITY,
            MAX_OPACITY,
        );
        Ok(settings)
    }

    pub fn settings_revision(&self) -> Result<u64, StorageError> {
        domain_revision(&self.conn, "settings")
    }

    pub fn save_shared_settings(
        &mut self,
        source: panban_core::DataSource,
        refresh_secs: u64,
        profile_initialized: bool,
    ) -> Result<u64, StorageError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (key, value) in [
            ("data_source", source.id().to_string()),
            ("refresh_secs", refresh_secs.clamp(1, 60).to_string()),
            ("profile_initialized", profile_initialized.to_string()),
        ] {
            tx.execute(
                "INSERT INTO settings(key, value) VALUES(?, ?)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
        }
        let revision = bump_domain_revision(&tx, "settings")?;
        tx.commit()?;
        Ok(revision)
    }

    pub fn save_settings(&mut self, settings: &StoredSettings) -> Result<(), StorageError> {
        let tx = self.conn.transaction()?;
        for (key, value) in [
            ("always_on_top", settings.always_on_top.to_string()),
            (
                "opacity",
                format!(
                    "{:.3}",
                    finite_clamped(settings.opacity, 1.0, MIN_OPACITY, MAX_OPACITY)
                ),
            ),
            ("passthrough", settings.passthrough.to_string()),
            (
                "detail_opacity",
                format!(
                    "{:.3}",
                    finite_clamped(settings.detail_opacity, 1.0, MIN_OPACITY, MAX_OPACITY)
                ),
            ),
            ("compact", settings.compact.to_string()),
            ("locked", settings.locked.to_string()),
            ("refresh_secs", settings.refresh_secs.to_string()),
            ("display_style", settings.display_style.clone()),
            (
                "compact_width",
                format!(
                    "{:.0}",
                    finite_clamped(
                        settings.compact_width,
                        150.0,
                        MIN_WINDOW_WIDTH,
                        MAX_WINDOW_WIDTH
                    )
                ),
            ),
            (
                "standard_width",
                format!(
                    "{:.0}",
                    finite_clamped(
                        settings.standard_width,
                        248.0,
                        MIN_WINDOW_WIDTH,
                        MAX_WINDOW_WIDTH
                    )
                ),
            ),
            ("launch_at_login", settings.launch_at_login.to_string()),
            (
                "profile_initialized",
                settings.profile_initialized.to_string(),
            ),
            ("data_source", settings.data_source.clone()),
        ] {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ---- window geometry -------------------------------------------------

    pub fn load_window(&self, name: &str) -> Result<Option<StoredWindow>, StorageError> {
        Ok(self
            .conn
            .query_row(
                "SELECT x, y, width, height FROM window_state WHERE name = ?",
                params![name],
                |row| {
                    Ok(StoredWindow {
                        x: row.get(0)?,
                        y: row.get(1)?,
                        width: row.get::<_, i64>(2)?.clamp(1, i64::from(u32::MAX)) as u32,
                        height: row.get::<_, i64>(3)?.clamp(1, i64::from(u32::MAX)) as u32,
                    })
                },
            )
            .optional()?)
    }

    pub fn save_window(&mut self, name: &str, window: StoredWindow) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO window_state (name, x, y, width, height) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(name) DO UPDATE SET x = excluded.x, y = excluded.y,
             width = excluded.width, height = excluded.height",
            params![
                name,
                window.x,
                window.y,
                i64::from(window.width),
                i64::from(window.height)
            ],
        )?;
        Ok(())
    }

    // ---- caches ----------------------------------------------------------

    pub fn save_intraday(
        &mut self,
        source: panban_core::DataSource,
        data: &IntradayData,
        fetched_at: i64,
    ) -> Result<(), StorageError> {
        let payload = serde_json::to_string(data).map_err(|error| {
            StorageError::Corrupt(format!("serialising intraday cache: {error}"))
        })?;
        let latest_point_at = data.last().map(|point| point.timestamp);
        let trade_date = panban_core::clock::market_time(latest_point_at.unwrap_or(fetched_at))
            .map(|time| time.date_naive().to_string())
            .ok_or_else(|| StorageError::Corrupt("intraday timestamp is out of range".into()))?;
        self.conn.execute(
            "INSERT INTO intraday_cache
             (source, symbol, trade_date, latest_point_at, point_count, payload, fetched_at, version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(source, symbol, trade_date) DO UPDATE SET
             latest_point_at = excluded.latest_point_at,
             point_count = excluded.point_count,
             payload = excluded.payload,
             fetched_at = excluded.fetched_at,
             version = excluded.version
             WHERE (intraday_cache.latest_point_at IS NULL
                    OR excluded.latest_point_at >= intraday_cache.latest_point_at)
               AND excluded.point_count >= intraday_cache.point_count",
            params![
                source.id(),
                symbol_key(&data.symbol),
                trade_date,
                latest_point_at,
                data.points.len() as i64,
                payload,
                fetched_at,
                CACHE_PAYLOAD_VERSION
            ],
        )?;
        Ok(())
    }

    /// Returns the cached intraday series when it is fresh enough.
    pub fn load_intraday(
        &self,
        source: panban_core::DataSource,
        symbol: &Symbol,
        max_age_ms: i64,
        now_ms: i64,
    ) -> Result<Option<IntradayData>, StorageError> {
        let row: Option<(String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT payload, fetched_at, version FROM intraday_cache
                 WHERE source = ? AND symbol = ? ORDER BY trade_date DESC LIMIT 1",
                params![source.id(), symbol_key(symbol)],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((payload, fetched_at, version)) = row else {
            return Ok(None);
        };
        if version != CACHE_PAYLOAD_VERSION || now_ms.saturating_sub(fetched_at) > max_age_ms {
            return Ok(None);
        }
        let data: IntradayData = serde_json::from_str(&payload)
            .map_err(|error| StorageError::Corrupt(format!("intraday cache: {error}")))?;
        Ok(Some(data))
    }

    /// Caches a daily series under **the adjustment the caller requested**,
    /// which is not always the one the payload carries: a provider without
    /// adjustment support (Sina) answers every request with unadjusted bars, so
    /// keying on the payload would make a forward-adjusted lookup miss forever.
    pub fn save_kline(
        &mut self,
        source: panban_core::DataSource,
        data: &KlineData,
        requested: Adjustment,
        fetched_at: i64,
    ) -> Result<(), StorageError> {
        let payload = serde_json::to_string(data)
            .map_err(|error| StorageError::Corrupt(format!("serialising kline cache: {error}")))?;
        let coverage_start = data.bars.first().map(|bar| bar.timestamp);
        let coverage_end = data.bars.last().map(|bar| bar.timestamp);
        let latest_bar_at = data.bars.last().map(|bar| bar.timestamp);
        self.conn.execute(
            "INSERT INTO kline_cache
             (source, symbol, timeframe, requested_adjustment, actual_adjustment,
              coverage_start, coverage_end, latest_bar_at, bar_count, payload, fetched_at, version)
             VALUES (?1, ?2, 'day', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(source, symbol, timeframe, requested_adjustment) DO UPDATE SET
             actual_adjustment = excluded.actual_adjustment,
             coverage_start = excluded.coverage_start,
             coverage_end = excluded.coverage_end,
             latest_bar_at = excluded.latest_bar_at,
             bar_count = excluded.bar_count,
             payload = excluded.payload,
             fetched_at = excluded.fetched_at,
             version = excluded.version
             WHERE (kline_cache.latest_bar_at IS NULL OR excluded.latest_bar_at >= kline_cache.latest_bar_at)
               AND (excluded.bar_count >= kline_cache.bar_count
                    OR (excluded.coverage_start <= kline_cache.coverage_start
                        AND excluded.coverage_end >= kline_cache.coverage_end))",
            params![
                source.id(),
                symbol_key(&data.symbol),
                adjustment_key(requested),
                adjustment_key(data.adjustment),
                coverage_start,
                coverage_end,
                latest_bar_at,
                data.bars.len() as i64,
                payload,
                fetched_at,
                CACHE_PAYLOAD_VERSION
            ],
        )?;
        Ok(())
    }

    pub fn load_kline(
        &self,
        source: panban_core::DataSource,
        symbol: &Symbol,
        adjustment: Adjustment,
        max_age_ms: i64,
        now_ms: i64,
    ) -> Result<Option<KlineData>, StorageError> {
        let row: Option<(String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT payload, fetched_at, version FROM kline_cache
                 WHERE source = ? AND symbol = ? AND requested_adjustment = ?",
                params![source.id(), symbol_key(symbol), adjustment_key(adjustment)],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((payload, fetched_at, version)) = row else {
            return Ok(None);
        };
        if version != CACHE_PAYLOAD_VERSION || now_ms.saturating_sub(fetched_at) > max_age_ms {
            return Ok(None);
        }
        let data: KlineData = serde_json::from_str(&payload)
            .map_err(|error| StorageError::Corrupt(format!("kline cache: {error}")))?;
        Ok(Some(data))
    }

    /// Drops both series caches.
    ///
    /// Called when the data source changes: a cached series belongs to the
    /// provider that fetched it, and painting another source's bars - even for
    /// a single frame - is exactly the mixing this app does not do.
    pub fn clear_caches(&mut self) -> Result<usize, StorageError> {
        let intraday = self.conn.execute("DELETE FROM intraday_cache", [])?;
        let kline = self.conn.execute("DELETE FROM kline_cache", [])?;
        Ok(intraday + kline)
    }

    pub fn prune_caches(&mut self, older_than_ms: i64) -> Result<usize, StorageError> {
        let intraday = self.conn.execute(
            "DELETE FROM intraday_cache WHERE fetched_at < ?",
            params![older_than_ms],
        )?;
        let kline = self.conn.execute(
            "DELETE FROM kline_cache WHERE fetched_at < ?",
            params![older_than_ms],
        )?;
        Ok(intraday + kline)
    }
}

fn domain_revision(conn: &Connection, name: &str) -> Result<u64, StorageError> {
    let revision: i64 = conn.query_row(
        "SELECT revision FROM domain_state WHERE name = ?",
        params![name],
        |row| row.get(0),
    )?;
    Ok(revision.max(0) as u64)
}

fn bump_domain_revision(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<u64, StorageError> {
    let revision: i64 = tx.query_row(
        "UPDATE domain_state SET revision = revision + 1 WHERE name = ? RETURNING revision",
        params![name],
        |row| row.get(0),
    )?;
    Ok(revision.max(0) as u64)
}

fn watchlist_state(tx: &rusqlite::Transaction<'_>) -> Result<WatchlistState, StorageError> {
    let mut statement = tx.prepare(
        "SELECT code, market, name, added_at FROM watchlist ORDER BY position ASC, code, market",
    )?;
    let rows = statement.query_map([], |row| {
        let code: String = row.get(0)?;
        let market: String = row.get(1)?;
        Ok((
            code,
            market,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut items = Vec::new();
    for row in rows {
        let (code, market, name, added_at) = row?;
        if let Some(market) = market_from_key(&market) {
            items.push(WatchItem::new(Symbol::new(code, market), name, added_at));
        }
    }
    Ok(WatchlistState {
        revision: domain_revision(tx, "watchlist")?,
        items,
    })
}

fn market_key(market: Market) -> &'static str {
    match market {
        Market::Shanghai => "SH",
        Market::Shenzhen => "SZ",
        Market::Beijing => "BJ",
    }
}

fn market_from_key(key: &str) -> Option<Market> {
    match key {
        "SH" => Some(Market::Shanghai),
        "SZ" => Some(Market::Shenzhen),
        "BJ" => Some(Market::Beijing),
        _ => None,
    }
}

fn symbol_key(symbol: &Symbol) -> String {
    format!("{}:{}", market_key(symbol.market), symbol.code)
}

fn adjustment_key(adjustment: Adjustment) -> i64 {
    match adjustment {
        Adjustment::None => 0,
        Adjustment::Forward => 1,
        Adjustment::Backward => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_chart::{Bar, IntradayPoint};
    use panban_core::DataSource;
    use panban_watchlist::Market;

    fn store() -> Store {
        Store::open_in_memory().expect("in-memory store")
    }

    fn item(code: &str, market: Market, name: &str, added_at: i64) -> WatchItem {
        WatchItem::new(Symbol::new(code, market), name, added_at)
    }

    #[test]
    fn migrations_are_idempotent_and_versioned() {
        let mut store = store();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
        store.migrate().unwrap();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn a_future_schema_is_not_written_by_an_older_app() {
        let mut store = store();
        store
            .conn
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
            .unwrap();
        assert!(matches!(
            store.migrate(),
            Err(StorageError::UnsupportedVersion(version)) if version == CURRENT_SCHEMA_VERSION + 1
        ));
    }

    #[test]
    fn watchlist_round_trips_in_order() {
        let mut store = store();
        let items = vec![
            item("600519", Market::Shanghai, "贵州茅台", 100),
            item("300750", Market::Shenzhen, "宁德时代", 200),
            item("920799", Market::Beijing, "艾融软件", 300),
        ];
        store.save_watchlist(&items).unwrap();
        assert_eq!(store.load_watchlist().unwrap(), items);

        // Saving a shorter list replaces the old one (delete semantics).
        store.save_watchlist(&items[..1]).unwrap();
        assert_eq!(store.load_watchlist().unwrap().len(), 1);
    }

    #[test]
    fn unknown_market_rows_are_skipped_not_fatal() {
        let store = store();
        store
            .conn
            .execute(
                "INSERT INTO watchlist (code, market, name, position, added_at) VALUES ('00700', 'HK', '腾讯', 0, 1)",
                [],
            )
            .unwrap();
        assert!(store.load_watchlist().unwrap().is_empty());
    }

    #[test]
    fn settings_round_trip_and_clamp() {
        let mut store = store();
        assert_eq!(store.load_settings().unwrap(), StoredSettings::default());

        store
            .save_settings(&StoredSettings {
                always_on_top: false,
                opacity: 0.78,
                passthrough: true,
                detail_opacity: 0.85,
                compact: false,
                locked: true,
                refresh_secs: 10,
                display_style: "minimal".into(),
                compact_width: 152.0,
                standard_width: 260.0,
                launch_at_login: true,
                profile_initialized: true,
                data_source: "sina".into(),
            })
            .unwrap();
        let loaded = store.load_settings().unwrap();
        assert!(!loaded.always_on_top);
        assert!((loaded.opacity - 0.78).abs() < 0.001);
        assert!(loaded.passthrough);
        assert_eq!(loaded.data_source, "sina");
        assert_eq!(loaded.display_style, "minimal");
        assert!((loaded.detail_opacity - 0.85).abs() < 0.01);
        assert!(!loaded.compact);
        assert!(loaded.locked);
        assert_eq!(loaded.refresh_secs, 10);
        assert!((loaded.compact_width - 152.0).abs() < 0.5);
        assert!((loaded.standard_width - 260.0).abs() < 0.5);
        assert!(loaded.launch_at_login);
        assert!(loaded.profile_initialized);

        // Out-of-range values in the file must not reach the window.
        store
            .conn
            .execute(
                "INSERT INTO settings (key, value) VALUES ('opacity', '0.1') ON CONFLICT(key) DO UPDATE SET value = '0.1'",
                [],
            )
            .unwrap();
        assert!((store.load_settings().unwrap().opacity - MIN_OPACITY).abs() < 0.001);
        store
            .conn
            .execute(
                "INSERT INTO settings (key, value) VALUES ('detail_opacity', '0.1') ON CONFLICT(key) DO UPDATE SET value = '0.1'",
                [],
            )
            .unwrap();
        assert!((store.load_settings().unwrap().detail_opacity - MIN_OPACITY).abs() < 0.001);
    }

    #[test]
    fn non_finite_settings_fall_back_instead_of_reaching_windows() {
        let mut store = store();
        store
            .save_settings(&StoredSettings {
                opacity: f32::NAN,
                detail_opacity: f32::INFINITY,
                compact_width: f32::NAN,
                standard_width: f32::NEG_INFINITY,
                ..StoredSettings::default()
            })
            .unwrap();
        let loaded = store.load_settings().unwrap();
        assert_eq!(loaded.opacity, 1.0);
        assert_eq!(loaded.detail_opacity, 1.0);
        assert_eq!(loaded.compact_width, 150.0);
        assert_eq!(loaded.standard_width, 248.0);

        store
            .conn
            .execute(
                "UPDATE settings SET value = 'NaN' WHERE key = 'opacity'",
                [],
            )
            .unwrap();
        assert_eq!(store.load_settings().unwrap().opacity, 1.0);
    }

    #[test]
    fn window_state_upserts() {
        let mut store = store();
        assert_eq!(store.load_window("main").unwrap(), None);
        store
            .save_window(
                "main",
                StoredWindow {
                    x: 10,
                    y: 20,
                    width: 300,
                    height: 452,
                },
            )
            .unwrap();
        store
            .save_window(
                "main",
                StoredWindow {
                    x: -100,
                    y: 30,
                    width: 320,
                    height: 500,
                },
            )
            .unwrap();
        assert_eq!(
            store.load_window("main").unwrap(),
            Some(StoredWindow {
                x: -100,
                y: 30,
                width: 320,
                height: 500
            })
        );
        assert_eq!(store.load_window("detail").unwrap(), None);
    }

    fn sample_intraday() -> IntradayData {
        IntradayData {
            symbol: Symbol::new("600519", Market::Shanghai),
            pre_close: 1480.0,
            points: vec![IntradayPoint {
                timestamp: 1_796_175_000_000,
                price: 1481.0,
                avg_price: 1480.5,
                volume: 120.0,
                amount: 1_200_000.0,
            }],
        }
    }

    fn sample_kline() -> KlineData {
        KlineData {
            symbol: Symbol::new("600519", Market::Shanghai),
            adjustment: Adjustment::Forward,
            bars: vec![Bar {
                timestamp: 1_796_175_000_000,
                open: 1480.0,
                high: 1490.0,
                low: 1475.0,
                close: 1485.0,
                volume: 1200.0,
                amount: 12_000_000.0,
            }],
        }
    }

    #[test]
    fn caches_return_data_only_while_fresh() {
        let mut store = store();
        let now = 1_000_000i64;
        store
            .save_intraday(DataSource::Sina, &sample_intraday(), now)
            .unwrap();
        store
            .save_kline(DataSource::Sina, &sample_kline(), Adjustment::Forward, now)
            .unwrap();

        assert!(
            store
                .load_intraday(
                    DataSource::Sina,
                    &sample_intraday().symbol,
                    60_000,
                    now + 30_000
                )
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .load_intraday(
                    DataSource::Sina,
                    &sample_intraday().symbol,
                    60_000,
                    now + 90_000
                )
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .load_kline(
                    DataSource::Sina,
                    &sample_kline().symbol,
                    Adjustment::Forward,
                    60_000,
                    now + 10_000
                )
                .unwrap()
                .is_some()
        );
        // A different adjustment is a different cache entry.
        assert!(
            store
                .load_kline(
                    DataSource::Sina,
                    &sample_kline().symbol,
                    Adjustment::Backward,
                    60_000,
                    now
                )
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn switching_sources_drops_both_caches() {
        let mut store = store();
        store
            .save_intraday(DataSource::Sina, &sample_intraday(), 1_000)
            .unwrap();
        store
            .save_kline(
                DataSource::Sina,
                &sample_kline(),
                Adjustment::Forward,
                1_000,
            )
            .unwrap();
        assert_eq!(store.clear_caches().unwrap(), 2);
        assert!(
            store
                .load_intraday(DataSource::Sina, &sample_intraday().symbol, i64::MAX, 1_000)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .load_kline(
                    DataSource::Sina,
                    &sample_kline().symbol,
                    Adjustment::Forward,
                    i64::MAX,
                    1_000
                )
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_provider_without_adjustment_still_finds_its_own_cache() {
        let mut store = store();
        let now = 1_000_000i64;
        // Sina answers a forward-adjusted request with unadjusted bars; the
        // entry is keyed by the request, so the next lookup still hits.
        let mut data = sample_kline();
        data.adjustment = Adjustment::None;
        store
            .save_kline(DataSource::Sina, &data, Adjustment::Forward, now)
            .unwrap();
        let hit = store
            .load_kline(
                DataSource::Sina,
                &data.symbol,
                Adjustment::Forward,
                60_000,
                now + 1_000,
            )
            .unwrap()
            .expect("cached series");
        assert_eq!(hit.adjustment, Adjustment::None);
        assert!(
            store
                .load_kline(
                    DataSource::Sina,
                    &data.symbol,
                    Adjustment::Backward,
                    60_000,
                    now
                )
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn stale_payload_versions_are_ignored() {
        let mut store = store();
        let now = 1_000_000i64;
        store
            .save_intraday(DataSource::Sina, &sample_intraday(), now)
            .unwrap();
        store
            .conn
            .execute("UPDATE intraday_cache SET version = version + 100", [])
            .unwrap();
        assert!(
            store
                .load_intraday(DataSource::Sina, &sample_intraday().symbol, i64::MAX, now)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn pruning_removes_old_rows_only() {
        let mut store = store();
        store
            .save_intraday(DataSource::Sina, &sample_intraday(), 1_000)
            .unwrap();
        store
            .save_kline(
                DataSource::Sina,
                &sample_kline(),
                Adjustment::Forward,
                5_000,
            )
            .unwrap();
        assert_eq!(store.prune_caches(2_000).unwrap(), 1);
        assert!(
            store
                .load_kline(
                    DataSource::Sina,
                    &sample_kline().symbol,
                    Adjustment::Forward,
                    i64::MAX,
                    5_000
                )
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn restore_preserves_order_and_is_idempotent() {
        let mut store = store();
        let a = WatchItem::new(Symbol::new("600519", Market::Shanghai), "A", 1);
        let b = WatchItem::new(Symbol::new("300750", Market::Shenzhen), "B", 2);
        let c = WatchItem::new(Symbol::new("000001", Market::Shenzhen), "C", 3);
        store.add_watchlist(&a).unwrap();
        store.add_watchlist(&c).unwrap();
        let restored = store.restore_watchlist(&b, 1).unwrap();
        assert_eq!(
            restored
                .items
                .iter()
                .map(|item| item.symbol.code.as_str())
                .collect::<Vec<_>>(),
            vec!["600519", "300750", "000001"]
        );
        let repeated = store.restore_watchlist(&b, 0).unwrap();
        assert_eq!(repeated, restored);
    }

    #[test]
    fn stale_reorder_cannot_remove_a_concurrent_addition() {
        let mut store = store();
        let a = Symbol::new("600519", Market::Shanghai);
        let b = Symbol::new("300750", Market::Shenzhen);
        let c = Symbol::new("000001", Market::Shenzhen);
        store
            .add_watchlist(&WatchItem::new(a.clone(), "A", 1))
            .unwrap();
        store
            .add_watchlist(&WatchItem::new(b.clone(), "B", 2))
            .unwrap();
        let before_c = store.load_watchlist_state().unwrap();
        store
            .add_watchlist(&WatchItem::new(c.clone(), "C", 3))
            .unwrap();
        assert!(matches!(
            store.reorder_watchlist(&[b.clone(), a.clone()], before_c.revision),
            Err(StorageError::Conflict)
        ));
        let latest = store.load_watchlist_state().unwrap();
        let reordered = store
            .reorder_watchlist(&[b, a, c], latest.revision)
            .unwrap();
        assert_eq!(reordered.items.len(), 3);
        assert_eq!(reordered.items[0].name, "B");
        assert!(reordered.items.iter().any(|item| item.name == "C"));
    }

    #[test]
    fn concurrent_first_open_migrates_only_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("shared.sqlite3");
        std::thread::scope(|scope| {
            let first = scope.spawn(|| Store::open(&path));
            let second = scope.spawn(|| Store::open(&path));
            first.join().unwrap().unwrap();
            second.join().unwrap().unwrap();
        });
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn caches_are_isolated_by_source() {
        let mut store = store();
        let mut eastmoney = sample_kline();
        eastmoney.bars[0].close = 1500.0;
        store
            .save_kline(
                DataSource::Sina,
                &sample_kline(),
                Adjustment::Forward,
                1_000,
            )
            .unwrap();
        store
            .save_kline(
                DataSource::Eastmoney,
                &eastmoney,
                Adjustment::Forward,
                1_000,
            )
            .unwrap();
        let sina = store
            .load_kline(
                DataSource::Sina,
                &sample_kline().symbol,
                Adjustment::Forward,
                i64::MAX,
                1_000,
            )
            .unwrap()
            .unwrap();
        let east = store
            .load_kline(
                DataSource::Eastmoney,
                &sample_kline().symbol,
                Adjustment::Forward,
                i64::MAX,
                1_000,
            )
            .unwrap()
            .unwrap();
        assert_eq!(sina.bars[0].close, 1485.0);
        assert_eq!(east.bars[0].close, 1500.0);
    }

    #[test]
    fn a_shorter_kline_cannot_replace_a_wider_series() {
        let mut store = store();
        let symbol = sample_kline().symbol;
        let mut wide = sample_kline();
        wide.bars = vec![
            wide.bars[0],
            Bar {
                timestamp: 1_796_175_000_100,
                ..wide.bars[0]
            },
        ];
        store
            .save_kline(DataSource::Sina, &wide, Adjustment::Forward, 1_000)
            .unwrap();
        let narrow = sample_kline();
        store
            .save_kline(DataSource::Sina, &narrow, Adjustment::Forward, 2_000)
            .unwrap();
        let loaded = store
            .load_kline(
                DataSource::Sina,
                &symbol,
                Adjustment::Forward,
                i64::MAX,
                2_000,
            )
            .unwrap()
            .unwrap();
        assert_eq!(loaded.bars.len(), 2);
    }

    #[test]
    fn shared_settings_do_not_overwrite_desktop_fields() {
        let mut store = store();
        store
            .save_settings(&StoredSettings {
                opacity: 0.7,
                ..Default::default()
            })
            .unwrap();
        store
            .save_shared_settings(DataSource::Eastmoney, 5, true)
            .unwrap();
        let settings = store.load_settings().unwrap();
        assert_eq!(settings.opacity, 0.7);
        assert_eq!(settings.data_source, "eastmoney");
        assert_eq!(settings.refresh_secs, 5);
    }
}
