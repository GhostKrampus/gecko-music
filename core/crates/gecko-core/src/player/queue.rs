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
