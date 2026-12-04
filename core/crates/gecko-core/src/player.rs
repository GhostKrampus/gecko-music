//! Player state machine and queue.
//!
//! The single source of truth for state, queue, shuffle/repeat and position.
//! It produces no audio itself: [`crate::Core::command`] brings the audio
//! engine in line after every change, and the engine reports back (ready,
//! frames played, track finished). Every change goes out on the event bus so
//! Flutter and the Kotlin shell stay in step.

use crate::events::{CoreEvent, EventBus};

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

/// Small deterministic PRNG for shuffling (no dependency, seedable in tests).
#[derive(Debug, Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n` (n > 0), rejection-sampled to avoid modulo bias.
    fn below(&mut self, n: usize) -> usize {
        let n = n as u64;
        let zone = u64::MAX - u64::MAX % n;
        loop {
            let v = self.next_u64();
            if v < zone {
                // Below `n`, which came from a usize.
                return usize::try_from(v % n).unwrap_or(0);
            }
        }
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }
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

    /// Replace the queue and start loading `start`. With shuffle on, `start`
    /// plays first and the rest is shuffled.
    ///
    /// # Errors
    /// [`PlayerError::EmptyQueue`] if `tracks` is empty, or
    /// [`PlayerError::OutOfRange`] if `start` is not one of its indexes.
    pub fn set_queue(&mut self, tracks: Vec<TrackRef>, start: usize) -> Result<(), PlayerError> {
        if tracks.is_empty() {
            return Err(PlayerError::EmptyQueue);
        }
        if start >= tracks.len() {
            return Err(PlayerError::OutOfRange(start));
        }
        self.uids = self.fresh_uids(tracks.len());
        self.queue = tracks;
        let mut start = start;
        if self.unshuffled.is_some() {
            self.unshuffled = Some(self.uids.clone());
            self.shuffle_around(start);
            start = 0;
        }
        self.emit_queue();
        self.load(start);
        Ok(())
    }

    /// Add to the end of the queue.
    pub fn enqueue(&mut self, track: TrackRef) {
        let uid = self.alloc_uid();
        self.queue.push(track);
        self.uids.push(uid);
        if let Some(order) = &mut self.unshuffled {
            order.push(uid);
        }
        self.emit_queue();
    }

    /// Insert right after the current track ("play next").
    pub fn play_next(&mut self, track: TrackRef) {
        let Some(i) = self.index else {
            return self.enqueue(track);
        };
        let uid = self.alloc_uid();
        let current = self.uids[i];
        self.queue.insert(i + 1, track);
        self.uids.insert(i + 1, uid);
        if let Some(order) = &mut self.unshuffled {
            let at = order
                .iter()
                .position(|&u| u == current)
                .map_or(order.len(), |p| p + 1);
            order.insert(at, uid);
        }
        self.emit_queue();
    }

    /// Remove the entry at `index` (play order). Removing the current track
    /// moves on to the one after it, keeping the play/pause state.
    ///
    /// # Errors
    /// [`PlayerError::OutOfRange`] if `index` is outside the queue.
    pub fn remove(&mut self, index: usize) -> Result<(), PlayerError> {
        if index >= self.queue.len() {
            return Err(PlayerError::OutOfRange(index));
        }
        if self.queue.len() == 1 {
            self.stop();
            return Ok(());
        }
        self.queue.remove(index);
        let uid = self.uids.remove(index);
        if let Some(order) = &mut self.unshuffled {
            order.retain(|&u| u != uid);
        }
        self.emit_queue();
        match self.index {
            Some(i) if i > index => self.index = Some(i - 1),
            Some(i) if i == index => {
                if self.state == PlaybackState::Ended {
                    // Nothing is playing; stay ended on the entry that moved up.
                    self.set_index(Some(i.min(self.queue.len() - 1)));
                } else if i < self.queue.len() {
                    let next = if self.state == PlaybackState::Paused {
                        PlaybackState::Paused
                    } else {
                        PlaybackState::Loading
                    };
                    self.set_index(Some(i));
                    self.set_state(next);
                } else {
                    // Removed the last entry while it was current.
                    self.set_index(Some(i - 1));
                    self.finish();
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Move an entry from `from` to `to` (both play order).
    ///
    /// # Errors
    /// [`PlayerError::OutOfRange`] if `from` or `to` is outside the queue.
    pub fn move_entry(&mut self, from: usize, to: usize) -> Result<(), PlayerError> {
        let len = self.queue.len();
        if from >= len {
            return Err(PlayerError::OutOfRange(from));
        }
        if to >= len {
            return Err(PlayerError::OutOfRange(to));
        }
        if from == to {
            return Ok(());
        }
        let track = self.queue.remove(from);
        let uid = self.uids.remove(from);
        self.queue.insert(to, track);
        self.uids.insert(to, uid);
        if let Some(i) = self.index {
            self.index = Some(if i == from {
                to
            } else if from < i && i <= to {
                i - 1
            } else if to <= i && i < from {
                i + 1
            } else {
                i
            });
        }
        // Moving while shuffled changes only the shuffled order; the
        // unshuffled order is left alone, so unshuffling brings back the
        // order the person built.
        self.emit_queue();
        Ok(())
    }

    /// Turn shuffle on or off. On: the current track stays and plays on, the
    /// rest of the queue is shuffled after it. Off: the original order comes
    /// back and playback continues from the current track's place in it.
    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.is_shuffled() {
            return;
        }
        if on {
            self.unshuffled = Some(self.uids.clone());
            if !self.queue.is_empty() {
                let start = self.index.unwrap_or(0);
                self.shuffle_around(start);
                if self.index.is_some() {
                    self.index = Some(0);
                }
            }
        } else if let Some(order) = self.unshuffled.take() {
            let current = self.index.map(|i| self.uids[i]);
            let rank = |u: &u64| order.iter().position(|o| o == u).unwrap_or(usize::MAX);
            self.reorder(|pairs| pairs.sort_by_key(|(u, _)| rank(u)));
            self.index = current.and_then(|c| self.uids.iter().position(|&u| u == c));
        }
        self.emit_queue();
        self.emit_modes();
    }

    /// The queue to save, or `None` when there is nothing to resume.
    #[must_use]
    pub fn saved(&self) -> Option<SavedQueue> {
        // An index means a non-empty queue.
        let index = self.index?;
        let unshuffled = self.unshuffled.as_ref().map(|order| {
            order
                .iter()
                .filter_map(|u| self.uids.iter().position(|x| x == u))
                .collect()
        });
        Some(SavedQueue {
            tracks: self.queue.clone(),
            unshuffled,
            index,
            position_ms: self.position_ms,
            repeat: self.repeat,
        })
    }

    /// Bring back a saved queue, paused where it was. Only into an empty
    /// player: a queue the user already started always wins.
    pub fn restore(&mut self, saved: SavedQueue) -> bool {
        if !self.queue.is_empty() || saved.tracks.is_empty() || saved.index >= saved.tracks.len() {
            return false;
        }
        let n = saved.tracks.len();
        self.uids = self.fresh_uids(n);
        self.unshuffled = saved.unshuffled.and_then(|order| {
            let ok = order.len() == n && order.iter().all(|&i| i < n);
            ok.then(|| order.iter().map(|&i| self.uids[i]).collect())
        });
        self.queue = saved.tracks;
        self.repeat = saved.repeat;
        self.emit_queue();
        self.set_index(Some(saved.index));
        let duration = self.current().and_then(|t| t.duration_ms);
        self.position_ms = duration.map_or(saved.position_ms, |d| saved.position_ms.min(d));
        // A fresh seek generation makes the engine open the track here.
        self.seek_gen += 1;
        self.set_state(PlaybackState::Paused);
        self.emit_modes();
        true
    }

    /// Put `start` first and shuffle everything else after it.
    fn shuffle_around(&mut self, start: usize) {
        let mut rng = std::mem::replace(&mut self.rng, SplitMix64(0));
        self.reorder(|pairs| {
            let first = pairs.remove(start);
            rng.shuffle(pairs);
            pairs.insert(0, first);
        });
        self.rng = rng;
    }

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

    fn player_with(n: usize) -> (Player, crate::events::Subscription) {
        let bus = EventBus::default();
        let sub = bus.subscribe();
        let mut p = Player::new(bus);
        let tracks = (0..n)
            .map(|i| TrackRef::new(format!("t{i}"), Some(10_000)))
            .collect();
        p.set_queue(tracks, 0).unwrap();
        (p, sub)
    }

    #[test]
    fn idle_cannot_play_or_pause() {
        let mut p = Player::new(EventBus::default());
        assert_eq!(p.play(), Err(PlayerError::EmptyQueue));
        assert!(matches!(
            p.pause(),
            Err(PlayerError::InvalidTransition { .. })
        ));
    }

    #[test]
    fn rejects_bad_queues() {
        let mut p = Player::new(EventBus::default());
        assert_eq!(p.set_queue(vec![], 0), Err(PlayerError::EmptyQueue));
        assert_eq!(
            p.set_queue(vec![TrackRef::new("a", None)], 1),
            Err(PlayerError::OutOfRange(1))
        );
    }

    #[test]
    fn loading_ready_pause_play() {
        let (mut p, _s) = player_with(2);
        assert_eq!(p.state(), PlaybackState::Loading);
        p.on_ready().unwrap();
        assert_eq!(p.state(), PlaybackState::Playing);
        p.pause().unwrap();
        assert_eq!(p.state(), PlaybackState::Paused);
        p.toggle().unwrap();
        assert_eq!(p.state(), PlaybackState::Playing);
        assert!(p.on_ready().is_err());
    }

    #[test]
    fn plays_through_queue_and_ends() {
        let (mut p, _s) = player_with(2);
        p.on_ready().unwrap();
        p.tick(10_000);
        assert_eq!(p.index(), Some(1));
        assert_eq!(p.state(), PlaybackState::Loading);
        p.on_ready().unwrap();
        p.tick(10_000);
        assert_eq!(p.state(), PlaybackState::Ended);
        assert_eq!(p.position_ms(), 10_000);
        p.play().unwrap();
        assert_eq!(p.index(), Some(0));
        assert_eq!(p.state(), PlaybackState::Loading);
    }

    #[test]
    fn removing_the_current_entry_keeps_an_ended_queue_ended() {
        let (mut p, _s) = player_with(3);
        p.play_index(1).unwrap();
        p.on_ready().unwrap();
        p.finish();
        assert_eq!(p.state(), PlaybackState::Ended);
        p.remove(1).unwrap();
        assert_eq!(p.state(), PlaybackState::Ended);
        assert_eq!(p.current().unwrap().id, "t2");
    }

    #[test]
    fn repeat_modes() {
        let (mut p, _s) = player_with(2);
        p.set_repeat(RepeatMode::One);
        p.on_ready().unwrap();
        p.tick(10_000);
        assert_eq!((p.index(), p.position_ms()), (Some(0), 0));
        p.set_repeat(RepeatMode::All);
        p.skip_next().unwrap();
        p.skip_next().unwrap();
        assert_eq!(p.index(), Some(0));
    }

    #[test]
    fn previous_restarts_after_three_seconds() {
        let (mut p, _s) = player_with(3);
        p.on_ready().unwrap();
        p.skip_next().unwrap();
        p.on_ready().unwrap();
        p.tick(4_000);
        p.skip_previous().unwrap();
        assert_eq!((p.index(), p.position_ms()), (Some(1), 0));
        p.skip_previous().unwrap();
        assert_eq!(p.index(), Some(0));
    }

    #[test]
    fn seek_clamps_to_duration() {
        let (mut p, _s) = player_with(1);
        p.seek(99_000).unwrap();
        assert_eq!(p.position_ms(), 10_000);
    }

    #[test]
    fn emits_events_in_order() {
        let (mut p, s) = player_with(1);
        p.on_ready().unwrap();
        let events: Vec<_> = std::iter::from_fn(|| s.try_recv()).collect();
        assert_eq!(
            events,
            vec![
                CoreEvent::QueueChanged { len: 1 },
                CoreEvent::TrackChanged {
                    index: Some(0),
                    track_id: Some("t0".into())
                },
                CoreEvent::State {
                    state: PlaybackState::Loading
                },
                CoreEvent::State {
                    state: PlaybackState::Playing
                },
            ]
        );
    }

    #[test]
    fn stop_clears() {
        let (mut p, _s) = player_with(2);
        p.stop();
        assert_eq!(p.state(), PlaybackState::Idle);
        assert!(p.queue().is_empty());
        assert_eq!(p.current(), None);
    }

    fn ids(p: &Player) -> Vec<String> {
        p.queue().iter().map(|t| t.id.clone()).collect()
    }

    fn seeded(n: usize) -> Player {
        let mut p = Player::with_seed(EventBus::default(), 7);
        let tracks = (0..n)
            .map(|i| TrackRef::new(format!("t{i}"), Some(10_000)))
            .collect();
        p.set_queue(tracks, 0).unwrap();
        p
    }

    /// Every (state, command) pair: the resulting state or the error kind.
    #[test]
    fn transition_table() {
        use PlaybackState::*;
        type Cmd = fn(&mut Player) -> Result<(), PlayerError>;
        // Build a player in each state with a 2-track queue at index 0.
        let make = |state: PlaybackState| {
            let mut p = seeded(2);
            match state {
                Idle => p.stop(),
                Loading => {}
                Playing => p.on_ready().unwrap(),
                Paused => {
                    p.on_ready().unwrap();
                    p.pause().unwrap();
                }
                Ended => {
                    p.on_ready().unwrap();
                    p.skip_next().unwrap();
                    p.on_ready().unwrap();
                    p.skip_next().unwrap();
                }
            }
            assert_eq!(p.state(), state);
            p
        };
        let cmds: [(&str, Cmd); 5] = [
            ("play", Player::play),
            ("pause", Player::pause),
            ("toggle", Player::toggle),
            ("ready", Player::on_ready),
            ("seek", |p| p.seek(1_000)),
        ];
        // Expected state after each command, or None for an error.
        let expect: [(PlaybackState, [Option<PlaybackState>; 5]); 5] = [
            (Idle, [None, None, None, None, None]),
            (
                Loading,
                [
                    Some(Loading),
                    Some(Paused),
                    Some(Loading),
                    Some(Playing),
                    Some(Loading),
                ],
            ),
            (
                Playing,
                [
                    Some(Playing),
                    Some(Paused),
                    Some(Paused),
                    None,
                    Some(Playing),
                ],
            ),
            (
                Paused,
                [
                    Some(Playing),
                    Some(Paused),
                    Some(Playing),
                    None,
                    Some(Paused),
                ],
            ),
            (
                Ended,
                [Some(Loading), None, Some(Loading), None, Some(Ended)],
            ),
        ];
        for (state, outcomes) in expect {
            for ((name, cmd), want) in cmds.iter().zip(outcomes) {
                let mut p = make(state);
                let got = cmd(&mut p).ok().map(|()| p.state());
                assert_eq!(got, want, "{name} from {state:?}");
            }
        }
    }

    #[test]
    fn shuffle_keeps_current_first_and_all_tracks() {
        let mut p = seeded(20);
        p.skip_next().unwrap();
        p.skip_next().unwrap();
        assert_eq!(p.current().unwrap().id, "t2");
        p.set_shuffle(true);
        assert!(p.is_shuffled());
        assert_eq!(p.index(), Some(0));
        assert_eq!(p.current().unwrap().id, "t2");
        let mut sorted = ids(&p);
        assert_ne!(sorted, (0..20).map(|i| format!("t{i}")).collect::<Vec<_>>());
        sorted.sort_by_key(|s| s[1..].parse::<u32>().unwrap());
        assert_eq!(sorted, (0..20).map(|i| format!("t{i}")).collect::<Vec<_>>());
    }

    #[test]
    fn unshuffle_restores_order_and_follows_current() {
        let mut p = seeded(10);
        p.set_shuffle(true);
        p.skip_next().unwrap();
        p.skip_next().unwrap();
        let playing = p.current().unwrap().id.clone();
        p.set_shuffle(false);
        assert_eq!(
            ids(&p),
            (0..10).map(|i| format!("t{i}")).collect::<Vec<_>>()
        );
        assert_eq!(p.current().unwrap().id, playing);
    }

    #[test]
    fn additions_while_shuffled_survive_unshuffle() {
        let mut p = seeded(4);
        p.set_shuffle(true);
        p.enqueue(TrackRef::new("end", None));
        p.play_next(TrackRef::new("soon", None));
        assert_eq!(p.queue()[1].id, "soon");
        p.set_shuffle(false);
        // "soon" goes right after the track that was current (t0); "end" last.
        assert_eq!(ids(&p), ["t0", "soon", "t1", "t2", "t3", "end"]);
    }

    #[test]
    fn same_track_twice_is_kept_apart() {
        let mut p = Player::with_seed(EventBus::default(), 1);
        let a = TrackRef::new("a", None);
        p.set_queue(vec![a.clone(), TrackRef::new("b", None), a], 2)
            .unwrap();
        p.set_shuffle(true);
        p.set_shuffle(false);
        assert_eq!(ids(&p), ["a", "b", "a"]);
        assert_eq!(p.index(), Some(2), "still on the second copy");
    }

    #[test]
    fn set_queue_while_shuffled_starts_with_choice() {
        let mut p = seeded(3);
        p.set_shuffle(true);
        let tracks = (0..8)
            .map(|i| TrackRef::new(format!("n{i}"), None))
            .collect();
        p.set_queue(tracks, 5).unwrap();
        assert_eq!(
            (p.index(), p.current().unwrap().id.as_str()),
            (Some(0), "n5")
        );
        p.set_shuffle(false);
        assert_eq!(p.index(), Some(5));
    }

    #[test]
    fn remove_entries() {
        let mut p = seeded(4);
        p.on_ready().unwrap();
        p.skip_next().unwrap(); // t1, loading
        p.on_ready().unwrap();
        p.remove(0).unwrap(); // before current
        assert_eq!(
            (p.index(), p.current().unwrap().id.as_str()),
            (Some(0), "t1")
        );
        assert_eq!(p.state(), PlaybackState::Playing);
        p.remove(2).unwrap(); // after current (t3)
        assert_eq!(ids(&p), ["t1", "t2"]);
        p.pause().unwrap();
        p.remove(0).unwrap(); // current: moves on, stays paused
        assert_eq!(
            (p.current().unwrap().id.as_str(), p.state()),
            ("t2", PlaybackState::Paused)
        );
        p.enqueue(TrackRef::new("x", None));
        p.skip_next().unwrap();
        p.remove(1).unwrap(); // current and last: ends on the new last
        assert_eq!((p.index(), p.state()), (Some(0), PlaybackState::Ended));
        p.remove(0).unwrap(); // only entry: back to idle
        assert_eq!(p.state(), PlaybackState::Idle);
        assert_eq!(p.remove(0), Err(PlayerError::OutOfRange(0)));
    }

    #[test]
    fn move_entry_tracks_current() {
        let mut p = seeded(5);
        p.skip_next().unwrap();
        p.skip_next().unwrap(); // index 2 = t2
        p.move_entry(2, 4).unwrap();
        assert_eq!(
            (p.index(), ids(&p)),
            (
                Some(4),
                vec!["t0", "t1", "t3", "t4", "t2"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            )
        );
        p.move_entry(0, 4).unwrap(); // from before current to after it
        assert_eq!(p.index(), Some(3));
        p.move_entry(4, 0).unwrap(); // from after current to before it
        assert_eq!(p.index(), Some(4));
        assert_eq!(p.current().unwrap().id, "t2");
        assert_eq!(p.move_entry(5, 0), Err(PlayerError::OutOfRange(5)));
    }

    #[test]
    fn frame_clock_has_no_drift() {
        let mut p = seeded(1);
        p.on_ready().unwrap();
        // 1 s at 44.1 kHz in 100 buffers of 441 frames: exactly 1000 ms.
        for _ in 0..100 {
            p.on_frames_played(441, 44_100);
        }
        assert_eq!(p.position_ms(), 1_000);
        // Buffers smaller than a millisecond still add up.
        for _ in 0..48 {
            p.on_frames_played(1, 48_000);
        }
        assert_eq!(p.position_ms(), 1_001);
        p.pause().unwrap();
        p.on_frames_played(48_000, 48_000);
        assert_eq!(p.position_ms(), 1_001, "paused output does not move");
        p.on_frames_played(1, 0);
    }

    #[test]
    fn frame_clock_ends_track() {
        let mut p = seeded(2);
        p.on_ready().unwrap();
        p.on_frames_played(441_000, 44_100);
        assert_eq!((p.index(), p.state()), (Some(1), PlaybackState::Loading));
    }

    #[test]
    fn mode_events() {
        let bus = EventBus::default();
        let mut p = Player::with_seed(bus.clone(), 3);
        let s = bus.subscribe();
        p.set_repeat(RepeatMode::All);
        p.set_repeat(RepeatMode::All); // no change, no event
        p.set_shuffle(true);
        let modes: Vec<_> = std::iter::from_fn(|| s.try_recv())
            .filter(|e| matches!(e, CoreEvent::ModesChanged { .. }))
            .collect();
        assert_eq!(
            modes,
            vec![
                CoreEvent::ModesChanged {
                    shuffle: false,
                    repeat: RepeatMode::All
                },
                CoreEvent::ModesChanged {
                    shuffle: true,
                    repeat: RepeatMode::All
                },
            ]
        );
    }

    #[test]
    fn user_skip_on_last_track_with_repeat_one_wraps() {
        let mut p = seeded(2);
        p.set_repeat(RepeatMode::One);
        p.skip_next().unwrap();
        p.skip_next().unwrap();
        assert_eq!(p.index(), Some(0));
    }

    #[test]
    fn shuffle_is_fair() {
        // Each track lands in second place roughly equally often.
        let mut counts = [0u32; 4];
        for seed in 0..4_000 {
            let mut p = Player::with_seed(EventBus::default(), seed);
            let tracks = (0..5).map(|i| TrackRef::new(i.to_string(), None)).collect();
            p.set_queue(tracks, 0).unwrap();
            p.set_shuffle(true);
            let second: usize = p.queue()[1].id.parse().unwrap();
            counts[second - 1] += 1;
        }
        for c in counts {
            assert!((850..1150).contains(&c), "{counts:?}");
        }
    }

    #[test]
    fn play_index_jumps() {
        let mut p = seeded(4);
        p.on_ready().unwrap();
        p.play_index(3).unwrap();
        assert_eq!((p.index(), p.state()), (Some(3), PlaybackState::Loading));
        assert_eq!(p.play_index(4), Err(PlayerError::OutOfRange(4)));
    }
}
