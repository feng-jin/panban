//! Daemon-owned SQLite persistence: watchlist, shared settings and chart caches.
//!
//! Migrations are explicit and versioned with `PRAGMA user_version` so a
//! schema change is a numbered step instead of a best-effort `CREATE TABLE IF
//! NOT EXISTS` soup. The database is a local file in the platform config
//! directory; there is no database service.

use std::path::Path;

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_watchlist::{Market, Symbol, WatchItem};
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;
use tracing::debug;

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSettings {
    pub refresh_secs: u64,
    pub profile_initialized: bool,
    pub data_source: String,
}

impl Default for StoredSettings {
    fn default() -> Self {
        Self {
            refresh_secs: 3,
            profile_initialized: false,
            data_source: "sina".to_string(),
        }
    }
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

    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(conn: Connection) -> Result<Self, StorageError> {
        // Two instances (or a backup tool) can hold the write lock for a moment.
        // Set the timeout before WAL setup, which also takes the write lock.
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        retry_busy(|| conn.pragma_update(None, "journal_mode", "WAL"))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// Applies every migration while holding SQLite's write lock. Reading the
    /// version before that lock would let two first-run processes migrate twice.
    pub fn migrate(&mut self) -> Result<(), StorageError> {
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
            let market = market_from_key(&market).ok_or_else(|| {
                StorageError::Corrupt(format!("watchlist {code} has unknown market {market}"))
            })?;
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
        let mut settings = StoredSettings::default();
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
                    if !(1..=60).contains(&secs) {
                        return Err(StorageError::Corrupt(format!(
                            "refresh_secs is out of range: {secs}"
                        )));
                    }
                    settings.refresh_secs = secs;
                }
                "profile_initialized" => {
                    settings.profile_initialized = match value.as_str() {
                        "true" => true,
                        "false" => false,
                        _ => {
                            return Err(StorageError::Corrupt(
                                "profile_initialized is not a boolean".into(),
                            ));
                        }
                    };
                }
                "data_source" => {
                    if value.trim().is_empty() {
                        return Err(StorageError::Corrupt("data_source is empty".into()));
                    }
                    settings.data_source = value;
                }
                other => debug!(key = other, "ignoring non-shared setting"),
            }
        }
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
    ) -> Result<Option<CachedSeries<IntradayData>>, StorageError> {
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
        Ok(Some(CachedSeries { data, fetched_at }))
    }

    /// Caches a daily series under the requested adjustment. The actual value
    /// is recorded for diagnostics; Service rejects mismatched provider data.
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
    ) -> Result<Option<CachedSeries<KlineData>>, StorageError> {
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
        let market = market_from_key(&market).ok_or_else(|| {
            StorageError::Corrupt(format!("watchlist {code} has unknown market {market}"))
        })?;
        items.push(WatchItem::new(Symbol::new(code, market), name, added_at));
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
            store.load_watchlist(),
            Err(StorageError::Corrupt(_))
        ));
    }

    #[test]
    fn shared_settings_round_trip() {
        let mut store = store();
        assert_eq!(store.load_settings().unwrap(), StoredSettings::default());
        store
            .save_shared_settings(DataSource::Eastmoney, 10, true)
            .unwrap();
        let loaded = store.load_settings().unwrap();
        assert_eq!(loaded.data_source, "eastmoney");
        assert_eq!(loaded.refresh_secs, 10);
        assert!(loaded.profile_initialized);
    }

    #[test]
    fn invalid_shared_settings_are_corruption() {
        let store = store();
        for (key, value) in [
            ("refresh_secs", "0"),
            ("refresh_secs", "not-a-number"),
            ("profile_initialized", "yes"),
            ("data_source", ""),
        ] {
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
            store
                .conn
                .execute("DELETE FROM settings WHERE key = ?", params![key])
                .unwrap();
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
