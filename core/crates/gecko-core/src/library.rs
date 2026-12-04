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

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// v2: artists, albums, artwork, audio format columns, scan generations.
pub const SCHEMA_VERSION: u32 = 2;

pub struct Library {
    conn: Connection,
}

/// A track as a package reports it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackInput {
    /// The package's own id for the track (the file path, for local files).
    pub source_id: String,
    pub uri: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub duration_ms: Option<u64>,
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub bits_per_sample: Option<u32>,
    pub channels: Option<u32>,
    /// DSD bit rate (2822400 for DSD64), for DSD files.
    pub dsd_rate: Option<u32>,
    pub bitrate_kbps: Option<u32>,
    pub file_size: Option<u64>,
    pub mtime: Option<i64>,
    /// File name of the cover in the artwork store, if any.
    pub artwork: Option<String>,
}

/// One stored track.
#[derive(Debug, Clone, PartialEq, Serialize)]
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
pub struct BrowseNode {
    /// "root", "albums", "artists", "tracks", "album:<id>", "artist:<id>",
    /// "track:<id>".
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
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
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
    pub fn open_in_memory() -> rusqlite::Result<Self> {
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
    pub fn schema_version(&self) -> rusqlite::Result<u32> {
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
    pub fn track_count(&self) -> rusqlite::Result<u64> {
        self.count("SELECT COUNT(*) FROM tracks")
    }

    /// How many albums have present tracks.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn album_count(&self) -> rusqlite::Result<u64> {
        self.count("SELECT COUNT(*) FROM albums")
    }

    /// Tracks above CD quality: more than 16-bit or 48 kHz, or DSD.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn hires_count(&self) -> rusqlite::Result<u64> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM tracks WHERE COALESCE(dsd_rate, 0) > 0
                OR COALESCE(bits_per_sample, 0) > 16 OR COALESCE(sample_rate, 0) > 48000",
            [],
            |r| r.get::<_, i64>(0).map(|n| n as u64),
        )
    }

    /// How many artists have present tracks.
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn artist_count(&self) -> rusqlite::Result<u64> {
        self.count("SELECT COUNT(*) FROM artists")
    }

    fn count(&self, sql: &str) -> rusqlite::Result<u64> {
        self.conn
            .query_row(sql, [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
    }

    /// Start a scan for `package`. Returns the generation to tag rows with.
    ///
    /// # Errors
    /// If the scan can't be recorded.
    pub fn begin_scan(&self, package: &str) -> rusqlite::Result<i64> {
        let gen: i64 = self
            .conn
            .query_row(
                "SELECT gen FROM scans WHERE source_package = ?1",
                [package],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0)
            + 1;
        self.conn.execute(
            "INSERT OR REPLACE INTO scans (source_package, gen) VALUES (?1, ?2)",
            params![package, gen],
        )?;
        Ok(gen)
    }

    /// `(mtime, file_size)` of every track `package` has, by source id, so
    /// a scanner can skip files that have not changed. Tracks without cover
    /// art are left out, so each scan looks for a cover again (one may have
    /// been added, or become readable).
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn known_files(
        &self,
        package: &str,
    ) -> rusqlite::Result<std::collections::HashMap<String, (i64, u64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT source_id, COALESCE(mtime, 0), COALESCE(file_size, 0)
             FROM tracks WHERE source_package = ?1 AND artwork IS NOT NULL",
        )?;
        let rows = stmt.query_map([package], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (r.get(1)?, r.get::<_, i64>(2)? as u64),
            ))
        })?;
        rows.collect()
    }

    /// Mark tracks the scan found unchanged as still present.
    ///
    /// # Errors
    /// If the rows can't be updated.
    pub fn touch(
        &mut self,
        package: &str,
        gen: i64,
        source_ids: &[String],
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE tracks SET scan_gen = ?3 WHERE source_package = ?1 AND source_id = ?2",
            )?;
            for id in source_ids {
                stmt.execute(params![package, id, gen])?;
            }
        }
        tx.commit()
    }

    /// Insert or update a batch of tracks in one transaction.
    ///
    /// # Errors
    /// If the transaction fails; nothing from the batch is kept then.
    pub fn upsert_tracks(
        &mut self,
        package: &str,
        gen: i64,
        tracks: &[TrackInput],
    ) -> rusqlite::Result<UpsertStats> {
        let tx = self.conn.transaction()?;
        let mut stats = UpsertStats::default();
        for t in tracks {
            let artist_id = lookup_artist(&tx, t.artist.as_deref())?;
            let album_artist = t.album_artist.as_deref().or(t.artist.as_deref());
            let album_artist_id = lookup_artist(&tx, album_artist)?;
            let album_id = match t.album.as_deref().filter(|a| !a.trim().is_empty()) {
                Some(title) => Some(lookup_album(
                    &tx,
                    title,
                    album_artist_id,
                    t.year,
                    t.artwork.as_deref(),
                )?),
                None => None,
            };
            let existing: Option<(i64, Option<i64>, Option<i64>)> = tx
                .prepare_cached(
                    "SELECT id, mtime, file_size FROM tracks WHERE source_package = ?1 AND source_id = ?2",
                )?
                .query_row(params![package, t.source_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()?;
            let title = if t.title.trim().is_empty() {
                file_stem(&t.source_id)
            } else {
                t.title.clone()
            };
            let values = params![
                package,
                t.source_id,
                t.uri,
                title,
                artist_id,
                album_id,
                t.track_no,
                t.disc_no,
                t.year,
                t.genre,
                t.duration_ms.map(|v| v as i64),
                t.codec,
                t.sample_rate,
                t.bits_per_sample,
                t.channels,
                t.dsd_rate,
                t.bitrate_kbps,
                t.file_size.map(|v| v as i64),
                t.mtime,
                t.artwork,
                gen,
            ];
            match existing {
                None => {
                    tx.prepare_cached(
                        "INSERT INTO tracks (source_package, source_id, uri, title, artist_id,
                             album_id, track_no, disc_no, year, genre, duration_ms, codec,
                             sample_rate, bits_per_sample, channels, dsd_rate, bitrate_kbps,
                             file_size, mtime, artwork, scan_gen)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                             ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                    )?
                    .execute(values)?;
                    stats.added += 1;
                }
                Some((id, mtime, size)) => {
                    let same = mtime == t.mtime && size == t.file_size.map(|v| v as i64);
                    tx.prepare_cached(
                        "UPDATE tracks SET source_package = ?1, source_id = ?2, uri = ?3,
                             title = ?4, artist_id = ?5, album_id = ?6, track_no = ?7,
                             disc_no = ?8, year = ?9, genre = ?10, duration_ms = ?11,
                             codec = ?12, sample_rate = ?13, bits_per_sample = ?14,
                             channels = ?15, dsd_rate = ?16, bitrate_kbps = ?17,
                             file_size = ?18, mtime = ?19, artwork = ?20, scan_gen = ?21
                         WHERE id = ?22",
                    )?
                    .execute(params![
                        package,
                        t.source_id,
                        t.uri,
                        title,
                        artist_id,
                        album_id,
                        t.track_no,
                        t.disc_no,
                        t.year,
                        t.genre,
                        t.duration_ms.map(|v| v as i64),
                        t.codec,
                        t.sample_rate,
                        t.bits_per_sample,
                        t.channels,
                        t.dsd_rate,
                        t.bitrate_kbps,
                        t.file_size.map(|v| v as i64),
                        t.mtime,
                        t.artwork,
                        gen,
                        id,
                    ])?;
                    if same {
                        stats.unchanged += 1;
                    } else {
                        stats.updated += 1;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(stats)
    }

    /// End a scan: remove `package`'s tracks it did not see, then empty
    /// albums and artists. Returns how many tracks were removed.
    ///
    /// # Errors
    /// If the cleanup can't be written.
    pub fn finish_scan(&mut self, package: &str, gen: i64) -> rusqlite::Result<u64> {
        let tx = self.conn.transaction()?;
        let removed = tx.execute(
            "DELETE FROM tracks WHERE source_package = ?1 AND scan_gen < ?2",
            params![package, gen],
        )? as u64;
        prune(&tx)?;
        tx.commit()?;
        Ok(removed)
    }

    /// Remove every track of `package` (it was uninstalled).
    ///
    /// # Errors
    /// If the rows can't be deleted.
    pub fn remove_package(&mut self, package: &str) -> rusqlite::Result<u64> {
        let tx = self.conn.transaction()?;
        let removed = tx.execute("DELETE FROM tracks WHERE source_package = ?1", [package])? as u64;
        tx.execute("DELETE FROM scans WHERE source_package = ?1", [package])?;
        prune(&tx)?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn track(&self, id: i64) -> rusqlite::Result<Option<TrackRow>> {
        self.conn
            .query_row(&format!("{TRACK_SELECT} WHERE t.id = ?1"), [id], track_row)
            .optional()
    }

    /// The tracks a playable node stands for, in play order.
    ///
    /// # Errors
    /// [`LibraryError::NoNode`] for an unknown or unplayable node id, or a database error.
    pub fn tracks_for(&self, node_id: &str) -> Result<Vec<TrackRow>, LibraryError> {
        let (sql, arg): (String, Option<i64>) = match parse_node(node_id)? {
            Node::Album(id) => (
                format!("{TRACK_SELECT} WHERE t.album_id = ?1 ORDER BY {ALBUM_ORDER}"),
                Some(id),
            ),
            Node::Artist(id) => (
                format!(
                    "{TRACK_SELECT} WHERE t.artist_id = ?1 OR al.artist_id = ?1
                     ORDER BY al.year, al.title, {ALBUM_ORDER}"
                ),
                Some(id),
            ),
            Node::Track(id) => (format!("{TRACK_SELECT} WHERE t.id = ?1"), Some(id)),
            Node::Tracks => (
                format!("{TRACK_SELECT} ORDER BY t.title COLLATE NOCASE"),
                None,
            ),
            _ => return Err(LibraryError::NoNode(node_id.into())),
        };
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = match arg {
            Some(a) => stmt
                .query_map([a], track_row)?
                .collect::<Result<Vec<_>, _>>()?,
            None => stmt
                .query_map([], track_row)?
                .collect::<Result<Vec<_>, _>>()?,
        };
        // An album, artist or track that exists always has tracks (empty
        // ones are pruned after each scan), so none means no such node.
        if rows.is_empty() && arg.is_some() {
            return Err(LibraryError::NoNode(node_id.into()));
        }
        Ok(rows)
    }

    /// Browse one node: its own details and a page of its children.
    ///
    /// # Errors
    /// [`LibraryError::NoNode`] for an unknown node id, or a database error.
    pub fn browse(
        &self,
        node_id: &str,
        offset: u64,
        limit: u64,
    ) -> Result<BrowsePage, LibraryError> {
        let limit = limit.clamp(1, 1000) as i64;
        let offset = offset as i64;
        match parse_node(node_id)? {
            Node::Root => {
                let children = vec![
                    folder("albums", "Albums", self.album_count()?),
                    folder("artists", "Artists", self.artist_count()?),
                    folder("tracks", "Tracks", self.track_count()?),
                ];
                Ok(BrowsePage {
                    node: folder("root", "Library", 3),
                    total: children.len() as u64,
                    children,
                })
            }
            Node::Recent => {
                // Albums newest first: rows are inserted as files are found.
                let limit = limit.min(RECENT_MAX as i64);
                let mut stmt = self.conn.prepare(&format!(
                    "{ALBUM_SELECT} ORDER BY al.id DESC LIMIT ?1 OFFSET ?2"
                ))?;
                let children = stmt
                    .query_map(params![limit, offset], album_node)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(BrowsePage {
                    node: folder("recent", "Recently added", 0),
                    children,
                    total: self.album_count()?.min(RECENT_MAX),
                })
            }
            Node::Albums => {
                let mut stmt = self.conn.prepare(&format!(
                    "{ALBUM_SELECT} ORDER BY al.title COLLATE NOCASE LIMIT ?1 OFFSET ?2"
                ))?;
                let children = stmt
                    .query_map(params![limit, offset], album_node)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(BrowsePage {
                    node: folder("albums", "Albums", 0),
                    children,
                    total: self.album_count()?,
                })
            }
            Node::Artists => {
                let mut stmt = self.conn.prepare(
                    "SELECT ar.id, ar.name,
                        (SELECT COUNT(*) FROM albums WHERE artist_id = ar.id),
                        (SELECT COUNT(*) FROM tracks WHERE artist_id = ar.id),
                        (SELECT artwork FROM albums WHERE artist_id = ar.id AND artwork IS NOT NULL LIMIT 1)
                     FROM artists ar ORDER BY ar.name COLLATE NOCASE LIMIT ?1 OFFSET ?2",
                )?;
                let children = stmt
                    .query_map(params![limit, offset], |r| {
                        let albums: i64 = r.get(2)?;
                        let tracks: i64 = r.get(3)?;
                        Ok(BrowseNode {
                            id: format!("artist:{}", r.get::<_, i64>(0)?),
                            title: r.get(1)?,
                            subtitle: Some(plural(albums, "album", tracks, "track")),
                            artwork: r.get(4)?,
                            browsable: true,
                            playable: true,
                            quality: None,
                            duration_ms: None,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(BrowsePage {
                    node: folder("artists", "Artists", 0),
                    children,
                    total: self.artist_count()?,
                })
            }
            Node::Tracks => {
                let mut stmt = self.conn.prepare(&format!(
                    "{TRACK_SELECT} ORDER BY t.title COLLATE NOCASE LIMIT ?1 OFFSET ?2"
                ))?;
                let children = stmt
                    .query_map(params![limit, offset], track_row)?
                    .map(|r| r.map(|t| track_node(&t)))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(BrowsePage {
                    node: folder("tracks", "Tracks", 0),
                    children,
                    total: self.track_count()?,
                })
            }
            Node::Album(id) => {
                let node = self
                    .conn
                    .query_row(
                        &format!("{ALBUM_SELECT} WHERE al.id = ?1"),
                        [id],
                        album_node,
                    )
                    .optional()?
                    .ok_or_else(|| LibraryError::NoNode(node_id.into()))?;
                let tracks = self.tracks_for(node_id)?;
                let total = tracks.len() as u64;
                let children = tracks
                    .iter()
                    .skip(offset as usize)
                    .take(limit as usize)
                    .map(track_node)
                    .collect();
                Ok(BrowsePage {
                    node,
                    children,
                    total,
                })
            }
            Node::Artist(id) => {
                let name: String = self
                    .conn
                    .query_row("SELECT name FROM artists WHERE id = ?1", [id], |r| r.get(0))
                    .optional()?
                    .ok_or_else(|| LibraryError::NoNode(node_id.into()))?;
                let mut stmt = self.conn.prepare(&format!(
                    "{ALBUM_SELECT} WHERE al.artist_id = ?1
                        OR al.id IN (SELECT album_id FROM tracks WHERE artist_id = ?1)
                     ORDER BY al.year, al.title COLLATE NOCASE LIMIT ?2 OFFSET ?3"
                ))?;
                let children = stmt
                    .query_map(params![id, limit, offset], album_node)?
                    .collect::<Result<Vec<_>, _>>()?;
                let total: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM albums al WHERE al.artist_id = ?1
                        OR al.id IN (SELECT album_id FROM tracks WHERE artist_id = ?1)",
                    [id],
                    |r| r.get(0),
                )?;
                let total = total as u64;
                Ok(BrowsePage {
                    node: BrowseNode {
                        id: node_id.into(),
                        title: name,
                        subtitle: None,
                        artwork: children.iter().find_map(|c| c.artwork.clone()),
                        browsable: true,
                        playable: true,
                        quality: None,
                        duration_ms: None,
                    },
                    children,
                    total,
                })
            }
            Node::Track(id) => {
                let t = self
                    .track(id)?
                    .ok_or_else(|| LibraryError::NoNode(node_id.into()))?;
                Ok(BrowsePage {
                    node: track_node(&t),
                    children: vec![],
                    total: 0,
                })
            }
        }
    }

    /// Titles, artists and albums matching `query` (case-insensitive).
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn search(&self, query: &str, limit: u64) -> Result<Vec<BrowseNode>, LibraryError> {
        let q = format!("%{}%", query.trim().replace('%', "\\%").replace('_', "\\_"));
        let limit = limit.clamp(1, 200) as i64;
        let mut out = Vec::new();
        let mut stmt = self.conn.prepare(
            "SELECT id, name FROM artists WHERE name LIKE ?1 ESCAPE '\\'
             ORDER BY name COLLATE NOCASE LIMIT ?2",
        )?;
        for r in stmt.query_map(params![q, limit], |r| {
            Ok(BrowseNode {
                id: format!("artist:{}", r.get::<_, i64>(0)?),
                title: r.get(1)?,
                subtitle: Some("Artist".into()),
                artwork: None,
                browsable: true,
                playable: true,
                quality: None,
                duration_ms: None,
            })
        })? {
            out.push(r?);
        }
        let mut stmt = self.conn.prepare(&format!(
            "{ALBUM_SELECT} WHERE al.title LIKE ?1 ESCAPE '\\' ORDER BY al.title COLLATE NOCASE LIMIT ?2"
        ))?;
        for r in stmt.query_map(params![q, limit], album_node)? {
            out.push(r?);
        }
        let mut stmt = self.conn.prepare(&format!(
            "{TRACK_SELECT} WHERE t.title LIKE ?1 ESCAPE '\\' ORDER BY t.title COLLATE NOCASE LIMIT ?2"
        ))?;
        for r in stmt.query_map(params![q, limit], track_row)? {
            out.push(track_node(&r?));
        }
        Ok(out)
    }
}

/// How many albums "Recently added" lists.
pub const RECENT_MAX: u64 = 50;

const TRACK_SELECT: &str = "SELECT t.id, t.source_package, t.source_id, t.uri, t.title,
        ar.name, al.title, t.album_id, t.track_no, t.disc_no, t.duration_ms, t.codec,
        t.sample_rate, t.bits_per_sample, t.dsd_rate, COALESCE(t.artwork, al.artwork)
    FROM tracks t
    LEFT JOIN artists ar ON ar.id = t.artist_id
    LEFT JOIN albums al ON al.id = t.album_id";

const ALBUM_ORDER: &str = "COALESCE(t.disc_no, 1), COALESCE(t.track_no, 0), t.title COLLATE NOCASE";

/// Album rows with artist, track count, length and best quality.
const ALBUM_SELECT: &str = "SELECT al.id, al.title, ar.name, al.year, al.artwork,
        (SELECT COUNT(*) FROM tracks WHERE album_id = al.id),
        (SELECT SUM(duration_ms) FROM tracks WHERE album_id = al.id),
        (SELECT MAX(dsd_rate) FROM tracks WHERE album_id = al.id),
        (SELECT MAX(bits_per_sample) FROM tracks WHERE album_id = al.id),
        (SELECT MAX(sample_rate) FROM tracks WHERE album_id = al.id AND COALESCE(dsd_rate, 0) = 0),
        (SELECT codec FROM tracks WHERE album_id = al.id LIMIT 1)
    FROM albums al LEFT JOIN artists ar ON ar.id = al.artist_id";

enum Node {
    Root,
    Recent,
    Albums,
    Artists,
    Tracks,
    Album(i64),
    Artist(i64),
    Track(i64),
}

fn parse_node(id: &str) -> Result<Node, LibraryError> {
    let bad = || LibraryError::NoNode(id.into());
    Ok(match id {
        "root" | "" => Node::Root,
        "recent" => Node::Recent,
        "albums" => Node::Albums,
        "artists" => Node::Artists,
        "tracks" => Node::Tracks,
        _ => {
            let (kind, num) = id.split_once(':').ok_or_else(bad)?;
            let num: i64 = num.parse().map_err(|_| bad())?;
            match kind {
                "album" => Node::Album(num),
                "artist" => Node::Artist(num),
                "track" => Node::Track(num),
                _ => return Err(bad()),
            }
        }
    })
}

fn folder(id: &str, title: &str, count: u64) -> BrowseNode {
    BrowseNode {
        id: id.into(),
        title: title.into(),
        subtitle: (count > 0).then(|| count.to_string()),
        artwork: None,
        browsable: true,
        playable: false,
        quality: None,
        duration_ms: None,
    }
}

fn plural(a: i64, a_word: &str, b: i64, b_word: &str) -> String {
    let s = |n: i64, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    format!("{} · {}", s(a, a_word), s(b, b_word))
}

fn track_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackRow> {
    Ok(TrackRow {
        id: r.get(0)?,
        source_package: r.get(1)?,
        source_id: r.get(2)?,
        uri: r.get(3)?,
        title: r.get(4)?,
        artist: r.get(5)?,
        album: r.get(6)?,
        album_id: r.get(7)?,
        track_no: r.get(8)?,
        disc_no: r.get(9)?,
        duration_ms: r.get::<_, Option<i64>>(10)?.map(|v| v as u64),
        codec: r.get(11)?,
        sample_rate: r.get(12)?,
        bits_per_sample: r.get(13)?,
        dsd_rate: r.get(14)?,
        artwork: r.get(15)?,
    })
}

fn track_node(t: &TrackRow) -> BrowseNode {
    BrowseNode {
        id: format!("track:{}", t.id),
        title: t.title.clone(),
        subtitle: t.artist.clone(),
        artwork: t.artwork.clone(),
        browsable: false,
        playable: true,
        quality: Some(t.quality()).filter(|q| !q.is_empty()),
        duration_ms: t.duration_ms,
    }
}

fn album_node(r: &rusqlite::Row<'_>) -> rusqlite::Result<BrowseNode> {
    let year: Option<i32> = r.get(3)?;
    let artist: Option<String> = r.get(2)?;
    let tracks: i64 = r.get(5)?;
    let best = TrackRow {
        id: 0,
        source_package: String::new(),
        source_id: String::new(),
        uri: String::new(),
        title: String::new(),
        artist: None,
        album: None,
        album_id: None,
        track_no: None,
        disc_no: None,
        duration_ms: None,
        codec: r.get(10)?,
        sample_rate: r.get(9)?,
        bits_per_sample: r.get(8)?,
        dsd_rate: r.get(7)?,
        artwork: None,
    };
    let subtitle = [
        artist,
        year.map(|y| y.to_string()),
        Some(format!(
            "{tracks} track{}",
            if tracks == 1 { "" } else { "s" }
        )),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    Ok(BrowseNode {
        id: format!("album:{}", r.get::<_, i64>(0)?),
        title: r.get(1)?,
        subtitle: Some(subtitle),
        artwork: r.get(4)?,
        browsable: true,
        playable: true,
        quality: Some(best.quality()).filter(|q| !q.is_empty()),
        duration_ms: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
    })
}

fn lookup_artist(
    tx: &rusqlite::Transaction<'_>,
    name: Option<&str>,
) -> rusqlite::Result<Option<i64>> {
    let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    tx.prepare_cached("INSERT INTO artists (name) VALUES (?1) ON CONFLICT(name) DO NOTHING")?
        .execute([name])?;
    tx.prepare_cached("SELECT id FROM artists WHERE name = ?1")?
        .query_row([name], |r| r.get(0))
        .map(Some)
}

fn lookup_album(
    tx: &rusqlite::Transaction<'_>,
    title: &str,
    artist_id: Option<i64>,
    year: Option<i32>,
    artwork: Option<&str>,
) -> rusqlite::Result<i64> {
    let title = title.trim();
    let found: Option<i64> = tx
        .prepare_cached("SELECT id FROM albums WHERE title = ?1 AND artist_id IS ?2")?
        .query_row(params![title, artist_id], |r| r.get(0))
        .optional()?;
    let id = if let Some(id) = found {
        id
    } else {
        tx.prepare_cached("INSERT INTO albums (title, artist_id) VALUES (?1, ?2)")?
            .execute(params![title, artist_id])?;
        tx.last_insert_rowid()
    };
    tx.prepare_cached(
        "UPDATE albums SET year = COALESCE(year, ?2), artwork = COALESCE(artwork, ?3) WHERE id = ?1",
    )?
    .execute(params![id, year, artwork])?;
    Ok(id)
}

fn prune(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DELETE FROM albums WHERE id NOT IN (SELECT DISTINCT album_id FROM tracks WHERE album_id IS NOT NULL);
         DELETE FROM artists WHERE id NOT IN (SELECT DISTINCT artist_id FROM tracks WHERE artist_id IS NOT NULL)
             AND id NOT IN (SELECT DISTINCT artist_id FROM albums WHERE artist_id IS NOT NULL);",
    )
}

fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map_or_else(|| path.to_string(), |s| s.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(path: &str, title: &str, artist: &str, album: &str, no: u32) -> TrackInput {
        TrackInput {
            source_id: path.into(),
            uri: path.into(),
            title: title.into(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            track_no: Some(no),
            codec: Some("FLAC".into()),
            sample_rate: Some(96_000),
            bits_per_sample: Some(24),
            mtime: Some(1),
            file_size: Some(100),
            artwork: Some("c.jpg".into()),
            ..Default::default()
        }
    }

    #[test]
    fn upsert_browse_and_rescan() {
        let mut lib = Library::open_in_memory().unwrap();
        assert_eq!(lib.schema_version().unwrap(), SCHEMA_VERSION);
        let gen = lib.begin_scan("local").unwrap();
        let stats = lib
            .upsert_tracks(
                "local",
                gen,
                &[
                    track("/m/a/02.flac", "Two", "Band", "First", 2),
                    track("/m/a/01.flac", "One", "Band", "First", 1),
                    track("/m/b/01.flac", "Solo", "Other", "Second", 1),
                ],
            )
            .unwrap();
        assert_eq!(stats.added, 3);
        assert_eq!(
            (
                lib.track_count().unwrap(),
                lib.album_count().unwrap(),
                lib.artist_count().unwrap()
            ),
            (3, 2, 2)
        );

        let root = lib.browse("root", 0, 50).unwrap();
        assert_eq!(root.children.len(), 3);
        let albums = lib.browse("albums", 0, 50).unwrap();
        assert_eq!(albums.total, 2);
        assert_eq!(albums.children[0].title, "First");
        assert_eq!(albums.children[0].quality.as_deref(), Some("FLAC 24/96"));
        let album = lib.browse(&albums.children[0].id, 0, 50).unwrap();
        let titles: Vec<_> = album.children.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["One", "Two"]);
        assert_eq!(lib.tracks_for(&albums.children[0].id).unwrap().len(), 2);
        // Recently added: newest album first.
        let recent = lib.browse("recent", 0, 50).unwrap();
        assert_eq!(recent.total, 2);
        let newest = albums
            .children
            .iter()
            .map(|a| a.id.clone())
            .max_by_key(|id| id.trim_start_matches("album:").parse::<i64>().unwrap());
        assert_eq!(Some(recent.children[0].id.clone()), newest);

        let artists = lib.browse("artists", 0, 50).unwrap();
        let band = artists.children.iter().find(|a| a.title == "Band").unwrap();
        assert_eq!(lib.browse(&band.id, 0, 50).unwrap().children.len(), 1);

        assert_eq!(lib.search("sol", 10).unwrap().len(), 1);

        // Rescan: one file unchanged, one gone, one new.
        let gen = lib.begin_scan("local").unwrap();
        lib.touch("local", gen, &["/m/a/01.flac".into()]).unwrap();
        lib.upsert_tracks(
            "local",
            gen,
            &[track("/m/c/01.dsf", "Deep", "Band", "Third", 1)],
        )
        .unwrap();
        let removed = lib.finish_scan("local", gen).unwrap();
        assert_eq!(removed, 2);
        assert_eq!(lib.track_count().unwrap(), 2);
        // "Second" and "Other" went with their only track.
        assert_eq!(
            (lib.album_count().unwrap(), lib.artist_count().unwrap()),
            (2, 1)
        );
    }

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
