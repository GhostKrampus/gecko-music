//! The browse tree and search: the nodes screens, Android Auto and voice
//! search read.

use rusqlite::{params, OptionalExtension};

use super::{BrowseNode, BrowsePage, Library, LibraryError, TrackRow};

impl Library {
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
        let limit = limit.clamp(1, 1000);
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
            Node::Recent => Ok(BrowsePage {
                // Albums newest first: rows are inserted as files are found.
                children: self.rows(
                    &format!("{ALBUM_SELECT} ORDER BY al.id DESC LIMIT ?1 OFFSET ?2"),
                    params![limit.min(RECENT_MAX), offset],
                    album_node,
                )?,
                node: folder("recent", "Recently added", 0),
                total: self.album_count()?.min(RECENT_MAX),
            }),
            Node::Albums => Ok(BrowsePage {
                children: self.rows(
                    &format!("{ALBUM_SELECT} ORDER BY al.title COLLATE NOCASE LIMIT ?1 OFFSET ?2"),
                    params![limit, offset],
                    album_node,
                )?,
                node: folder("albums", "Albums", 0),
                total: self.album_count()?,
            }),
            Node::Artists => Ok(BrowsePage {
                children: self.rows(
                    "SELECT ar.id, ar.name,
                        (SELECT COUNT(*) FROM albums WHERE artist_id = ar.id),
                        (SELECT COUNT(*) FROM tracks WHERE artist_id = ar.id),
                        (SELECT artwork FROM albums WHERE artist_id = ar.id AND artwork IS NOT NULL LIMIT 1)
                     FROM artists ar ORDER BY ar.name COLLATE NOCASE LIMIT ?1 OFFSET ?2",
                    params![limit, offset],
                    |r| {
                        let albums: i64 = r.get(2)?;
                        let tracks: i64 = r.get(3)?;
                        Ok(artist_node(
                            r.get(0)?,
                            r.get(1)?,
                            Some(plural(albums, "album", tracks, "track")),
                            r.get(4)?,
                        ))
                    },
                )?,
                node: folder("artists", "Artists", 0),
                total: self.artist_count()?,
            }),
            Node::Tracks => Ok(BrowsePage {
                children: self.rows(
                    &format!("{TRACK_SELECT} ORDER BY t.title COLLATE NOCASE LIMIT ?1 OFFSET ?2"),
                    params![limit, offset],
                    |r| track_row(r).map(|t| track_node(&t)),
                )?,
                node: folder("tracks", "Tracks", 0),
                total: self.track_count()?,
            }),
            Node::Album(id) => self.browse_album(id, node_id, offset, limit),
            Node::Artist(id) => self.browse_artist(id, node_id, offset, limit),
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

    fn browse_album(
        &self,
        id: i64,
        node_id: &str,
        offset: u64,
        limit: u64,
    ) -> Result<BrowsePage, LibraryError> {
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
            .skip(usize::try_from(offset).unwrap_or(usize::MAX))
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .map(track_node)
            .collect();
        Ok(BrowsePage {
            node,
            children,
            total,
        })
    }

    fn browse_artist(
        &self,
        id: i64,
        node_id: &str,
        offset: u64,
        limit: u64,
    ) -> Result<BrowsePage, LibraryError> {
        let name: String = self
            .conn
            .query_row("SELECT name FROM artists WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| LibraryError::NoNode(node_id.into()))?;
        let children = self.rows(
            &format!(
                "{ALBUM_SELECT} WHERE al.artist_id = ?1
                    OR al.id IN (SELECT album_id FROM tracks WHERE artist_id = ?1)
                 ORDER BY al.year, al.title COLLATE NOCASE LIMIT ?2 OFFSET ?3"
            ),
            params![id, limit, offset],
            album_node,
        )?;
        let total: u64 = self.conn.query_row(
            "SELECT COUNT(*) FROM albums al WHERE al.artist_id = ?1
                OR al.id IN (SELECT album_id FROM tracks WHERE artist_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        Ok(BrowsePage {
            node: artist_node(
                id,
                name,
                None,
                children.iter().find_map(|c| c.artwork.clone()),
            ),
            children,
            total,
        })
    }

    /// Titles, artists and albums matching `query` (case-insensitive).
    ///
    /// # Errors
    /// If the database can't be read.
    pub fn search(&self, query: &str, limit: u64) -> Result<Vec<BrowseNode>, LibraryError> {
        let q = format!("%{}%", query.trim().replace('%', "\\%").replace('_', "\\_"));
        let limit = limit.clamp(1, 200);
        let mut out = self.rows(
            "SELECT id, name FROM artists WHERE name LIKE ?1 ESCAPE '\\'
             ORDER BY name COLLATE NOCASE LIMIT ?2",
            params![q, limit],
            |r| {
                Ok(artist_node(
                    r.get(0)?,
                    r.get(1)?,
                    Some("Artist".into()),
                    None,
                ))
            },
        )?;
        out.extend(self.rows(
            &format!(
                "{ALBUM_SELECT} WHERE al.title LIKE ?1 ESCAPE '\\' ORDER BY al.title COLLATE NOCASE LIMIT ?2"
            ),
            params![q, limit],
            album_node,
        )?);
        out.extend(self.rows(
            &format!(
                "{TRACK_SELECT} WHERE t.title LIKE ?1 ESCAPE '\\' ORDER BY t.title COLLATE NOCASE LIMIT ?2"
            ),
            params![q, limit],
            |r| track_row(r).map(|t| track_node(&t)),
        )?);
        Ok(out)
    }
}

/// How many albums "Recently added" lists.
pub const RECENT_MAX: u64 = 50;

pub(super) const TRACK_SELECT: &str = "SELECT t.id, t.source_package, t.source_id, t.uri, t.title,
        ar.name, al.title, t.album_id, t.track_no, t.disc_no, t.duration_ms, t.codec,
        t.sample_rate, t.bits_per_sample, t.dsd_rate, COALESCE(t.artwork, al.artwork)
    FROM tracks t
    LEFT JOIN artists ar ON ar.id = t.artist_id
    LEFT JOIN albums al ON al.id = t.album_id";

pub(super) const ALBUM_ORDER: &str =
    "COALESCE(t.disc_no, 1), COALESCE(t.track_no, 0), t.title COLLATE NOCASE";

/// Album rows with artist, track count, length and best quality.
pub(super) const ALBUM_SELECT: &str = "SELECT al.id, al.title, ar.name, al.year, al.artwork,
        (SELECT COUNT(*) FROM tracks WHERE album_id = al.id),
        (SELECT SUM(duration_ms) FROM tracks WHERE album_id = al.id),
        (SELECT MAX(dsd_rate) FROM tracks WHERE album_id = al.id),
        (SELECT MAX(bits_per_sample) FROM tracks WHERE album_id = al.id),
        (SELECT MAX(sample_rate) FROM tracks WHERE album_id = al.id AND COALESCE(dsd_rate, 0) = 0),
        (SELECT codec FROM tracks WHERE album_id = al.id LIMIT 1)
    FROM albums al LEFT JOIN artists ar ON ar.id = al.artist_id";

pub(super) enum Node {
    Root,
    Recent,
    Albums,
    Artists,
    Tracks,
    Album(i64),
    Artist(i64),
    Track(i64),
}

pub(super) fn parse_node(id: &str) -> Result<Node, LibraryError> {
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

pub(super) fn folder(id: &str, title: &str, count: u64) -> BrowseNode {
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

pub(super) fn plural(a: i64, a_word: &str, b: i64, b_word: &str) -> String {
    let s = |n: i64, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    format!("{} · {}", s(a, a_word), s(b, b_word))
}

pub(super) fn track_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackRow> {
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
        duration_ms: r.get(10)?,
        codec: r.get(11)?,
        sample_rate: r.get(12)?,
        bits_per_sample: r.get(13)?,
        dsd_rate: r.get(14)?,
        artwork: r.get(15)?,
    })
}

pub(super) fn track_node(t: &TrackRow) -> BrowseNode {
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

pub(super) fn artist_node(
    id: i64,
    name: String,
    subtitle: Option<String>,
    artwork: Option<String>,
) -> BrowseNode {
    BrowseNode {
        id: format!("artist:{id}"),
        title: name,
        subtitle,
        artwork,
        browsable: true,
        playable: true,
        quality: None,
        duration_ms: None,
    }
}

pub(super) fn album_node(r: &rusqlite::Row<'_>) -> rusqlite::Result<BrowseNode> {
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
        duration_ms: r.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testutil::filled;

    #[test]
    fn root_lists_the_sections() {
        let lib = filled();
        assert_eq!(lib.browse("root", 0, 50).unwrap().children.len(), 3);
    }

    #[test]
    fn albums_sort_by_title_and_tracks_by_number() {
        let lib = filled();
        let albums = lib.browse("albums", 0, 50).unwrap();
        assert_eq!(albums.total, 2);
        assert_eq!(albums.children[0].title, "First");
        assert_eq!(albums.children[0].quality.as_deref(), Some("FLAC 24/96"));
        let album = lib.browse(&albums.children[0].id, 0, 50).unwrap();
        let titles: Vec<_> = album.children.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["One", "Two"]);
        assert_eq!(lib.tracks_for(&albums.children[0].id).unwrap().len(), 2);
    }

    #[test]
    fn recent_puts_the_newest_album_first() {
        let lib = filled();
        let albums = lib.browse("albums", 0, 50).unwrap();
        let recent = lib.browse("recent", 0, 50).unwrap();
        assert_eq!(recent.total, 2);
        let newest = albums
            .children
            .iter()
            .map(|a| a.id.clone())
            .max_by_key(|id| id.trim_start_matches("album:").parse::<i64>().unwrap());
        assert_eq!(Some(recent.children[0].id.clone()), newest);
    }

    #[test]
    fn artists_open_to_their_albums() {
        let lib = filled();
        let artists = lib.browse("artists", 0, 50).unwrap();
        let band = artists.children.iter().find(|a| a.title == "Band").unwrap();
        assert_eq!(lib.browse(&band.id, 0, 50).unwrap().children.len(), 1);
    }

    #[test]
    fn paging_and_search() {
        let lib = filled();
        let page = lib.browse("albums", 1, 1).unwrap();
        assert_eq!((page.total, page.children.len()), (2, 1));
        assert_eq!(page.children[0].title, "Second");
        assert_eq!(lib.search("sol", 10).unwrap().len(), 1);
        assert!(lib.search("nothing like this", 10).unwrap().is_empty());
    }
}
