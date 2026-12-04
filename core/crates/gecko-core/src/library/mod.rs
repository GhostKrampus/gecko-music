//! The library store: every track any package knows about, with artists,
//! albums and artwork, plus the browse tree that Flutter screens, Android
//! Auto and voice search all read.
//!
//! Packages own their tracks: each row records the package that added it
//! and that package's id for it. A package refreshes its tracks in a scan
//! ([`Library::begin_scan`] → [`Library::upsert_tracks`] →
//! [`Library::finish_scan`]); tracks the scan did not see are removed, and
//! artists and albums left empty go with them.
//!
//! Audio format columns (rate, depth, DSD rate, codec) are first-class so
//! screens can show and filter by quality.

mod browse;
mod scan;
#[cfg(test)]
mod testutil;

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

pub use browse::RECENT_MAX;
use browse::{track_row, TRACK_SELECT};

/// v2: artists, albums, artwork, audio format columns, scan generations.
pub const SCHEMA_VERSION: u32 = 2;

pub struct Library {
    conn: Connection,
}

/// A track as a package reports it: the SDK's [`gko_sdk::source::Track`],
/// so the host and packages share one definition.
pub use gko_sdk::source::Track as TrackInput;

/// One stored track.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct TrackRow {
    pub id: i64,
    pub source_package: String,
    pub source_id: String,
    pub uri: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_id: Option<i64>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub duration_ms: Option<u64>,
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub bits_per_sample: Option<u32>,
    pub dsd_rate: Option<u32>,
    pub artwork: Option<String>,
}

impl TrackRow {
    /// "FLAC 24/96", "DSD128", "MP3 320k": the quality badge for screens.
    #[must_use]
    pub fn quality(&self) -> String {
        let codec = self.codec.clone().unwrap_or_default();
        if let Some(r) = self.dsd_rate.filter(|r| *r > 0) {
            let base = if r % 44_100 == 0 { 44_100 } else { 48_000 };
            return format!("DSD{}", r / base);
        }
        match (self.bits_per_sample, self.sample_rate) {
            (Some(b), Some(r)) if b > 0 => {
                let khz = f64::from(r) / 1000.0;
                let khz = if khz.fract() == 0.0 {
                    format!("{khz:.0}")
                } else {
                    format!("{khz:.1}")
                };
                format!("{codec} {b}/{khz}").trim().to_string()
            }
            _ => codec,
        }
    }
}

/// Counts from one upsert batch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct UpsertStats {
    pub added: u64,
    pub updated: u64,
    pub unchanged: u64,
}

/// A node of the browse tree.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct BrowseNode {
    /// `root`, `albums`, `artists`, `tracks`, `album:<id>`, `artist:<id>`,
    /// `track:<id>`.
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub artwork: Option<String>,
    /// Has children to browse.
    pub browsable: bool,
    /// Can be played (a track, or a whole album or artist).
    pub playable: bool,
    /// Quality badge for tracks and albums ("FLAC 24/192", "DSD64").
    pub quality: Option<String>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct BrowsePage {
    pub node: BrowseNode,
    pub children: Vec<BrowseNode>,
    /// Total children, for paging.
    pub total: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error("no such node: {0}")]
    NoNode(String),
}

impl Library {
    /// Open (or create) the library database at `path` and bring its schema up to date.
    ///
    /// # Errors
    /// If the file can't be opened or a migration fails.
    pub fn open(path: &Path) -> Result<Self, LibraryError> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let lib = Library { conn };
        lib.migrate()?;
        Ok(lib)
    }

    /// A library that lives in memory only (tests and tools).
    ///
    /// # Errors
    /// If the schema can't be created.
    pub fn open_in_memory() -> Result<Self, LibraryError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let lib = Library { conn };
        lib.migrate()?;
        Ok(lib)
    }

    fn migrate(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        let current: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let current: u32 = current.and_then(|v| v.parse().ok()).unwrap_or(0);
        if current < 2 {
            // v1 held only phase 0 test rows: start fresh.
            self.conn.execute_batch(
                "DROP TABLE IF EXISTS tracks;
                 CREATE TABLE IF NOT EXISTS artists (
                     id INTEGER PRIMARY KEY,
                     name TEXT NOT NULL UNIQUE COLLATE NOCASE
                 );
                 CREATE TABLE IF NOT EXISTS albums (
                     id INTEGER PRIMARY KEY,
                     title TEXT NOT NULL COLLATE NOCASE,
                     artist_id INTEGER REFERENCES artists(id) ON DELETE SET NULL,
                     year INTEGER,
                     artwork TEXT,
                     UNIQUE (title, artist_id)
                 );
                 CREATE TABLE IF NOT EXISTS tracks (
                     id INTEGER PRIMARY KEY,
                     source_package TEXT NOT NULL,
                     source_id TEXT NOT NULL,
                     uri TEXT NOT NULL,
                     title TEXT NOT NULL,
                     artist_id INTEGER REFERENCES artists(id) ON DELETE SET NULL,
                     album_id INTEGER REFERENCES albums(id) ON DELETE SET NULL,
                     track_no INTEGER,
                     disc_no INTEGER,
                     year INTEGER,
                     genre TEXT,
                     duration_ms INTEGER,
                     codec TEXT,
                     sample_rate INTEGER,
                     bits_per_sample INTEGER,
                     channels INTEGER,
                     dsd_rate INTEGER,
                     bitrate_kbps INTEGER,
                     file_size INTEGER,
                     mtime INTEGER,
                     artwork TEXT,
                     scan_gen INTEGER NOT NULL DEFAULT 0,
                     added_at INTEGER NOT NULL DEFAULT (unixepoch()),
                     UNIQUE (source_package, source_id)
                 );
                 CREATE INDEX IF NOT EXISTS tracks_album ON tracks(album_id, disc_no, track_no);
                 CREATE INDEX IF NOT EXISTS tracks_artist ON tracks(artist_id);
                 CREATE INDEX IF NOT EXISTS tracks_title ON tracks(title COLLATE NOCASE);
                 CREATE TABLE IF NOT EXISTS scans (
                     source_package TEXT PRIMARY KEY,
                     gen INTEGER NOT NULL
                 );",
            )?;
            self.conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema', ?1)",
                params![SCHEMA_VERSION.to_string()],
            )?;
        }
        Ok(())
    }

    /// The schema version stored in the database.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn schema_version(&self) -> Result<u32, LibraryError> {
        let v: String =
            self.conn
                .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                    r.get(0)
                })?;
        Ok(v.parse().unwrap_or(0))
    }

    /// How many tracks are present.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn track_count(&self) -> Result<u64, LibraryError> {
        Ok(self.count("SELECT COUNT(*) FROM tracks")?)
    }

    /// How many albums have present tracks.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn album_count(&self) -> Result<u64, LibraryError> {
        Ok(self.count("SELECT COUNT(*) FROM albums")?)
    }

    /// Tracks above CD quality: more than 16-bit or 48 kHz, or DSD.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn hires_count(&self) -> Result<u64, LibraryError> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM tracks WHERE COALESCE(dsd_rate, 0) > 0
                OR COALESCE(bits_per_sample, 0) > 16 OR COALESCE(sample_rate, 0) > 48000",
                [],
                |r| r.get::<_, u64>(0),
            )
            .map_err(Into::into)
    }

    /// How many artists have present tracks.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn artist_count(&self) -> Result<u64, LibraryError> {
        Ok(self.count("SELECT COUNT(*) FROM artists")?)
    }

    fn count(&self, sql: &str) -> rusqlite::Result<u64> {
        self.conn.query_row(sql, [], |r| r.get::<_, u64>(0))
    }

    /// The track with library id `id`, if there is one.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn track(&self, id: i64) -> Result<Option<TrackRow>, LibraryError> {
        self.conn
            .query_row(&format!("{TRACK_SELECT} WHERE t.id = ?1"), [id], track_row)
            .optional()
            .map_err(Into::into)
    }

    /// Every row of `sql` with `params`, through `map`.
    fn rows<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, LibraryError> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(params, map)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::track;
    use super::*;

    #[test]
    fn quality_badges() {
        let mut t = lib_track();
        assert_eq!(t.quality(), "FLAC 24/44.1");
        t.dsd_rate = Some(5_644_800);
        assert_eq!(t.quality(), "DSD128");
        t.dsd_rate = None;
        t.bits_per_sample = None;
        t.codec = Some("MP3".into());
        assert_eq!(t.quality(), "MP3");
    }

    fn lib_track() -> TrackRow {
        TrackRow {
            id: 1,
            source_package: "p".into(),
            source_id: "s".into(),
            uri: "u".into(),
            title: "t".into(),
            artist: None,
            album: None,
            album_id: None,
            track_no: None,
            disc_no: None,
            duration_ms: None,
            codec: Some("FLAC".into()),
            sample_rate: Some(44_100),
            bits_per_sample: Some(24),
            dsd_rate: None,
            artwork: None,
        }
    }

    #[test]
    fn reopening_keeps_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        {
            let mut lib = Library::open(&path).unwrap();
            let gen = lib.begin_scan("p").unwrap();
            lib.upsert_tracks("p", gen, &[track("/x.flac", "X", "A", "B", 1)])
                .unwrap();
        }
        let lib = Library::open(&path).unwrap();
        assert_eq!(lib.track_count().unwrap(), 1);
        assert_eq!(lib.known_files("p").unwrap()["/x.flac"], (1, 100));
    }
}
