//! Scans: how a package refreshes its tracks.

use std::path::Path;

use rusqlite::{params, OptionalExtension};

use super::{Library, LibraryError, TrackInput, UpsertStats};

impl Library {
    /// Start a scan for `package`. Returns the generation to tag rows with.
    ///
    /// # Errors
    /// If the scan can't be recorded.
    pub fn begin_scan(&self, package: &str) -> Result<i64, LibraryError> {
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
    ) -> Result<std::collections::HashMap<String, (i64, u64)>, LibraryError> {
        let mut stmt = self.conn.prepare(
            "SELECT source_id, COALESCE(mtime, 0), COALESCE(file_size, 0)
             FROM tracks WHERE source_package = ?1 AND artwork IS NOT NULL",
        )?;
        let rows = stmt.query_map([package], |r| {
            Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get::<_, u64>(2)?)))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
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
    ) -> Result<(), LibraryError> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE tracks SET scan_gen = ?3 WHERE source_package = ?1 AND source_id = ?2",
            )?;
            for id in source_ids {
                stmt.execute(params![package, id, gen])?;
            }
        }
        Ok(tx.commit()?)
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
    ) -> Result<UpsertStats, LibraryError> {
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
            // Only to tell added, updated and unchanged apart.
            let existing: Option<(Option<i64>, Option<u64>)> = tx
                .prepare_cached(
                    "SELECT mtime, file_size FROM tracks WHERE source_package = ?1 AND source_id = ?2",
                )?
                .query_row(params![package, t.source_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let title = if t.title.trim().is_empty() {
                file_stem(&t.source_id)
            } else {
                t.title.clone()
            };
            tx.prepare_cached(
                "INSERT INTO tracks (source_package, source_id, uri, title, artist_id,
                     album_id, track_no, disc_no, year, genre, duration_ms, codec,
                     sample_rate, bits_per_sample, channels, dsd_rate, bitrate_kbps,
                     file_size, mtime, artwork, scan_gen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                     ?15, ?16, ?17, ?18, ?19, ?20, ?21)
                 ON CONFLICT (source_package, source_id) DO UPDATE SET
                     uri = excluded.uri, title = excluded.title,
                     artist_id = excluded.artist_id, album_id = excluded.album_id,
                     track_no = excluded.track_no, disc_no = excluded.disc_no,
                     year = excluded.year, genre = excluded.genre,
                     duration_ms = excluded.duration_ms, codec = excluded.codec,
                     sample_rate = excluded.sample_rate,
                     bits_per_sample = excluded.bits_per_sample,
                     channels = excluded.channels, dsd_rate = excluded.dsd_rate,
                     bitrate_kbps = excluded.bitrate_kbps, file_size = excluded.file_size,
                     mtime = excluded.mtime, artwork = excluded.artwork,
                     scan_gen = excluded.scan_gen",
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
                t.duration_ms,
                t.codec,
                t.sample_rate,
                t.bits_per_sample,
                t.channels,
                t.dsd_rate,
                t.bitrate_kbps,
                t.file_size,
                t.mtime,
                t.artwork,
                gen,
            ])?;
            match existing {
                None => stats.added += 1,
                Some((mtime, size)) if mtime == t.mtime && size == t.file_size => {
                    stats.unchanged += 1;
                }
                Some(_) => stats.updated += 1,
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
    pub fn finish_scan(&mut self, package: &str, gen: i64) -> Result<u64, LibraryError> {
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
    pub fn remove_package(&mut self, package: &str) -> Result<u64, LibraryError> {
        let tx = self.conn.transaction()?;
        let removed = tx.execute("DELETE FROM tracks WHERE source_package = ?1", [package])? as u64;
        tx.execute("DELETE FROM scans WHERE source_package = ?1", [package])?;
        prune(&tx)?;
        tx.commit()?;
        Ok(removed)
    }
}

pub(super) fn lookup_artist(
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

pub(super) fn lookup_album(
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

pub(super) fn prune(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DELETE FROM albums WHERE id NOT IN (SELECT DISTINCT album_id FROM tracks WHERE album_id IS NOT NULL);
         DELETE FROM artists WHERE id NOT IN (SELECT DISTINCT artist_id FROM tracks WHERE artist_id IS NOT NULL)
             AND id NOT IN (SELECT DISTINCT artist_id FROM albums WHERE artist_id IS NOT NULL);",
    )
}

pub(super) fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map_or_else(|| path.to_string(), |s| s.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{filled, track};
    use super::super::{Library, SCHEMA_VERSION};

    #[test]
    fn upsert_counts_tracks_albums_and_artists() {
        let mut lib = Library::open_in_memory().unwrap();
        assert_eq!(lib.schema_version().unwrap(), SCHEMA_VERSION);
        let gen = lib.begin_scan("local").unwrap();
        let stats = lib
            .upsert_tracks(
                "local",
                gen,
                &[
                    track("/m/a/01.flac", "One", "Band", "First", 1),
                    track("/m/b/01.flac", "Solo", "Other", "Second", 1),
                ],
            )
            .unwrap();
        assert_eq!(stats.added, 2);
        assert_eq!(
            (
                lib.track_count().unwrap(),
                lib.album_count().unwrap(),
                lib.artist_count().unwrap()
            ),
            (2, 2, 2)
        );
    }

    #[test]
    fn rescan_keeps_touched_files_and_drops_the_rest() {
        let mut lib = filled();
        // One file unchanged, two gone, one new.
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
}
