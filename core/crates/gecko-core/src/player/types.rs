//! The values the player works with: states, modes, tracks and errors.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackState {
    /// Nothing loaded.
    Idle,
    /// A track is being prepared (opening, buffering).
    Loading,
    Playing,
    Paused,
    /// The queue played to its end.
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepeatMode {
    #[default]
    Off,
    One,
    All,
}

impl PlaybackState {
    /// The name clients see: "idle", "loading", "playing", "paused" or
    /// "ended" (the same as in events).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            PlaybackState::Idle => "idle",
            PlaybackState::Loading => "loading",
            PlaybackState::Playing => "playing",
            PlaybackState::Paused => "paused",
            PlaybackState::Ended => "ended",
        }
    }
}

impl RepeatMode {
    /// "off", "one" or "all" (the same as in events).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            RepeatMode::Off => "off",
            RepeatMode::One => "one",
            RepeatMode::All => "all",
        }
    }
}

/// A repeat mode name that isn't "off", "one" or "all".
#[derive(Debug, thiserror::Error)]
#[error("unknown repeat mode {0:?}")]
pub struct UnknownRepeatMode(pub String);

impl std::str::FromStr for RepeatMode {
    type Err = UnknownRepeatMode;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "off" => Ok(RepeatMode::Off),
            "one" => Ok(RepeatMode::One),
            "all" => Ok(RepeatMode::All),
            other => Err(UnknownRepeatMode(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TrackRef {
    pub id: String,
    pub duration_ms: Option<u64>,
    /// Where the audio is (`file://`, a path, or `http(s)://`). Tracks
    /// without one have no audio: the engine is stopped while one is current.
    pub uri: Option<String>,
}

impl TrackRef {
    pub fn new(id: impl Into<String>, duration_ms: Option<u64>) -> Self {
        TrackRef {
            id: id.into(),
            duration_ms,
            uri: None,
        }
    }

    #[must_use]
    pub fn with_uri(mut self, uri: impl Into<String>) -> Self {
        self.uri = Some(uri.into());
        self
    }

    /// The queue entry for library track `id` (its id is `lib:<id>`).
    #[must_use]
    pub fn library(id: i64, duration_ms: Option<u64>, uri: impl Into<String>) -> Self {
        TrackRef::new(format!("{LIBRARY_PREFIX}{id}"), duration_ms).with_uri(uri)
    }

    /// The library track id, for entries made by [`TrackRef::library`].
    #[must_use]
    pub fn library_id(&self) -> Option<i64> {
        self.id.strip_prefix(LIBRARY_PREFIX)?.parse().ok()
    }

    /// A name to show when nothing better is known: the last part of the id.
    #[must_use]
    pub fn fallback_title(&self) -> &str {
        self.id.rsplit(['/', ':']).next().unwrap_or(&self.id)
    }
}

const LIBRARY_PREFIX: &str = "lib:";

/// The queue as saved between runs, so the lockscreen, a Bluetooth play
/// button or Android Auto can resume after the process was killed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct SavedQueue {
    /// Tracks in play order.
    pub tracks: Vec<TrackRef>,
    /// While shuffle is on: the user's own order, as indices into `tracks`.
    #[serde(default)]
    pub unshuffled: Option<Vec<usize>>,
    pub index: usize,
    pub position_ms: u64,
    #[serde(default)]
    pub repeat: RepeatMode,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PlayerError {
    #[error("the queue is empty")]
    EmptyQueue,
    #[error("index {0} is outside the queue")]
    OutOfRange(usize),
    #[error("cannot {action} while {state:?}")]
    InvalidTransition {
        action: &'static str,
        state: PlaybackState,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_events_and_parse_back() {
        for st in [
            PlaybackState::Idle,
            PlaybackState::Loading,
            PlaybackState::Playing,
            PlaybackState::Paused,
            PlaybackState::Ended,
        ] {
            assert_eq!(serde_json::to_value(st).unwrap(), st.as_str());
        }
        for m in [RepeatMode::Off, RepeatMode::One, RepeatMode::All] {
            assert_eq!(serde_json::to_value(m).unwrap(), m.as_str());
            assert_eq!(m.as_str().parse::<RepeatMode>().unwrap(), m);
        }
        assert!("sometimes".parse::<RepeatMode>().is_err());
    }

    #[test]
    fn library_entries_round_trip() {
        let t = TrackRef::library(42, Some(1000), "/music/a.flac");
        assert_eq!(t.id, "lib:42");
        assert_eq!(t.library_id(), Some(42));
        assert_eq!(TrackRef::new("http://x/song.mp3", None).library_id(), None);
        assert_eq!(
            TrackRef::new("http://x/song.mp3", None).fallback_title(),
            "song.mp3"
        );
    }
}
