//! Player state machine and queue.
//!
//! The single source of truth for state, queue, shuffle/repeat and position.
//! It produces no audio itself: [`crate::Core::command`] brings the audio
//! engine in line after every change, and the engine reports back (ready,
//! frames played, track finished). Every change goes out on the event bus so
//! Flutter and the Kotlin shell stay in step.

mod queue;
mod rng;
#[cfg(test)]
mod tests;

use crate::events::{CoreEvent, EventBus};
use rng::SplitMix64;

/// Position events are sent when playback crosses a multiple of this.
const POSITION_EVENT_MS: u64 = 250;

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

pub struct Player {
    state: PlaybackState,
    /// Tracks in play order (shuffled order while shuffle is on).
    queue: Vec<TrackRef>,
    /// A unique id per queue entry, parallel to `queue`, so the same track
    /// can be queued twice and still be told apart when unshuffling.
    uids: Vec<u64>,
    /// Entry uids in the order the user built the queue, kept while shuffle
    /// is on so turning it off restores that order.
    unshuffled: Option<Vec<u64>>,
    next_uid: u64,
    index: Option<usize>,
    position_ms: u64,
    /// Sub-millisecond remainder from [`Player::on_frames_played`], in
    /// frames x 1000, so long runs of small buffers do not drift.
    frame_remainder: u64,
    repeat: RepeatMode,
    rng: SplitMix64,
    /// Bumped by every seek, so the audio engine knows to reposition.
    seek_gen: u64,
    events: EventBus,
}

impl Player {
    #[must_use]
    pub fn new(events: EventBus) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x5EED, |d| {
                (d.as_secs() << 30) ^ u64::from(d.subsec_nanos())
            });
        Self::with_seed(events, seed)
    }

    /// Like [`Player::new`] with a fixed shuffle seed (tests, reproducible runs).
    #[must_use]
    pub fn with_seed(events: EventBus, seed: u64) -> Self {
        Player {
            state: PlaybackState::Idle,
            queue: Vec::new(),
            uids: Vec::new(),
            unshuffled: None,
            next_uid: 0,
            index: None,
            position_ms: 0,
            frame_remainder: 0,
            repeat: RepeatMode::Off,
            rng: SplitMix64(seed),
            seek_gen: 0,
            events,
        }
    }

    #[must_use]
    pub fn state(&self) -> PlaybackState {
        self.state
    }
    #[must_use]
    pub fn queue(&self) -> &[TrackRef] {
        &self.queue
    }
    #[must_use]
    pub fn index(&self) -> Option<usize> {
        self.index
    }
    #[must_use]
    pub fn position_ms(&self) -> u64 {
        self.position_ms
    }
    #[must_use]
    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }
    #[must_use]
    pub fn is_shuffled(&self) -> bool {
        self.unshuffled.is_some()
    }
    /// Unique id of the queue entry at `index` (play order).
    #[must_use]
    pub fn uid_at(&self, index: usize) -> Option<u64> {
        self.uids.get(index).copied()
    }
    #[must_use]
    pub fn seek_gen(&self) -> u64 {
        self.seek_gen
    }
    /// The entry that plays when the current one ends on its own (the same
    /// one again with repeat-one), for gapless preloading.
    #[must_use]
    pub fn peek_next_index(&self) -> Option<usize> {
        let i = self.index?;
        if self.repeat == RepeatMode::One {
            return Some(i);
        }
        self.next_index(i, false)
    }
    /// The audio engine learned the real duration of the current track.
    pub fn set_current_duration(&mut self, duration_ms: Option<u64>) {
        if let (Some(i), Some(d)) = (self.index, duration_ms) {
            self.queue[i].duration_ms = Some(d);
        }
    }
    fn current_is_real(&self) -> bool {
        self.current().is_some_and(|t| t.uri.is_some())
    }
    #[must_use]
    pub fn current(&self) -> Option<&TrackRef> {
        self.index.and_then(|i| self.queue.get(i))
    }

    fn set_state(&mut self, state: PlaybackState) {
        if self.state != state {
            self.state = state;
            self.events.emit(&CoreEvent::State { state });
        }
    }

    fn set_index(&mut self, index: Option<usize>) {
        self.index = index;
        self.position_ms = 0;
        self.frame_remainder = 0;
        self.events.emit(&CoreEvent::TrackChanged {
            index,
            track_id: self.current().map(|t| t.id.clone()),
        });
    }

    /// Make `index` current and start loading it.
    fn load(&mut self, index: usize) {
        self.set_index(Some(index));
        self.set_state(PlaybackState::Loading);
    }

    fn alloc_uid(&mut self) -> u64 {
        self.next_uid += 1;
        self.next_uid
    }

    /// `n` new queue entry ids, in order.
    fn fresh_uids(&mut self, n: usize) -> Vec<u64> {
        let first = self.next_uid + 1;
        self.next_uid += n as u64;
        (first..=self.next_uid).collect()
    }

    /// Reorder the queue, keeping each entry with its id.
    fn reorder(&mut self, f: impl FnOnce(&mut Vec<(u64, TrackRef)>)) {
        let mut pairs: Vec<(u64, TrackRef)> =
            self.uids.drain(..).zip(self.queue.drain(..)).collect();
        f(&mut pairs);
        (self.uids, self.queue) = pairs.into_iter().unzip();
    }

    fn emit_queue(&mut self) {
        self.events.emit(&CoreEvent::QueueChanged {
            len: self.queue.len(),
        });
    }

    fn emit_modes(&mut self) {
        self.events.emit(&CoreEvent::ModesChanged {
            shuffle: self.is_shuffled(),
            repeat: self.repeat,
        });
    }
}

impl Player {
    /// The decode pipeline reports that the current track is ready.
    ///
    /// # Errors
    /// [`PlayerError::InvalidTransition`] unless a track is loading.
    pub fn on_ready(&mut self) -> Result<(), PlayerError> {
        match self.state {
            PlaybackState::Loading => {
                self.set_state(PlaybackState::Playing);
                Ok(())
            }
            state => Err(PlayerError::InvalidTransition {
                action: "become ready",
                state,
            }),
        }
    }

    /// Play, or resume when paused. From the end, start the queue again.
    ///
    /// # Errors
    /// [`PlayerError::EmptyQueue`] if there is nothing to play.
    pub fn play(&mut self) -> Result<(), PlayerError> {
        match self.state {
            PlaybackState::Paused => {
                self.set_state(PlaybackState::Playing);
                Ok(())
            }
            PlaybackState::Playing | PlaybackState::Loading => Ok(()),
            PlaybackState::Ended => {
                // Play again from the top of the queue (an ended queue is
                // never empty: emptying it goes to Idle).
                self.load(0);
                Ok(())
            }
            PlaybackState::Idle => Err(PlayerError::EmptyQueue),
        }
    }

    /// Pause; a loading track stays paused once ready.
    ///
    /// # Errors
    /// [`PlayerError::InvalidTransition`] when idle or ended.
    pub fn pause(&mut self) -> Result<(), PlayerError> {
        match self.state {
            PlaybackState::Playing | PlaybackState::Loading => {
                self.set_state(PlaybackState::Paused);
                Ok(())
            }
            PlaybackState::Paused => Ok(()),
            state => Err(PlayerError::InvalidTransition {
                action: "pause",
                state,
            }),
        }
    }

    /// Pause when playing, otherwise play.
    ///
    /// # Errors
    /// As [`Player::play`] and [`Player::pause`].
    pub fn toggle(&mut self) -> Result<(), PlayerError> {
        if self.state == PlaybackState::Playing {
            self.pause()
        } else {
            self.play()
        }
    }

    /// Jump to `position_ms` in the current track (clamped to its length).
    ///
    /// # Errors
    /// [`PlayerError::InvalidTransition`] when no track is current.
    pub fn seek(&mut self, position_ms: u64) -> Result<(), PlayerError> {
        let Some(current) = self.current() else {
            return Err(PlayerError::InvalidTransition {
                action: "seek",
                state: self.state,
            });
        };
        let clamped = match current.duration_ms {
            Some(d) => position_ms.min(d),
            None => position_ms,
        };
        self.position_ms = clamped;
        self.frame_remainder = 0;
        self.seek_gen += 1;
        self.events.emit(&CoreEvent::Position {
            position_ms: clamped,
        });
        Ok(())
    }

    /// Advance the clock by wall time, for tests. Real playback drives
    /// position from the output with [`Player::on_frames_played`].
    #[cfg(test)]
    pub fn tick(&mut self, elapsed_ms: u64) {
        if !self.current_is_real() {
            self.advance(elapsed_ms);
        }
    }

    /// The output clock: the audio device reports how many frames it has
    /// actually played. Position follows what was heard, not what was
    /// decoded, so it stays right across buffering and device latency.
    pub fn on_frames_played(&mut self, frames: u64, sample_rate: u32) {
        if sample_rate == 0 || self.state != PlaybackState::Playing {
            return;
        }
        let total = frames * 1000 + self.frame_remainder;
        let rate = u64::from(sample_rate);
        self.frame_remainder = total % rate;
        self.advance(total / rate);
    }

    fn advance(&mut self, elapsed_ms: u64) {
        if self.state != PlaybackState::Playing {
            return;
        }
        let duration = self.current().and_then(|t| t.duration_ms);
        let before = self.position_ms;
        self.position_ms += elapsed_ms;
        if let Some(d) = duration {
            if self.position_ms >= d {
                if self.current_is_real() {
                    // The engine says when a real track ends; durations
                    // from containers can be a few ms off.
                    self.position_ms = d;
                } else {
                    self.on_track_finished();
                    return;
                }
            }
        }
        // The output clock ticks every few ms; clients only need ~4 a second.
        if before / POSITION_EVENT_MS != self.position_ms / POSITION_EVENT_MS {
            self.events.emit(&CoreEvent::Position {
                position_ms: self.position_ms,
            });
        }
    }

    /// Skip to the next entry, honouring shuffle and repeat; past the last one playback ends.
    ///
    /// # Errors
    /// [`PlayerError::EmptyQueue`] when nothing is queued.
    pub fn skip_next(&mut self) -> Result<(), PlayerError> {
        let Some(i) = self.index else {
            return Err(PlayerError::EmptyQueue);
        };
        match self.next_index(i, true) {
            Some(n) => {
                self.load(n);
            }
            None => self.finish(),
        }
        Ok(())
    }

    /// Jump to the entry at `index` (play order) and play it.
    ///
    /// # Errors
    /// [`PlayerError::OutOfRange`] if `index` is outside the queue.
    pub fn play_index(&mut self, index: usize) -> Result<(), PlayerError> {
        if index >= self.queue.len() {
            return Err(PlayerError::OutOfRange(index));
        }
        self.load(index);
        Ok(())
    }

    /// Go back one entry, or restart the track when more than 3 s in.
    ///
    /// # Errors
    /// [`PlayerError::EmptyQueue`] when nothing is queued.
    pub fn skip_previous(&mut self) -> Result<(), PlayerError> {
        let Some(i) = self.index else {
            return Err(PlayerError::EmptyQueue);
        };
        // Like most players: restart the track if we are more than 3 s in.
        if self.position_ms > 3_000 || i == 0 {
            return self.seek(0);
        }
        self.load(i - 1);
        Ok(())
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        if self.repeat != mode {
            self.repeat = mode;
            self.emit_modes();
        }
    }

    pub fn stop(&mut self) {
        self.queue.clear();
        self.uids.clear();
        if self.unshuffled.is_some() {
            self.unshuffled = Some(Vec::new());
        }
        self.events.emit(&CoreEvent::QueueChanged { len: 0 });
        self.set_index(None);
        self.set_state(PlaybackState::Idle);
    }

    /// The current track ended: the audio engine finished it (a gapless
    /// boundary or the end of the stream), or a simulated track ran out.
    /// Moves on per repeat mode, or ends the queue.
    pub fn on_track_finished(&mut self) {
        let Some(i) = self.index else { return };
        if self.repeat == RepeatMode::One {
            self.position_ms = 0;
            self.events.emit(&CoreEvent::Position { position_ms: 0 });
            return;
        }
        match self.next_index(i, false) {
            Some(n) => {
                self.load(n);
            }
            None => self.finish(),
        }
    }

    /// End the queue, as if it had played through (also used when nothing
    /// in it can play).
    pub(crate) fn finish(&mut self) {
        if let Some(d) = self.current().and_then(|t| t.duration_ms) {
            self.position_ms = d;
        }
        self.set_state(PlaybackState::Ended);
    }

    fn next_index(&self, i: usize, user_skip: bool) -> Option<usize> {
        if i + 1 < self.queue.len() {
            Some(i + 1)
        } else if self.repeat == RepeatMode::All || (user_skip && self.repeat == RepeatMode::One) {
            Some(0)
        } else {
            None
        }
    }
}
