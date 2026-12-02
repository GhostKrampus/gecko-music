//! Library store (phase 0: schema bootstrap and counts only).

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

pub const SCHEMA_VERSION: u32 = 1;

pub struct Library {
    conn: Connection,
}

impl Library {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let lib = Library { conn };
        lib.migrate()?;
        Ok(lib)
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        let lib = Library {
            conn: Connection::open_in_memory()?,
        };
        lib.migrate()?;
        Ok(lib)
    }

    fn migrate(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS tracks (
                 id TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 artist TEXT,
                 album TEXT,
                 duration_ms INTEGER,
                 source_package TEXT NOT NULL,
                 uri TEXT NOT NULL,
                 audio_hash TEXT,
                 added_at INTEGER NOT NULL DEFAULT (unixepoch())
             );",
        )?;
        let current: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if current.is_none() {
            self.conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema', ?1)",
                params![SCHEMA_VERSION.to_string()],
            )?;
        }
        Ok(())
    }

    pub fn schema_version(&self) -> rusqlite::Result<u32> {
        let v: String =
            self.conn
                .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                    r.get(0)
                })?;
        Ok(v.parse().unwrap_or(0))
    }

    pub fn track_count(&self) -> rusqlite::Result<u64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
    }

    /// Phase 0 helper so tests and the debug screen can add a row.
    pub fn insert_track(
        &self,
        id: &str,
        title: &str,
        source_package: &str,
        uri: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO tracks (id, title, source_package, uri) VALUES (?1, ?2, ?3, ?4)",
            params![id, title, source_package, uri],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_and_counts() {
        let lib = Library::open_in_memory().unwrap();
        assert_eq!(lib.schema_version().unwrap(), SCHEMA_VERSION);
        lib.insert_track("t1", "Song", "test", "file:///a.flac")
            .unwrap();
        assert_eq!(lib.track_count().unwrap(), 1);
    }

    #[test]
    fn reopening_keeps_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        Library::open(&path)
            .unwrap()
            .insert_track("t", "x", "p", "u")
            .unwrap();
        let lib = Library::open(&path).unwrap();
        assert_eq!(lib.track_count().unwrap(), 1);
    }
}
