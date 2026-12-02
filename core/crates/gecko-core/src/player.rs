//! Player state machine and queue (phase 0/1 groundwork).
//!
//! No audio is produced yet: this is the single source of truth for state,
//! queue and position that the decode pipeline (phase 1) will drive. Every
//! change goes out on the event bus so Flutter and the Kotlin shell stay in
//! step with one event.

use crate::events::{CoreEvent, EventBus};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepeatMode {
    #[default]
    Off,
    One,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TrackRef {
    pub id: String,
    pub duration_ms: Option<u64>,
}

impl TrackRef {
    pub fn new(id: impl Into<String>, duration_ms: Option<u64>) -> Self {
        TrackRef {
            id: id.into(),
            duration_ms,
        }
    }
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
    queue: Vec<TrackRef>,
    index: Option<usize>,
    position_ms: u64,
    repeat: RepeatMode,
    events: EventBus,
}

#[allow(clippy::should_implement_trait)] // `next` is a player command, not an iterator.
impl Player {
    pub fn new(events: EventBus) -> Self {
        Player {
            state: PlaybackState::Idle,
            queue: Vec::new(),
            index: None,
            position_ms: 0,
            repeat: RepeatMode::Off,
            events,
        }
    }

    pub fn state(&self) -> PlaybackState {
        self.state
    }
    pub fn queue(&self) -> &[TrackRef] {
        &self.queue
    }
    pub fn index(&self) -> Option<usize> {
        self.index
    }
    pub fn position_ms(&self) -> u64 {
        self.position_ms
    }
    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }
    pub fn current(&self) -> Option<&TrackRef> {
        self.index.and_then(|i| self.queue.get(i))
    }

    fn set_state(&mut self, state: PlaybackState) {
        if self.state != state {
            self.state = state;
            self.events.emit(CoreEvent::State { state });
        }
    }

    fn set_index(&mut self, index: Option<usize>) {
        self.index = index;
        self.position_ms = 0;
        self.events.emit(CoreEvent::TrackChanged {
            index,
            track_id: self.current().map(|t| t.id.clone()),
        });
    }

    /// Replace the queue and start loading `start`.
    pub fn set_queue(&mut self, tracks: Vec<TrackRef>, start: usize) -> Result<(), PlayerError> {
        if tracks.is_empty() {
            return Err(PlayerError::EmptyQueue);
        }
        if start >= tracks.len() {
            return Err(PlayerError::OutOfRange(start));
        }
        self.queue = tracks;
        self.events.emit(CoreEvent::QueueChanged {
            len: self.queue.len(),
        });
        self.set_index(Some(start));
        self.set_state(PlaybackState::Loading);
        Ok(())
    }

    pub fn enqueue(&mut self, track: TrackRef) {
        self.queue.push(track);
        self.events.emit(CoreEvent::QueueChanged {
            len: self.queue.len(),
        });
    }

    /// The decode pipeline reports that the current track is ready.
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

    pub fn play(&mut self) -> Result<(), PlayerError> {
        match self.state {
            PlaybackState::Paused => {
                self.set_state(PlaybackState::Playing);
                Ok(())
            }
            PlaybackState::Playing | PlaybackState::Loading => Ok(()),
            PlaybackState::Ended => {
                // Play again from the top of the queue.
                if self.queue.is_empty() {
                    return Err(PlayerError::EmptyQueue);
                }
                self.set_index(Some(0));
                self.set_state(PlaybackState::Loading);
                Ok(())
            }
            PlaybackState::Idle => Err(PlayerError::EmptyQueue),
        }
    }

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

    pub fn toggle(&mut self) -> Result<(), PlayerError> {
        if self.state == PlaybackState::Playing {
            self.pause()
        } else {
            self.play()
        }
    }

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
        self.events.emit(CoreEvent::Position {
            position_ms: clamped,
        });
        Ok(())
    }

    /// Advance the clock (phase 1 replaces this with the output's clock).
    pub fn tick(&mut self, elapsed_ms: u64) {
        if self.state != PlaybackState::Playing {
            return;
        }
        let duration = self.current().and_then(|t| t.duration_ms);
        self.position_ms += elapsed_ms;
        if let Some(d) = duration {
            if self.position_ms >= d {
                self.on_track_end();
                return;
            }
        }
        self.events.emit(CoreEvent::Position {
            position_ms: self.position_ms,
        });
    }

    pub fn next(&mut self) -> Result<(), PlayerError> {
        let Some(i) = self.index else {
            return Err(PlayerError::EmptyQueue);
        };
        match self.next_index(i, true) {
            Some(n) => {
                self.set_index(Some(n));
                self.set_state(PlaybackState::Loading);
            }
            None => self.finish(),
        }
        Ok(())
    }

    pub fn previous(&mut self) -> Result<(), PlayerError> {
        let Some(i) = self.index else {
            return Err(PlayerError::EmptyQueue);
        };
        // Like most players: restart the track if we are more than 3 s in.
        if self.position_ms > 3_000 || i == 0 {
            return self.seek(0);
        }
        self.set_index(Some(i - 1));
        self.set_state(PlaybackState::Loading);
        Ok(())
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    pub fn stop(&mut self) {
        self.queue.clear();
        self.events.emit(CoreEvent::QueueChanged { len: 0 });
        self.set_index(None);
        self.set_state(PlaybackState::Idle);
    }

    fn on_track_end(&mut self) {
        let Some(i) = self.index else { return };
        if self.repeat == RepeatMode::One {
            self.position_ms = 0;
            self.events.emit(CoreEvent::Position { position_ms: 0 });
            return;
        }
        match self.next_index(i, false) {
            Some(n) => {
                self.set_index(Some(n));
                self.set_state(PlaybackState::Loading);
            }
            None => self.finish(),
        }
    }

    fn finish(&mut self) {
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
    fn repeat_modes() {
        let (mut p, _s) = player_with(2);
        p.set_repeat(RepeatMode::One);
        p.on_ready().unwrap();
        p.tick(10_000);
        assert_eq!((p.index(), p.position_ms()), (Some(0), 0));
        p.set_repeat(RepeatMode::All);
        p.next().unwrap();
        p.next().unwrap();
        assert_eq!(p.index(), Some(0));
    }

    #[test]
    fn previous_restarts_after_three_seconds() {
        let (mut p, _s) = player_with(3);
        p.on_ready().unwrap();
        p.next().unwrap();
        p.on_ready().unwrap();
        p.tick(4_000);
        p.previous().unwrap();
        assert_eq!((p.index(), p.position_ms()), (Some(1), 0));
        p.previous().unwrap();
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
}
