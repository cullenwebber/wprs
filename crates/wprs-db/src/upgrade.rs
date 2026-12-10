//! `wprs_db_version` migrations and pre-update backups (ADR 0020).
//!
//! The schema check at boot ([`Database::connect`]) refuses any marker but
//! [`WPRS_DB_VERSION`]. An update moves the marker forward with
//! [`Database::migrate`] (run by `wprs update migrate` with the new binary
//! before it serves), one listed step at a time. Steps are SQL with
//! `{prefix}` standing for the table prefix. wprs_db_version 1 is the first
//! schema, so the list starts empty.

#[cfg(feature = "sqlite")]
use crate::DatabaseDriver;
use crate::{Database, DatabaseConfig, DbError, DbParam, WPRS_DB_VERSION};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Migration {
    pub from: u32,
    pub to: u32,
    pub statements: &'static [&'static str],
}

/// Every migration, oldest first.
pub const MIGRATIONS: &[Migration] = &[];

/// The `wprs_db_version` this build runs on.
pub fn target_version() -> u32 {
    WPRS_DB_VERSION.parse().unwrap_or(1)
}

/// The chain of steps from `from` to `to`.
pub fn plan(from: u32, to: u32, list: &[Migration]) -> Result<Vec<&Migration>, String> {
    if from > to {
        return Err(format!(
            "the database (wprs_db_version {from}) is newer than this wprs ({to}); restore the backup taken before the update"
        ));
    }
    let mut steps = Vec::new();
    let mut at = from;
    while at < to {
        let step = list
            .iter()
            .find(|m| m.from == at && m.to > at && m.to <= to)
            .ok_or_else(|| format!("no migration from wprs_db_version {at}"))?;
        steps.push(step);
        at = step.to;
    }
    Ok(steps)
}

impl Database {
    /// Open without the schema check, for `wprs update` only.
    pub fn open_for_upgrade(config: &DatabaseConfig) -> Result<Self, DbError> {
        Self::open(config)
    }

    /// The stored `wprs_db_version`.
    pub fn wprs_db_version(&self) -> Result<u32, DbError> {
        let table = self.table("options")?;
        let mut connection = self.connection()?;
        let value = connection
            .exec_first_bytes_any(
                &format!("SELECT option_value FROM {table} WHERE option_name = ? LIMIT 1"),
                &[DbParam::from("wprs_db_version")],
            )?
            .ok_or(DbError::MissingMarker)?;
        String::from_utf8_lossy(&value)
            .trim()
            .parse()
            .map_err(|_| DbError::MarkerVersion)
    }

    /// Run the pending migrations up to this build's version. Returns the
    /// version before and after.
    pub fn migrate(&self) -> Result<(u32, u32), String> {
        self.migrate_with(MIGRATIONS, target_version())
    }

    fn migrate_with(&self, list: &[Migration], to: u32) -> Result<(u32, u32), String> {
        let from = self.wprs_db_version().map_err(|e| e.to_string())?;
        let steps = plan(from, to, list)?;
        let table = self.table("options").map_err(|e| e.to_string())?;
        let mut connection = self.connection().map_err(|e| e.to_string())?;
        for step in steps {
            for sql in step.statements {
                connection
                    .exec_drop_any(&sql.replace("{prefix}", self.prefix()), &[])
                    .map_err(|e| format!("migration {} to {}: {e}", step.from, step.to))?;
            }
            connection
                .exec_drop_any(
                    &format!("UPDATE {table} SET option_value = ? WHERE option_name = ?"),
                    &[
                        DbParam::from(step.to.to_string().as_str()),
                        DbParam::from("wprs_db_version"),
                    ],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok((from, to))
    }
}

/// Back up a SQLite database online (`VACUUM INTO`) to a file next to it.
/// Other engines return None: the caller uses the export path instead.
pub fn backup_sqlite(config: &DatabaseConfig, label: &str) -> Result<Option<PathBuf>, String> {
    #[cfg(feature = "sqlite")]
    if config.resolved_driver().map_err(|e| e.to_string())? == DatabaseDriver::Sqlite {
        let path = config.sqlite_path().map_err(|e| e.to_string())?;
        if path == ":memory:" {
            return Err("an in-memory database cannot be backed up".into());
        }
        let label: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let dest = PathBuf::from(format!("{path}.backup-{label}-{}", unix_now()));
        let conn = rusqlite::Connection::open(&path).map_err(|e| e.to_string())?;
        conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])
            .map_err(|e| format!("VACUUM INTO: {e}"))?;
        return Ok(Some(dest));
    }
    let _ = (config, label);
    Ok(None)
}

/// Copy a SQLite backup back into the live database with SQLite's online
/// backup API, safe while other connections hold it open.
pub fn restore_sqlite(config: &DatabaseConfig, backup: &Path) -> Result<bool, String> {
    #[cfg(feature = "sqlite")]
    if config.resolved_driver().map_err(|e| e.to_string())? == DatabaseDriver::Sqlite {
        let path = config.sqlite_path().map_err(|e| e.to_string())?;
        let source = rusqlite::Connection::open_with_flags(
            backup,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| format!("{}: {e}", backup.display()))?;
        let mut live = rusqlite::Connection::open(&path).map_err(|e| e.to_string())?;
        live.busy_timeout(std::time::Duration::from_secs(30))
            .map_err(|e| e.to_string())?;
        let copy = rusqlite::backup::Backup::new(&source, &mut live).map_err(|e| e.to_string())?;
        copy.run_to_completion(256, std::time::Duration::from_millis(50), None)
            .map_err(|e| format!("restoring {}: {e}", backup.display()))?;
        return Ok(true);
    }
    let _ = (config, backup);
    Ok(false)
}

#[cfg(feature = "sqlite")]
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &[Migration] = &[
        Migration {
            from: 1,
            to: 2,
            statements: &[],
        },
        Migration {
            from: 2,
            to: 3,
            statements: &[],
        },
    ];

    #[test]
    fn plans_chains() {
        assert_eq!(plan(1, 1, LIST).unwrap().len(), 0);
        assert_eq!(plan(1, 3, LIST).unwrap().len(), 2);
        assert_eq!(plan(2, 3, LIST).unwrap()[0].to, 3);
        assert!(plan(3, 1, LIST).unwrap_err().contains("newer"));
        assert!(
            plan(1, 4, LIST)
                .unwrap_err()
                .contains("no migration from wprs_db_version 3")
        );
        assert_eq!(target_version(), 1);
        assert!(MIGRATIONS.is_empty() || plan(1, target_version(), MIGRATIONS).is_ok());
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_online_backup_and_restore_round_trip() {
        let dir = std::env::temp_dir().join(format!("wprs-db-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("site.sqlite");
        let cfg = DatabaseConfig::sqlite(db_path.to_string_lossy());
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE wp_options (option_name TEXT PRIMARY KEY, option_value TEXT)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO wp_options VALUES ('blogname', 'Before Update')",
            [],
        )
        .unwrap();

        let backup = backup_sqlite(&cfg, "1.0.0-to-1.0.1")
            .unwrap()
            .expect("sqlite backup path");
        assert!(backup.exists());

        conn.execute(
            "UPDATE wp_options SET option_value = 'Corrupted' WHERE option_name = 'blogname'",
            [],
        )
        .unwrap();

        assert!(restore_sqlite(&cfg, &backup).unwrap());
        let restored: String = conn
            .query_row(
                "SELECT option_value FROM wp_options WHERE option_name = 'blogname'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(restored, "Before Update");
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
