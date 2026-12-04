//! Playback control: play, pause, seek, skip, and what happens when a track
//! ends.

use super::{CoreEvent, PlaybackState, Player, PlayerError, RepeatMode};

/// Position events are sent when playback crosses a multiple of this.
const POSITION_EVENT_MS: u64 = 250;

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

    pub(super) fn next_index(&self, i: usize, user_skip: bool) -> Option<usize> {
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
    use crate::events::EventBus;
    use crate::player::testutil::*;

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
    fn play_index_jumps() {
        let mut p = seeded(4);
        p.on_ready().unwrap();
        p.play_index(3).unwrap();
        assert_eq!((p.index(), p.state()), (Some(3), PlaybackState::Loading));
        assert_eq!(p.play_index(4), Err(PlayerError::OutOfRange(4)));
    }
}
