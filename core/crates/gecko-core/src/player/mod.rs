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
mod testutil;
mod transport;
mod types;

pub use types::*;

use crate::events::{CoreEvent, EventBus};
use rng::SplitMix64;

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
