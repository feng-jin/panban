//! Daemon-owned SQLite persistence: watchlist, shared settings and chart caches.
//!
//! The current schema is installed in one transaction. Schema 3 is migrated
//! once to schema 4 after saving a backup; other older schemas are rejected
//! without modifying the file and reset the local profile to start fresh.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_watchlist::{Market, Symbol, WatchItem};
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

pub const CURRENT_SCHEMA_VERSION: i64 = 4;
/// The only older schema that can be migrated in place.
const MIGRATABLE_SCHEMA_VERSION: i64 = 3;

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
    #[error("数据库版本 {0} 与当前应用不兼容；原文件未被修改，请重置本地数据")]
    UnsupportedVersion(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSettings {
    pub refresh_secs: u64,
    pub data_source: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CachedSeries<T> {
    pub data: T,
    pub fetched_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchlistState {
    pub revision: u64,
    pub items: Vec<WatchItem>,
}

pub struct Store {
    conn: Connection,
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(
                code.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

fn retry_busy<T>(mut operation: impl FnMut() -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match operation() {
            Err(error) if is_busy(&error) && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result,
        }
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn sidecar_present(path: &Path, suffix: &str) -> bool {
    std::fs::metadata(sidecar(path, suffix)).is_ok_and(|meta| meta.len() > 0)
}

/// Reads `PRAGMA user_version` straight out of the 100-byte SQLite header.
/// This never opens the database through SQLite, so it cannot create WAL/shm
/// files or replay a hot journal in the original profile.
fn header_schema_version(path: &Path) -> Option<i64> {
    let mut file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() == 0 {
        return Some(0);
    }
    let mut header = [0u8; 100];
    file.read_exact(&mut header).ok()?;
    if &header[..16] != b"SQLite format 3\0" {
        return None;
    }
    Some(i64::from(i32::from_be_bytes([
        header[60], header[61], header[62], header[63],
    ])))
}

/// Determines the schema version without writing to the profile. If a WAL or
/// rollback journal may hold a newer committed state, SQLite is run on a
/// private copy instead; any failure returns `None` and the caller refuses to
/// start rather than risk opening an unknown schema read-write.
fn probe_schema_version(path: &Path) -> Option<i64> {
    if !sidecar_present(path, "-wal") && !sidecar_present(path, "-journal") {
        return header_schema_version(path);
    }
    let directory = tempfile::tempdir().ok()?;
    let name = path.file_name()?;
    let copy = directory.path().join(name);
    std::fs::copy(path, &copy).ok()?;
    for suffix in ["-wal", "-journal"] {
        let source = sidecar(path, suffix);
        if source.exists() {
            std::fs::copy(&source, sidecar(&copy, suffix)).ok()?;
        }
    }
    // `-shm` is not copied: SQLite rebuilds it for the copy.
    let connection = Connection::open(&copy).ok()?;
    connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .ok()
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| StorageError::Open(format!("{}: {error}", parent.display())))?;
        }
        // Reject an incompatible file before it is ever opened read-write.
        // A version we cannot determine without touching the profile is a
        // refusal too: do not let SQLite recover an unknown schema in place.
        if path.exists() {
            let Some(version) = probe_schema_version(path) else {
                return Err(StorageError::Open(format!(
                    "{}: 无法在不修改数据库的情况下读取 schema 版本；原文件未被修改，请备份后重置本地数据",
                    path.display()
                )));
            };
            if version != 0
                && version != CURRENT_SCHEMA_VERSION
                && version != MIGRATABLE_SCHEMA_VERSION
            {
                return Err(StorageError::UnsupportedVersion(version));
            }
        }
        let conn = Connection::open(path)
            .map_err(|error| StorageError::Open(format!("{}: {error}", path.display())))?;
        Self::from_connection(conn, Some(path))
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::from_connection(Connection::open_in_memory()?, None)
    }

    fn from_connection(conn: Connection, path: Option<&Path>) -> Result<Self, StorageError> {
        let mut conn = conn;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version != 0 && version != CURRENT_SCHEMA_VERSION && version != MIGRATABLE_SCHEMA_VERSION
        {
            return Err(StorageError::UnsupportedVersion(version));
        }
        // Two instances (or a backup tool) can hold the write lock for a moment.
        // Set the timeout before WAL setup or a migration, which take the lock.
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        if version == MIGRATABLE_SCHEMA_VERSION {
            if let Some(path) = path {
                backup_before_migration(&conn, path, version)?;
            }
            migrate_schema(&mut conn)?;
        }
        retry_busy(|| conn.pragma_update(None, "journal_mode", "WAL"))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut store = Self { conn };
        store.initialize()?;
        Ok(store)
    }

    fn initialize(&mut self) -> Result<(), StorageError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let tx = loop {
            match self
                .conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            {
                Ok(tx) => break tx,
                Err(error) if is_busy(&error) && std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(error) => return Err(error.into()),
            }
        };
        let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version == 0 {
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
                CREATE TABLE domain_state (
                    name      TEXT PRIMARY KEY,
                    revision  INTEGER NOT NULL
                );
                CREATE TABLE kline_cache (
                    source                  TEXT    NOT NULL,
                    symbol                  TEXT    NOT NULL,
                    requested_adjustment    INTEGER NOT NULL,
                    coverage_start          INTEGER,
                    latest_bar_at           INTEGER,
                    bar_count               INTEGER NOT NULL,
                    payload                 TEXT    NOT NULL,
                    fetched_at              INTEGER NOT NULL,
                    PRIMARY KEY (source, symbol, requested_adjustment)
                );
                CREATE TABLE intraday_cache (
                    source          TEXT    NOT NULL,
                    symbol          TEXT    NOT NULL,
                    trade_date      TEXT    NOT NULL,
                    latest_point_at INTEGER,
                    point_count     INTEGER NOT NULL,
                    payload         TEXT    NOT NULL,
                    fetched_at      INTEGER NOT NULL,
                    PRIMARY KEY (source, symbol, trade_date)
                );
                INSERT INTO domain_state(name, revision) VALUES
                    ('watchlist', 0), ('settings', 0);
                "#,
            )?;
            tx.execute(
                "INSERT INTO settings(key, value) VALUES
                 ('data_source', ?1), ('refresh_secs', ?2)",
                params![
                    panban_core::DataSource::default().id(),
                    panban_core::DEFAULT_REFRESH_SECS.to_string()
                ],
            )?;
            tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
        } else if version != CURRENT_SCHEMA_VERSION {
            return Err(StorageError::UnsupportedVersion(version));
        }
        tx.commit()?;
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64, StorageError> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    // ---- watchlist -------------------------------------------------------

    pub fn load_watchlist_state(&self) -> Result<WatchlistState, StorageError> {
        Ok(WatchlistState {
            revision: domain_revision(&self.conn, "watchlist")?,
            items: watchlist_items(&self.conn)?,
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
    #[cfg(test)]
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
        let mut refresh_secs = None;
        let mut data_source = None;
        let mut statement = self.conn.prepare("SELECT key, value FROM settings")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (key, value) = row?;
            match key.as_str() {
                "refresh_secs" => {
                    let secs = value.parse::<u64>().map_err(|error| {
                        StorageError::Corrupt(format!("refresh_secs is invalid: {error}"))
                    })?;
                    if !(panban_core::MIN_REFRESH_SECS..=panban_core::MAX_REFRESH_SECS)
                        .contains(&secs)
                    {
                        return Err(StorageError::Corrupt(format!(
                            "refresh_secs is out of range: {secs}"
                        )));
                    }
                    refresh_secs = Some(secs);
                }
                "data_source" => {
                    if value.trim().is_empty() {
                        return Err(StorageError::Corrupt("data_source is empty".into()));
                    }
                    data_source = Some(value);
                }
                other => {
                    return Err(StorageError::Corrupt(format!(
                        "unknown shared setting: {other}"
                    )));
                }
            }
        }
        Ok(StoredSettings {
            refresh_secs: refresh_secs
                .ok_or_else(|| StorageError::Corrupt("refresh_secs is missing".into()))?,
            data_source: data_source
                .ok_or_else(|| StorageError::Corrupt("data_source is missing".into()))?,
        })
    }

    pub fn settings_revision(&self) -> Result<u64, StorageError> {
        domain_revision(&self.conn, "settings")
    }

    pub fn save_shared_settings(
        &mut self,
        source: panban_core::DataSource,
        refresh_secs: u64,
    ) -> Result<u64, StorageError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (key, value) in [
            ("data_source", source.id().to_string()),
            (
                "refresh_secs",
                panban_core::clamp_refresh_secs(refresh_secs).to_string(),
            ),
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
             (source, symbol, trade_date, latest_point_at, point_count, payload, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(source, symbol, trade_date) DO UPDATE SET
             latest_point_at = excluded.latest_point_at,
             point_count = excluded.point_count,
             payload = excluded.payload,
             fetched_at = excluded.fetched_at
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
    ) -> Result<Option<CachedSeries<IntradayData>>, StorageError> {
        let row: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT payload, fetched_at FROM intraday_cache
                 WHERE source = ? AND symbol = ? ORDER BY trade_date DESC LIMIT 1",
                params![source.id(), symbol_key(symbol)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((payload, fetched_at)) = row else {
            return Ok(None);
        };
        if now_ms.saturating_sub(fetched_at) > max_age_ms {
            return Ok(None);
        }
        let data: IntradayData = serde_json::from_str(&payload)
            .map_err(|error| StorageError::Corrupt(format!("intraday cache: {error}")))?;
        Ok(Some(CachedSeries { data, fetched_at }))
    }

    /// Caches a daily series under its source, symbol and adjustment.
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
        let latest_bar_at = data.bars.last().map(|bar| bar.timestamp);
        self.conn.execute(
            "INSERT INTO kline_cache
             (source, symbol, requested_adjustment, coverage_start,
              latest_bar_at, bar_count, payload, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(source, symbol, requested_adjustment) DO UPDATE SET
             coverage_start = excluded.coverage_start,
             latest_bar_at = excluded.latest_bar_at,
             bar_count = excluded.bar_count,
             payload = excluded.payload,
             fetched_at = excluded.fetched_at
             WHERE (kline_cache.latest_bar_at IS NULL OR excluded.latest_bar_at >= kline_cache.latest_bar_at)
               AND excluded.bar_count >= kline_cache.bar_count",
            params![
                source.id(),
                symbol_key(&data.symbol),
                adjustment_key(requested),
                coverage_start,
                latest_bar_at,
                data.bars.len() as i64,
                payload,
                fetched_at,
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
    ) -> Result<Option<CachedSeries<KlineData>>, StorageError> {
        let row: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT payload, fetched_at FROM kline_cache
                 WHERE source = ? AND symbol = ? AND requested_adjustment = ?",
                params![source.id(), symbol_key(symbol), adjustment_key(adjustment)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((payload, fetched_at)) = row else {
            return Ok(None);
        };
        if now_ms.saturating_sub(fetched_at) > max_age_ms {
            return Ok(None);
        }
        let data: KlineData = serde_json::from_str(&payload)
            .map_err(|error| StorageError::Corrupt(format!("kline cache: {error}")))?;
        Ok(Some(CachedSeries { data, fetched_at }))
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

/// Saves the pre-migration database next to the live file. The backup uses
/// SQLite's own snapshot (`VACUUM INTO`), so uncheckpointed WAL rows are
/// included and the original file is only read.
fn backup_before_migration(
    conn: &Connection,
    path: &Path,
    version: i64,
) -> Result<(), StorageError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| StorageError::Open(format!("无效的数据库路径：{}", path.display())))?;
    let base = format!("{name}.v{version}.bak");
    let mut target = parent.join(&base);
    let mut suffix = 1;
    while target.exists() {
        target = parent.join(format!("{base}.{suffix}"));
        suffix += 1;
    }
    let target = target
        .to_str()
        .ok_or_else(|| StorageError::Open("数据库备份路径不是 UTF-8".into()))?;
    conn.execute("VACUUM INTO ?1", params![target])?;
    Ok(())
}

fn migrate_schema(conn: &mut Connection) -> Result<(), StorageError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let tx = loop {
        match conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) {
            Ok(tx) => break tx,
            Err(error) if is_busy(&error) && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(error) => return Err(error.into()),
        }
    };
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        MIGRATABLE_SCHEMA_VERSION => migrate_from_3(&tx)?,
        CURRENT_SCHEMA_VERSION => {}
        other => return Err(StorageError::UnsupportedVersion(other)),
    }
    tx.commit()?;
    Ok(())
}

/// Schema 3 kept desktop settings and window state in SQLite. Schema 4 keeps
/// only the shared watchlist/settings data in the database, drops the old
/// caches, and moves window state to `desktop.json`. Copy the durable rows and
/// replace the cache tables in the same transaction as the version bump.
fn migrate_from_3(tx: &rusqlite::Transaction<'_>) -> Result<(), StorageError> {
    tx.execute_batch(
        r#"
        CREATE TABLE watchlist_v4 (
            code        TEXT    NOT NULL,
            market      TEXT    NOT NULL,
            name        TEXT    NOT NULL,
            position    INTEGER NOT NULL,
            added_at    INTEGER NOT NULL,
            PRIMARY KEY (code, market)
        );
        INSERT INTO watchlist_v4(code, market, name, position, added_at)
            SELECT code, market, name, position, added_at FROM watchlist;

        CREATE TABLE settings_v4 (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        INSERT INTO settings_v4(key, value)
            SELECT key, value FROM settings
            WHERE key IN ('data_source', 'refresh_secs');

        CREATE TABLE domain_state_v4 (
            name      TEXT PRIMARY KEY,
            revision  INTEGER NOT NULL
        );
        INSERT INTO domain_state_v4(name, revision)
            SELECT name, revision FROM domain_state
            WHERE name IN ('watchlist', 'settings');
        INSERT OR IGNORE INTO domain_state_v4(name, revision) VALUES
            ('watchlist', 0), ('settings', 0);

        DROP TABLE IF EXISTS kline_cache;
        DROP TABLE IF EXISTS intraday_cache;
        CREATE TABLE kline_cache (
            source                  TEXT    NOT NULL,
            symbol                  TEXT    NOT NULL,
            requested_adjustment    INTEGER NOT NULL,
            coverage_start          INTEGER,
            latest_bar_at           INTEGER,
            bar_count               INTEGER NOT NULL,
            payload                 TEXT    NOT NULL,
            fetched_at              INTEGER NOT NULL,
            PRIMARY KEY (source, symbol, requested_adjustment)
        );
        CREATE TABLE intraday_cache (
            source          TEXT    NOT NULL,
            symbol          TEXT    NOT NULL,
            trade_date      TEXT    NOT NULL,
            latest_point_at INTEGER,
            point_count     INTEGER NOT NULL,
            payload         TEXT    NOT NULL,
            fetched_at      INTEGER NOT NULL,
            PRIMARY KEY (source, symbol, trade_date)
        );

        DROP TABLE watchlist;
        DROP TABLE settings;
        DROP TABLE domain_state;
        DROP TABLE IF EXISTS window_state;

        ALTER TABLE watchlist_v4 RENAME TO watchlist;
        ALTER TABLE settings_v4 RENAME TO settings;
        ALTER TABLE domain_state_v4 RENAME TO domain_state;
        "#,
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO settings(key, value) VALUES
         ('data_source', ?1), ('refresh_secs', ?2)",
        params![
            panban_core::DataSource::default().id(),
            panban_core::DEFAULT_REFRESH_SECS.to_string()
        ],
    )?;
    tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    Ok(())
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

fn watchlist_items(conn: &Connection) -> Result<Vec<WatchItem>, StorageError> {
    let mut statement = conn.prepare(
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
        let market = market_from_key(&market).ok_or_else(|| {
            StorageError::Corrupt(format!("watchlist {code} has unknown market {market}"))
        })?;
        items.push(WatchItem::new(Symbol::new(code, market), name, added_at));
    }
    Ok(items)
}

fn watchlist_state(tx: &rusqlite::Transaction<'_>) -> Result<WatchlistState, StorageError> {
    Ok(WatchlistState {
        revision: domain_revision(tx, "watchlist")?,
        items: watchlist_items(tx)?,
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

    const V3_SCHEMA: &str = r#"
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
            name   TEXT PRIMARY KEY,
            x      INTEGER NOT NULL,
            y      INTEGER NOT NULL,
            width  INTEGER NOT NULL,
            height INTEGER NOT NULL
        );
        CREATE TABLE domain_state (
            name     TEXT PRIMARY KEY,
            revision INTEGER NOT NULL
        );
        CREATE TABLE kline_cache (
            source               TEXT    NOT NULL,
            symbol               TEXT    NOT NULL,
            timeframe            TEXT    NOT NULL,
            requested_adjustment INTEGER NOT NULL,
            actual_adjustment    INTEGER NOT NULL,
            coverage_start       INTEGER,
            coverage_end         INTEGER,
            latest_bar_at        INTEGER,
            bar_count            INTEGER NOT NULL,
            payload              TEXT    NOT NULL,
            fetched_at           INTEGER NOT NULL,
            version              INTEGER NOT NULL,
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
        PRAGMA user_version = 3;
    "#;

    fn write_v3_database(path: &Path, populate: bool) {
        let conn = Connection::open(path).unwrap();
        conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
        conn.execute_batch(V3_SCHEMA).unwrap();
        if populate {
            conn.execute_batch(
                r#"
                INSERT INTO watchlist(code, market, name, position, added_at) VALUES
                    ('600519', 'SH', '贵州茅台', 0, 100),
                    ('000001', 'SZ', '平安银行', 1, 200);
                INSERT INTO settings(key, value) VALUES
                    ('data_source', 'sina'),
                    ('refresh_secs', '10'),
                    ('profile_initialized', 'true'),
                    ('always_on_top', 'true'),
                    ('opacity', '0.6');
                INSERT INTO domain_state(name, revision) VALUES
                    ('watchlist', 7), ('settings', 4);
                INSERT INTO window_state(name, x, y, width, height) VALUES
                    ('main', 1, 2, 3, 4);
                INSERT INTO kline_cache(
                    source, symbol, timeframe, requested_adjustment, actual_adjustment,
                    coverage_start, coverage_end, latest_bar_at, bar_count, payload,
                    fetched_at, version
                ) VALUES (
                    'sina', 'SH:600519', 'day', 1, 1,
                    1000, 2000, 2000, 1, 'old-cache',
                    1000, 1
                );
                INSERT INTO intraday_cache(
                    source, symbol, trade_date, latest_point_at, point_count, payload,
                    fetched_at, version
                ) VALUES (
                    'sina', 'SH:600519', '2026-12-01', 1000, 1, 'old-cache',
                    1000, 1
                );
                "#,
            )
            .unwrap();
        }
    }

    #[test]
    fn the_current_schema_reopens_without_changes() {
        let mut store = store();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
        store.initialize().unwrap();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn an_incompatible_schema_is_rejected_without_advancing_it() {
        let mut store = store();
        for version in [CURRENT_SCHEMA_VERSION - 2, CURRENT_SCHEMA_VERSION + 1] {
            store
                .conn
                .pragma_update(None, "user_version", version)
                .unwrap();
            assert!(matches!(
                store.initialize(),
                Err(StorageError::UnsupportedVersion(rejected)) if rejected == version
            ));
            assert_eq!(store.schema_version().unwrap(), version);
        }
    }

    #[test]
    fn opening_an_incompatible_file_does_not_modify_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("panban.sqlite3");
        {
            let store = Store::open(&path).unwrap();
            store
                .conn
                .pragma_update(None, "journal_mode", "DELETE")
                .unwrap();
            store
                .conn
                .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION - 2)
                .unwrap();
        }
        let before = std::fs::read(&path).unwrap();

        assert!(matches!(
            Store::open(&path),
            Err(StorageError::UnsupportedVersion(version)) if version == CURRENT_SCHEMA_VERSION - 2
        ));
        assert_eq!(std::fs::read(path).unwrap(), before);
    }

    #[test]
    fn opening_an_incompatible_wal_file_creates_no_sidecars() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("panban.sqlite3");
        {
            let store = Store::open(&path).unwrap();
            store
                .conn
                .pragma_update(None, "journal_mode", "WAL")
                .unwrap();
            store
                .conn
                .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
                .unwrap();
        }
        let before_bytes = std::fs::read(&path).unwrap();
        let mut names_before: Vec<_> = directory
            .path()
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names_before.sort();

        assert!(matches!(
            Store::open(&path),
            Err(StorageError::UnsupportedVersion(version)) if version == CURRENT_SCHEMA_VERSION + 1
        ));
        let mut names_after: Vec<_> = directory
            .path()
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names_after.sort();
        assert_eq!(names_before, names_after);
        assert_eq!(std::fs::read(&path).unwrap(), before_bytes);
    }

    #[test]
    fn schema_three_migrates_watchlist_and_settings_with_a_backup() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("panban.sqlite3");
        write_v3_database(&path, true);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);

        let watchlist = store.load_watchlist_state().unwrap();
        assert_eq!(watchlist.revision, 7);
        assert_eq!(watchlist.items.len(), 2);
        assert_eq!(
            watchlist.items[0].symbol,
            Symbol::new("600519", Market::Shanghai)
        );
        assert_eq!(watchlist.items[0].name, "贵州茅台");
        assert_eq!(watchlist.items[0].added_at, 100);
        assert_eq!(
            watchlist.items[1].symbol,
            Symbol::new("000001", Market::Shenzhen)
        );
        assert_eq!(watchlist.items[1].name, "平安银行");
        assert_eq!(watchlist.items[1].added_at, 200);

        let settings = store.load_settings().unwrap();
        assert_eq!(settings.data_source, "sina");
        assert_eq!(settings.refresh_secs, 10);
        assert_eq!(store.settings_revision().unwrap(), 4);

        // Caches and window_state are disposable and must not survive.
        assert!(
            store
                .load_kline(
                    DataSource::Sina,
                    &Symbol::new("600519", Market::Shanghai),
                    Adjustment::Forward,
                    i64::MAX,
                    1_000,
                )
                .unwrap()
                .is_none()
        );
        let legacy: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'window_state'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(legacy, 0);

        let backup = directory.path().join("panban.sqlite3.v3.bak");
        assert!(backup.exists(), "migration must save the schema-3 database");
        let backup_conn = Connection::open(&backup).unwrap();
        let backup_version: i64 = backup_conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(backup_version, 3);
        let backup_rows: i64 = backup_conn
            .query_row("SELECT COUNT(*) FROM watchlist", [], |row| row.get(0))
            .unwrap();
        assert_eq!(backup_rows, 2);

        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
        assert_eq!(reopened.load_watchlist_state().unwrap(), watchlist);
        let backups = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak"))
            .count();
        assert_eq!(backups, 1, "a migrated profile is not backed up again");
    }

    #[test]
    fn schema_three_migration_fills_missing_shared_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("panban.sqlite3");
        write_v3_database(&path, false);

        let store = Store::open(&path).unwrap();
        let settings = store.load_settings().unwrap();
        assert_eq!(settings.data_source, DataSource::default().id());
        assert_eq!(settings.refresh_secs, panban_core::DEFAULT_REFRESH_SECS);
        assert_eq!(store.settings_revision().unwrap(), 0);
        assert_eq!(store.load_watchlist_state().unwrap().revision, 0);
    }

    #[test]
    fn a_failed_schema_three_migration_leaves_the_original_file_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("panban.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                CREATE TABLE window_state (
                    name TEXT PRIMARY KEY,
                    x INTEGER NOT NULL,
                    y INTEGER NOT NULL,
                    width INTEGER NOT NULL,
                    height INTEGER NOT NULL
                );
                CREATE TABLE domain_state (name TEXT PRIMARY KEY, revision INTEGER NOT NULL);
                CREATE TABLE kline_cache (
                    source TEXT NOT NULL,
                    symbol TEXT NOT NULL,
                    timeframe TEXT NOT NULL,
                    requested_adjustment INTEGER NOT NULL,
                    actual_adjustment INTEGER NOT NULL,
                    coverage_start INTEGER,
                    coverage_end INTEGER,
                    latest_bar_at INTEGER,
                    bar_count INTEGER NOT NULL,
                    payload TEXT NOT NULL,
                    fetched_at INTEGER NOT NULL,
                    version INTEGER NOT NULL,
                    PRIMARY KEY (source, symbol, timeframe, requested_adjustment)
                );
                CREATE TABLE intraday_cache (
                    source TEXT NOT NULL,
                    symbol TEXT NOT NULL,
                    trade_date TEXT NOT NULL,
                    latest_point_at INTEGER,
                    point_count INTEGER NOT NULL,
                    payload TEXT NOT NULL,
                    fetched_at INTEGER NOT NULL,
                    version INTEGER NOT NULL,
                    PRIMARY KEY (source, symbol, trade_date)
                );
                PRAGMA user_version = 3;
                "#,
            )
            .unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(Store::open(&path), Err(StorageError::Sqlite(_))));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(directory.path().join("panban.sqlite3.v3.bak").exists());
    }

    #[test]
    fn the_current_schema_has_no_legacy_objects() {
        let store = store();
        let legacy_tables: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'window_state'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(legacy_tables, 0);
        let columns = store
            .conn
            .prepare("PRAGMA table_info(kline_cache)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            columns,
            [
                "source",
                "symbol",
                "requested_adjustment",
                "coverage_start",
                "latest_bar_at",
                "bar_count",
                "payload",
                "fetched_at",
            ]
        );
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
        assert_eq!(store.load_watchlist_state().unwrap().items, items);

        // Saving a shorter list replaces the old one (delete semantics).
        store.save_watchlist(&items[..1]).unwrap();
        assert_eq!(store.load_watchlist_state().unwrap().items.len(), 1);
    }

    #[test]
    fn unknown_market_rows_are_corruption() {
        let store = store();
        store
            .conn
            .execute(
                "INSERT INTO watchlist (code, market, name, position, added_at) VALUES ('00700', 'HK', '腾讯', 0, 1)",
                [],
            )
            .unwrap();
        assert!(matches!(
            store.load_watchlist_state(),
            Err(StorageError::Corrupt(_))
        ));
    }

    #[test]
    fn shared_settings_round_trip() {
        let mut store = store();
        assert_eq!(
            store.load_settings().unwrap(),
            StoredSettings {
                refresh_secs: panban_core::DEFAULT_REFRESH_SECS,
                data_source: "sina".into(),
            }
        );
        store
            .save_shared_settings(DataSource::Eastmoney, 10)
            .unwrap();
        let loaded = store.load_settings().unwrap();
        assert_eq!(loaded.data_source, "eastmoney");
        assert_eq!(loaded.refresh_secs, 10);
    }

    #[test]
    fn invalid_shared_settings_are_corruption() {
        for (key, value) in [
            ("refresh_secs", "0"),
            ("refresh_secs", "not-a-number"),
            ("unknown_setting", "yes"),
            ("data_source", ""),
        ] {
            let store = store();
            store
                .conn
                .execute(
                    "INSERT INTO settings(key, value) VALUES(?, ?)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![key, value],
                )
                .unwrap();
            assert!(matches!(
                store.load_settings(),
                Err(StorageError::Corrupt(_))
            ));
        }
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
    fn concurrent_first_open_initializes_only_once() {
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
        assert_eq!(sina.data.bars[0].close, 1485.0);
        assert_eq!(east.data.bars[0].close, 1500.0);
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
        assert_eq!(loaded.data.bars.len(), 2);
    }
}
