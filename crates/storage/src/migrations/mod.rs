//! Continuous, one-way SQLite migrations.
//!
//! Every published migration is immutable. A schema change adds one module and
//! one registry entry; the runner applies each step in order inside the same
//! transaction and verifies the target version the migration wrote. The
//! profile lock is held by the daemon, and the caller creates one pre-migration
//! backup before the first step.

use rusqlite::{Connection, Transaction};

use crate::StorageError;
use crate::schema::CURRENT_SCHEMA_VERSION;

mod v3_to_v4;

/// Schema 3 is the oldest version this code can migrate. Older databases are
/// preserved and refused with recovery guidance instead of being reset.
pub(crate) const BASELINE_SCHEMA_VERSION: i64 = 3;

pub(crate) struct Migration {
    pub(crate) from: i64,
    pub(crate) to: i64,
    pub(crate) apply: fn(&Transaction<'_>) -> Result<(), StorageError>,
}

/// Ordered chain from the baseline to [`CURRENT_SCHEMA_VERSION`]. A migration
/// is added here only after its `from` version exists; tests check that the
/// chain is contiguous and reaches the current schema exactly.
pub(crate) const MIGRATIONS: &[Migration] = &[Migration {
    from: v3_to_v4::FROM,
    to: v3_to_v4::TO,
    apply: v3_to_v4::apply,
}];

/// Whether `version` can be brought to the latest schema by the chain.
pub(crate) fn can_migrate_from(version: i64) -> bool {
    version != CURRENT_SCHEMA_VERSION && MIGRATIONS.iter().any(|step| step.from == version)
}

pub(crate) fn migrate(conn: &mut Connection) -> Result<(), StorageError> {
    migrate_with(conn, CURRENT_SCHEMA_VERSION, MIGRATIONS)
}

fn migrate_with(
    conn: &mut Connection,
    current: i64,
    migrations: &[Migration],
) -> Result<(), StorageError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let tx = loop {
        match conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) {
            Ok(tx) => break tx,
            Err(error) if crate::is_busy(&error) && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(error) => return Err(error.into()),
        }
    };
    let mut version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    while version < current {
        let migration = migrations
            .iter()
            .find(|step| step.from == version)
            .ok_or(StorageError::UnsupportedVersion(version))?;
        if migration.to <= migration.from {
            return Err(StorageError::Corrupt(format!(
                "migration {}→{} does not advance the schema",
                migration.from, migration.to
            )));
        }
        (migration.apply)(&tx)?;
        let actual: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if actual != migration.to {
            return Err(StorageError::Corrupt(format!(
                "migration {}→{} wrote user_version {actual}",
                migration.from, migration.to
            )));
        }
        version = actual;
    }
    if version != current {
        return Err(StorageError::UnsupportedVersion(version));
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn step_3_to_4(tx: &Transaction<'_>) -> Result<(), StorageError> {
        tx.execute_batch(
            "CREATE TABLE step4(value INTEGER);
             INSERT INTO step4(value) VALUES (3);
             PRAGMA user_version = 4;",
        )?;
        Ok(())
    }

    fn step_4_to_5(tx: &Transaction<'_>) -> Result<(), StorageError> {
        tx.execute_batch(
            "CREATE TABLE step5(value INTEGER);
             INSERT INTO step5(value) SELECT value + 1 FROM step4;
             PRAGMA user_version = 5;",
        )?;
        Ok(())
    }

    fn failing_step_4_to_5(tx: &Transaction<'_>) -> Result<(), StorageError> {
        tx.execute_batch(
            "CREATE TABLE step5(value INTEGER);
             INSERT INTO step5(value) SELECT value FROM missing_table;
             PRAGMA user_version = 5;",
        )?;
        Ok(())
    }

    fn wrong_target_step_4_to_5(tx: &Transaction<'_>) -> Result<(), StorageError> {
        tx.execute_batch("PRAGMA user_version = 5;")?;
        Ok(())
    }

    fn two_steps() -> [Migration; 2] {
        [
            Migration {
                from: 3,
                to: 4,
                apply: step_3_to_4,
            },
            Migration {
                from: 4,
                to: 5,
                apply: step_4_to_5,
            },
        ]
    }

    fn versioned_connection() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE step3(value INTEGER); PRAGMA user_version = 3;")
            .unwrap();
        conn.execute("INSERT INTO step3(value) VALUES (?1)", params![42])
            .unwrap();
        conn
    }

    #[test]
    fn the_registry_is_a_contiguous_chain_to_the_current_schema() {
        let mut expected = BASELINE_SCHEMA_VERSION;
        for migration in MIGRATIONS {
            assert_eq!(migration.from, expected, "migration chain has a gap");
            assert_eq!(
                migration.to,
                migration.from + 1,
                "one schema step per migration"
            );
            expected = migration.to;
        }
        assert_eq!(expected, CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn every_older_supported_version_has_a_path_to_the_latest() {
        for version in BASELINE_SCHEMA_VERSION..CURRENT_SCHEMA_VERSION {
            assert!(
                can_migrate_from(version),
                "schema {version} is supported but has no migration"
            );
        }
        assert!(!can_migrate_from(CURRENT_SCHEMA_VERSION));
        assert!(!can_migrate_from(BASELINE_SCHEMA_VERSION - 1));
        assert!(!can_migrate_from(CURRENT_SCHEMA_VERSION + 1));
    }

    #[test]
    fn several_schema_steps_run_in_order_in_one_transaction() {
        let mut conn = versioned_connection();
        migrate_with(&mut conn, 5, &two_steps()).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 5);
        let value: i64 = conn
            .query_row("SELECT value FROM step5", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, 4);
    }

    #[test]
    fn a_failing_later_step_rolls_back_every_step() {
        let mut conn = versioned_connection();
        let migrations = [
            Migration {
                from: 3,
                to: 4,
                apply: step_3_to_4,
            },
            Migration {
                from: 4,
                to: 5,
                apply: failing_step_4_to_5,
            },
        ];
        assert!(migrate_with(&mut conn, 5, &migrations).is_err());
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 3);
        let step4_tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'step4'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(step4_tables, 0);
    }

    #[test]
    fn a_migration_that_writes_the_wrong_target_version_is_rejected() {
        let mut conn = versioned_connection();
        let migrations = [Migration {
            from: 3,
            to: 4,
            apply: step_3_to_4,
        }];
        let wrong = [Migration {
            from: 3,
            to: 4,
            apply: wrong_target_step_4_to_5,
        }];
        migrate_with(&mut conn, 4, &migrations).unwrap();
        let mut conn = versioned_connection();
        assert!(matches!(
            migrate_with(&mut conn, 4, &wrong),
            Err(StorageError::Corrupt(_))
        ));
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 3);
    }
}
