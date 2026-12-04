//! Library sources (`library.source`): packages that fill the music library
//! (local files, Navidrome, Plex, a cloud drive…).
//!
//! The host syncs a source with three calls:
//!
//! * `scan_start` `{settings, artwork_dir, known}` → [`Started`].
//!   `known` maps source ids the library already has to `[mtime, size]`
//!   ([`Known`]), so a source can skip what didn't change.
//! * `scan_next` `{session, max}` → a [`Batch`]. Called until `done`.
//! * `scan_cancel` `{session}`.
//!
//! Tracks a sync didn't report (in `tracks` or `unchanged`) are removed
//! from the library when it finishes. Use [`Sessions`] to keep the state of
//! each sync between calls, and give tracks a `gko://<your id>/<track id>`
//! [`uri`](crate::stream::package_uri) when they need a fresh stream URL at
//! play time (see [`crate::stream`]).

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CallError, CallResult};

/// One track, in the shape the library stores.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Track {
    /// Your id for the track; stable across syncs.
    pub source_id: String,
    /// What the player opens: a file path, an http(s) URL, an HLS/DASH
    /// manifest, or `gko://<package>/<id>` resolved at play time.
    pub uri: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_no: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_no: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// "FLAC", "ALAC", "MP3", "AAC", "Opus", "DSF"…
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bits_per_sample: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dsd_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size: Option<u64>,
    /// Change stamp; echoed back in `known` on the next sync.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime: Option<i64>,
    /// File name of the cover in `artwork_dir` (see [`save_artwork`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork: Option<String>,
}

impl Track {
    pub fn new(
        source_id: impl Into<String>,
        uri: impl Into<String>,
        title: impl Into<String>,
    ) -> Track {
        Track {
            source_id: source_id.into(),
            uri: uri.into(),
            title: title.into(),
            ..Default::default()
        }
    }
}

/// One `scan_next` answer. `tracks` and `done` must be present: the host
/// refuses an answer without them rather than guess (a wrong guess could
/// end a sync early and remove tracks).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Batch {
    pub tracks: Vec<Track>,
    /// Source ids from `known` that are still there, unchanged.
    #[serde(default)]
    pub unchanged: Vec<String>,
    pub done: bool,
    /// Items looked at so far, and how many failed (for the progress line).
    #[serde(default)]
    pub files: u64,
    #[serde(default)]
    pub errors: u64,
}

impl Batch {
    /// `tracks` found; `done` when this was the last batch.
    #[must_use]
    pub fn new(tracks: Vec<Track>, done: bool) -> Batch {
        Batch {
            tracks,
            done,
            ..Batch::default()
        }
    }
}

/// What `scan_start` answers.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Started {
    pub session: u64,
}

/// A track the library already has: its `mtime` and file size as stored
/// (0 when unknown). Sent as a `[mtime, size]` pair.
pub type Known = (i64, u64);

/// What `scan_start` gets.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ScanStart {
    #[serde(default)]
    pub settings: Value,
    #[serde(default)]
    pub artwork_dir: Option<String>,
    #[serde(default)]
    pub known: HashMap<String, Known>,
    /// Folders, for file sources.
    #[serde(default)]
    pub roots: Vec<String>,
}

/// Sync sessions kept between calls, by number. Usable as a `static`.
pub struct Sessions<T> {
    inner: Mutex<Option<(u64, HashMap<u64, T>)>>,
}

impl<T> Default for Sessions<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Sessions<T> {
    #[must_use]
    pub const fn new() -> Sessions<T> {
        Sessions {
            inner: Mutex::new(None),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut (u64, HashMap<u64, T>)) -> R) -> R {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(g.get_or_insert_with(|| (1, HashMap::new())))
    }

    /// Keep `state`; returns its session number.
    pub fn open(&self, state: T) -> u64 {
        self.with(|g| {
            let id = g.0;
            g.0 += 1;
            g.1.insert(id, state);
            id
        })
    }

    /// Take a session out (so no lock is held over the network); put it
    /// back with [`Sessions::put`] unless it's finished.
    ///
    /// # Errors
    /// [`CallError::bad_input`] if the session in `input` is unknown or expired.
    pub fn take(&self, input: &Value) -> CallResult<(u64, T)> {
        let id = input["session"]
            .as_u64()
            .ok_or_else(|| CallError::bad_input("\"session\" is required"))?;
        let s = self
            .with(|g| g.1.remove(&id))
            .ok_or_else(|| CallError::bad_input("no such session"))?;
        Ok((id, s))
    }

    pub fn put(&self, id: u64, state: T) {
        self.with(|g| g.1.insert(id, state));
    }

    pub fn close(&self, input: &Value) {
        if let Some(id) = input["session"].as_u64() {
            self.with(|g| g.1.remove(&id));
        }
    }

    pub fn clear(&self) {
        self.with(|g| g.1.clear());
    }
}

/// Save cover bytes in `artwork_dir` under a name made from `key` (stable,
/// so the next sync finds it). Returns the file name for
/// [`Track::artwork`]. Existing files are kept.
#[must_use]
pub fn save_artwork(artwork_dir: &str, key: &str, bytes: &[u8]) -> Option<String> {
    let name = artwork_name(key, bytes);
    let path = std::path::Path::new(artwork_dir).join(&name);
    if path.is_file() {
        return Some(name);
    }
    std::fs::create_dir_all(artwork_dir).ok()?;
    std::fs::write(&path, bytes).ok()?;
    Some(name)
}

/// The file name [`save_artwork`] uses (check it exists to skip a
/// download).
#[must_use]
pub fn artwork_name(key: &str, bytes: &[u8]) -> String {
    let ext = match bytes {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
        _ => "jpg",
    };
    format!("pkg-{:016x}.{ext}", fnv64(key.as_bytes()))
}

/// The cover file name for `key` if it was saved already.
#[must_use]
pub fn existing_artwork(artwork_dir: &str, key: &str) -> Option<String> {
    ["jpg", "png", "webp"]
        .iter()
        .map(|e| format!("pkg-{:016x}.{e}", fnv64(key.as_bytes())))
        .find(|n| std::path::Path::new(artwork_dir).join(n).is_file())
}

fn fnv64(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &x| {
        (h ^ u64::from(x)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sessions_round_trip() {
        static S: Sessions<Vec<u32>> = Sessions::new();
        let id = S.open(vec![1, 2]);
        let (got, v) = S.take(&json!({ "session": id })).unwrap();
        assert_eq!((got, v.len()), (id, 2));
        assert!(S.take(&json!({ "session": id })).is_err(), "taken out");
        S.put(id, v);
        S.close(&json!({ "session": id }));
        assert!(S.take(&json!({ "session": id })).is_err());
    }

    #[test]
    fn tracks_match_the_library() {
        let mut t = Track::new("1", "gko://com.x/1", "Song");
        t.sample_rate = Some(96000);
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(
            v,
            json!({"source_id": "1", "uri": "gko://com.x/1", "title": "Song", "sample_rate": 96000})
        );
    }

    #[test]
    fn artwork_files() {
        let dir = std::env::temp_dir().join(format!("gko-art-{}", std::process::id()));
        let d = dir.to_str().unwrap();
        let png = [0x89, b'P', b'N', b'G', 1, 2, 3];
        let name = save_artwork(d, "album-1", &png).unwrap();
        assert_eq!(std::path::Path::new(&name).extension().unwrap(), "png");
        assert_eq!(existing_artwork(d, "album-1"), Some(name));
        assert_eq!(existing_artwork(d, "album-2"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
