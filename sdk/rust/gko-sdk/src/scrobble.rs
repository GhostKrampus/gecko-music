//! Scrobblers (`scrobble`): Last.fm, `ListenBrainz`, a Subsonic server…
//!
//! The host calls, with `settings` and a [`Play`]:
//!
//! * `now_playing` when a track starts;
//! * `scrobble` once it has played half its length or four minutes,
//!   whichever comes first (the Last.fm rule), with `time` set to when it
//!   started. Plays made offline are sent later, oldest first.
//!
//! Answer `{"ok": true}`. Fail with [`crate::CallError::rate_limited`] or a
//! network error and the host keeps the play and retries.

use serde::{Deserialize, Serialize};

/// A play, as the host sends it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Play {
    pub title: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub album_artist: Option<String>,
    #[serde(default)]
    pub track_no: Option<u32>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// When it started, seconds since the Unix epoch.
    #[serde(default)]
    pub time: Option<u64>,
    /// The library source and its id for the track (your own, when the
    /// track came from your package: scrobble by id then).
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
}

/// Has a play gone on long enough to count?
#[must_use]
pub fn counts(played_ms: u64, duration_ms: Option<u64>) -> bool {
    let d = duration_ms.unwrap_or(0);
    if d > 0 && d < 30_000 {
        return false;
    }
    played_ms >= 240_000 || (d > 0 && played_ms * 2 >= d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rule() {
        assert!(!counts(20_000, Some(25_000)), "too short to count");
        assert!(counts(100_000, Some(200_000)));
        assert!(!counts(90_000, Some(200_000)));
        assert!(counts(240_000, Some(3_600_000)));
        let p: Play = serde_json::from_value(serde_json::json!({"title": "x", "time": 5})).unwrap();
        assert_eq!(p.time, Some(5));
    }
}
