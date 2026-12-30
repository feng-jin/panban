//! Schema 3 kept desktop settings and window state in SQLite. Schema 4 keeps
//! only the shared watchlist/settings data in the database, drops the old
//! caches, and moves window state to `desktop.json`. Copy the durable rows and
//! replace the cache tables in the same transaction as the version bump.
//!
//! Published migration: do not edit it after release. A later schema change
//! adds a new module and registry entry.

use rusqlite::{Transaction, params};

use crate::StorageError;

pub(crate) const FROM: i64 = 3;
pub(crate) const TO: i64 = 4;

pub(crate) fn apply(tx: &Transaction<'_>) -> Result<(), StorageError> {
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
    tx.pragma_update(None, "user_version", TO)?;
    Ok(())
}
