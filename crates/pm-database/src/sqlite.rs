//! SQLite storage, compatible with the Go implementation's file layout.
//!
//! The file is `<location>/db.sqlite` with WAL journaling. The schema, the
//! `gorp_migrations` bookkeeping table and the record encoding match
//! `base/database/storage/sqlite`, so Go and Rust can open each other's files.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use pm_dsd::format::{AUTO, CBOR, GEN_CODE, JSON, MSG_PACK, RAW, YAML};
use pm_query::Query;
use pm_record::{Key, Meta, Record};
use rusqlite::{Connection, OptionalExtension, Row};

use crate::storage::{record_matches, Storage};
use crate::{now, Error, Result};

/// Migrations as `(id, sql)`, matching the Go migration files.
const MIGRATIONS: &[(&str, &str)] = &[
    ("0_settings.sql", "PRAGMA auto_vacuum = INCREMENTAL;"),
    (
        "1_initial.sql",
        "CREATE TABLE IF NOT EXISTS records (
    key TEXT PRIMARY KEY,

    format SMALLINT,
    value  BLOB,

    created    BIGINT NOT NULL,
    modified   BIGINT NOT NULL,
    expires    BIGINT DEFAULT 0 NOT NULL,
    deleted    BIGINT DEFAULT 0 NOT NULL,
    secret     BOOLEAN DEFAULT FALSE NOT NULL,
    crownjewel BOOLEAN DEFAULT FALSE NOT NULL
);",
    ),
];

const SELECT_COLUMNS: &str =
    "SELECT key, format, value, created, modified, expires, deleted, secret, crownjewel";

/// A database backed by a single SQLite file.
pub struct SqliteStorage {
    name: String,
    conn: Mutex<Connection>,
}

impl SqliteStorage {
    /// Opens (and migrates) `<location>/db.sqlite`.
    pub fn open(name: impl Into<String>, location: impl AsRef<Path>) -> Result<SqliteStorage> {
        let location = location.as_ref();
        crate::ensure_directory(location)?;
        let path = location.join("db.sqlite");

        let conn = Connection::open(&path).map_err(|err| {
            Error::Other(format!(
                "failed to open sqlite database file '{}': {err}",
                path.display()
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(error) =
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            {
                tracing::warn!(%error, path = %path.display(), "database: failed to set 0600 permissions on sqlite file");
            }
        }
        let _: String = conn.query_row("PRAGMA journal_mode=WAL;", [], |row| row.get(0))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for suffix in ["db.sqlite-wal", "db.sqlite-shm"] {
                let sidecar = location.join(suffix);
                if sidecar.exists() {
                    if let Err(error) =
                        std::fs::set_permissions(&sidecar, std::fs::Permissions::from_mode(0o600))
                    {
                        tracing::warn!(%error, path = %sidecar.display(), "database: failed to set 0600 permissions on sqlite sidecar");
                    }
                }
            }
        }
        conn.execute_batch(
            "PRAGMA synchronous=NORMAL;
             PRAGMA cache_size=-1500;
             PRAGMA temp_store=MEMORY;",
        )?;
        conn.busy_timeout(Duration::from_millis(10000))?;

        run_migrations(&conn)?;
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_records_expires ON records (expires);
             CREATE INDEX IF NOT EXISTS idx_records_deleted ON records (deleted);",
        )?;

        Ok(SqliteStorage {
            name: name.into(),
            conn: Mutex::new(conn),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = self.conn.lock().unwrap_or_else(|error| error.into_inner());
        f(&conn)
    }
}

fn validate_format(format: u8) -> Option<u8> {
    match format {
        AUTO => Some(JSON),
        RAW | CBOR | GEN_CODE | JSON | MSG_PACK | YAML => Some(format),
        _ => None,
    }
}

fn run_migrations(conn: &Connection) -> Result<()> {
    // Same DDL sql-migrate uses.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS \"gorp_migrations\" (
            \"id\" varchar(255) not null primary key,
            \"applied_at\" datetime
        );",
    )?;

    for (id, sql) in MIGRATIONS {
        let applied = conn
            .query_row("SELECT id FROM gorp_migrations WHERE id = ?1", [id], |_| {
                Ok(())
            })
            .optional()?
            .is_some();
        if applied {
            continue;
        }

        conn.execute_batch(sql)?;
        conn.execute(
            "INSERT INTO gorp_migrations (id, applied_at) VALUES (?1, ?2)",
            rusqlite::params![id, crate::time::utc_timestamp_now()],
        )?;
    }
    Ok(())
}

fn row_to_record(name: &str, row: &Row<'_>) -> rusqlite::Result<Record> {
    let key: String = row.get(0)?;
    let format: Option<i64> = row.get(1)?;
    let data: Option<Vec<u8>> = row.get(2)?;
    let format = format
        .unwrap_or(0)
        .try_into()
        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, format.unwrap_or(0)))?;
    Ok(Record {
        key: Key::new(name, &key),
        meta: Meta {
            created: row.get(3)?,
            modified: row.get(4)?,
            expires: row.get(5)?,
            deleted: row.get(6)?,
            secret: row.get(7)?,
            cronjewel: row.get(8)?,
        },
        format,
        data: data.unwrap_or_default(),
    })
}

impl Storage for SqliteStorage {
    fn get(&self, key: &str) -> Result<Record> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "{SELECT_COLUMNS} FROM records WHERE key = ?1"
            ))?;
            stmt.query_row([key], |row| row_to_record(&self.name, row))
                .optional()?
                .ok_or(Error::StorageNotFound)
        })
    }

    fn put(&self, record: Record) -> Result<Record> {
        let format = validate_format(record.format).ok_or(Error::IncompatibleFormat)?;
        // Deleted records keep no format and no value, like in Go.
        let (format, value) = if record.meta.is_deleted() || record.data.is_empty() {
            (None, None)
        } else {
            (Some(i64::from(format)), Some(record.data.as_slice()))
        };

        self.with_conn(|conn| {
            let mut stmt = conn.prepare_cached(
                "INSERT INTO records
                    (key, format, value, created, modified, expires, deleted, secret, crownjewel)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(key) DO UPDATE SET
                    format = excluded.format,
                    value = excluded.value,
                    created = excluded.created,
                    modified = excluded.modified,
                    expires = excluded.expires,
                    deleted = excluded.deleted,
                    secret = excluded.secret,
                    crownjewel = excluded.crownjewel",
            )?;
            stmt.execute(
                rusqlite::params![
                    record.key.key,
                    format,
                    value,
                    record.meta.created,
                    record.meta.modified,
                    record.meta.expires,
                    record.meta.deleted,
                    record.meta.secret,
                    record.meta.cronjewel,
                ],
            )?;
            Ok(())
        })?;

        Ok(record)
    }

    fn put_batch(&self, records: Vec<Record>) -> Result<Vec<Record>> {
        if records.is_empty() {
            return Ok(records);
        }
        for record in &records {
            validate_format(record.format).ok_or(Error::IncompatibleFormat)?;
        }

        self.with_conn(|conn| {
            conn.execute_batch("BEGIN IMMEDIATE;")?;
            let result = (|| -> Result<()> {
                let mut stmt = conn.prepare_cached(
                    "INSERT INTO records
                        (key, format, value, created, modified, expires, deleted, secret, crownjewel)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(key) DO UPDATE SET
                        format = excluded.format,
                        value = excluded.value,
                        created = excluded.created,
                        modified = excluded.modified,
                        expires = excluded.expires,
                        deleted = excluded.deleted,
                        secret = excluded.secret,
                        crownjewel = excluded.crownjewel",
                )?;
                for record in &records {
                    let format_id = validate_format(record.format).ok_or(Error::IncompatibleFormat)?;
                    let (format, value) = if record.meta.is_deleted() || record.data.is_empty() {
                        (None, None)
                    } else {
                        (Some(i64::from(format_id)), Some(record.data.as_slice()))
                    };
                    stmt.execute(rusqlite::params![
                        record.key.key,
                        format,
                        value,
                        record.meta.created,
                        record.meta.modified,
                        record.meta.expires,
                        record.meta.deleted,
                        record.meta.secret,
                        record.meta.cronjewel,
                    ])?;
                }
                Ok(())
            })();
            match result {
                Ok(()) => {
                    conn.execute_batch("COMMIT;")?;
                    Ok(())
                }
                Err(err) => {
                    let _ = conn.execute_batch("ROLLBACK;");
                    Err(err)
                }
            }
        })?;

        Ok(records)
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare_cached("DELETE FROM records WHERE key = ?1")?;
            stmt.execute([key])?;
            Ok(())
        })
    }

    fn purge_prefix_before(&self, prefix: &str, cutoff_modified: i64) -> Result<usize> {
        self.with_conn(|conn| {
            let deleted = if let Some(upper) = next_prefix_bound(prefix) {
                let mut stmt = conn.prepare_cached(
                    "DELETE FROM records WHERE key >= ?1 AND key < ?2 AND modified < ?3",
                )?;
                stmt.execute(rusqlite::params![prefix, upper, cutoff_modified])?
            } else {
                let escaped = prefix
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                let like = format!("{escaped}%");
                let mut stmt = conn.prepare_cached(
                    "DELETE FROM records WHERE key LIKE ?1 ESCAPE '\\' AND modified < ?2",
                )?;
                stmt.execute(rusqlite::params![like, cutoff_modified])?
            };
            Ok(deleted)
        })
    }

    fn shrink_memory(&self) -> Result<()> {
        self.with_conn(|conn| {
            conn.execute_batch("PRAGMA shrink_memory;")?;
            Ok(())
        })
    }

    fn query(&self, query: &Query, local: bool, internal: bool) -> Result<Vec<Record>> {
        self.with_conn(|conn| {
            let escaped = query
                .database_key_prefix()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let like = format!("{escaped}%");
            let mut stmt = conn.prepare_cached(&format!(
                "{SELECT_COLUMNS} FROM records WHERE key LIKE ?1 ESCAPE '\\' ORDER BY rowid"
            ))?;
            let rows = stmt.query_map([like], |row| row_to_record(&self.name, row))?;

            let now = now();
            let mut records = Vec::new();
            for row in rows {
                let record = row?;
                if record_matches(&record, query, local, internal, now) {
                    records.push(record);
                }
            }
            Ok(records)
        })
    }

    fn maintain(&self) -> Result<()> {
        self.with_conn(|conn| {
            conn.execute_batch("PRAGMA incremental_vacuum(25); PRAGMA shrink_memory;")?;
            Ok(())
        })
    }

    fn maintain_thorough(&self) -> Result<()> {
        self.with_conn(|conn| {
            conn.execute_batch("PRAGMA incremental_vacuum; PRAGMA shrink_memory;")?;
            Ok(())
        })
    }

    fn maintain_record_states(&self, purge_deleted_before: i64, shadow_delete: bool) -> Result<()> {
        let now = now();
        self.with_conn(|conn| {
            if shadow_delete {
                conn.execute(
                    "UPDATE records SET format = NULL, value = NULL, deleted = ?1
                     WHERE deleted = 0 AND expires > 0 AND expires < ?1",
                    [now],
                )?;
                conn.execute(
                    "DELETE FROM records WHERE deleted > 0 AND deleted < ?1",
                    [purge_deleted_before],
                )?;
                return Ok(());
            }

            conn.execute(
                "DELETE FROM records WHERE expires > 0 AND expires < ?1",
                [now],
            )?;
            conn.execute("DELETE FROM records WHERE deleted > 0", [])?;
            Ok(())
        })
    }

    fn shutdown(&self) -> Result<()> {
        // Fold the WAL into the main file so the result is a single file.
        self.with_conn(|conn| {
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
            Ok(())
        })
    }
}

/// Computes the exclusive upper bound string for a B-tree prefix range scan.
/// Returns `None` if `prefix` is empty or consists solely of `0xFF` bytes.
fn next_prefix_bound(prefix: &str) -> Option<String> {
    let mut bytes = prefix.as_bytes().to_vec();
    while let Some(last) = bytes.pop() {
        if last < u8::MAX {
            bytes.push(last + 1);
            if let Ok(s) = String::from_utf8(bytes.clone()) {
                return Some(s);
            }
            // If incrementing broke UTF-8, continue carrying leftwards.
            bytes.pop();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryStorage;

    fn make_rec(db: &str, key: &str, modified: i64) -> Record {
        let mut meta = Meta::default();
        meta.created = modified;
        meta.modified = modified;
        Record {
            key: Key::new(db, key),
            meta,
            format: JSON,
            data: br#"{"ok":true}"#.to_vec(),
        }
    }

    #[test]
    fn sqlite_put_batch_purge_prefix_and_shrink() {
        let dir = std::env::temp_dir().join(format!("pm-db-batch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SqliteStorage::open("cache", &dir).unwrap();

        let batch = vec![
            make_rec("cache", "intel/filterlists/lists/old.com", 100),
            make_rec("cache", "intel/filterlists/lists/new.com", 200),
            make_rec("cache", "intel/filterlists/lists2/old.com", 50),
            make_rec("cache", "intel/filterlists/other/old.com", 50),
        ];
        store.put_batch(batch).unwrap();

        let removed = store
            .purge_prefix_before("intel/filterlists/lists/", 150)
            .unwrap();
        assert_eq!(removed, 1);
        assert!(store.get("intel/filterlists/lists/old.com").is_err());
        assert!(store.get("intel/filterlists/lists/new.com").is_ok());
        assert!(store.get("intel/filterlists/lists2/old.com").is_ok());
        assert!(store.get("intel/filterlists/other/old.com").is_ok());

        store.shrink_memory().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_storage_purge_prefix_before_respects_cutoff_and_prefix() {
        let mem = MemoryStorage::new();
        mem.put(make_rec("cache", "lists/a", 10)).unwrap();
        mem.put(make_rec("cache", "lists/b", 30)).unwrap();
        mem.put(make_rec("cache", "lists2/c", 10)).unwrap();
        assert_eq!(mem.purge_prefix_before("lists/", 20).unwrap(), 1);
        assert!(mem.get("lists/a").is_err());
        assert!(mem.get("lists/b").is_ok());
        assert!(mem.get("lists2/c").is_ok());
    }
}
