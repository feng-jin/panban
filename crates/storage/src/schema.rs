//! The latest SQLite schema, installed only for a brand-new database.
//!
//! Existing databases reach this shape through the continuous migration chain
//! in [`crate::migrations`]. The two paths must stay equivalent; tests compare
//! a fresh database with a migrated one.

use rusqlite::{Transaction, params};

use crate::StorageError;

/// Current schema version. Increment it whenever the database structure
/// changes, and add one migration whose target is the new version.
pub const CURRENT_SCHEMA_VERSION: i64 = 4;

const LATEST_SCHEMA: &str = r#"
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
"#;

pub(crate) fn create_latest(tx: &Transaction<'_>) -> Result<(), StorageError> {
    tx.execute_batch(LATEST_SCHEMA)?;
    tx.execute(
        "INSERT INTO settings(key, value) VALUES
         ('data_source', ?1), ('refresh_secs', ?2)",
        params![
            panban_core::DataSource::default().id(),
            panban_core::DEFAULT_REFRESH_SECS.to_string()
        ],
    )?;
    tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    Ok(())
}
