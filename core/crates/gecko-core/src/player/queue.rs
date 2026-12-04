//! Editing the queue: replace, add, remove, move, shuffle, save and restore.

use super::{PlaybackState, Player, PlayerError, SavedQueue, SplitMix64, TrackRef};

impl Player {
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
    pub(super) fn shuffle_around(&mut self, start: usize) {
        let mut rng = std::mem::replace(&mut self.rng, SplitMix64(0));
        self.reorder(|pairs| {
            let first = pairs.remove(start);
            rng.shuffle(pairs);
            pairs.insert(0, first);
        });
        self.rng = rng;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::player::testutil::*;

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
}
