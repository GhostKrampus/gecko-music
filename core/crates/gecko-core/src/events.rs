//! One event stream for every client.

use std::sync::Arc;

use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;

use crate::player::{PlaybackState, RepeatMode};

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum CoreEvent {
    Started {
        started_by: String,
    },
    State {
        state: PlaybackState,
    },
    TrackChanged {
        index: Option<usize>,
        track_id: Option<String>,
    },
    QueueChanged {
        len: usize,
    },
    Position {
        position_ms: u64,
    },
    ModesChanged {
        shuffle: bool,
        repeat: RepeatMode,
    },
    /// Something could not play (the player skips it).
    Error {
        message: String,
    },
    /// The library store changed (a scan batch landed).
    LibraryChanged {
        tracks: u64,
    },
}

/// Fan-out bus: every subscriber gets every event. Dropped subscribers are
/// pruned on the next emit.
#[derive(Clone, Default)]
pub struct EventBus {
    subscribers: Arc<Mutex<Vec<Sender<CoreEvent>>>>,
}

pub struct Subscription {
    rx: Receiver<CoreEvent>,
}

impl Subscription {
    #[must_use]
    pub fn recv(&self) -> Option<CoreEvent> {
        self.rx.recv().ok()
    }
    #[must_use]
    pub fn try_recv(&self) -> Option<CoreEvent> {
        self.rx.try_recv().ok()
    }
    #[must_use]
    pub fn recv_timeout(&self, timeout: std::time::Duration) -> Option<CoreEvent> {
        self.rx.recv_timeout(timeout).ok()
    }
}

impl EventBus {
    #[must_use]
    pub fn subscribe(&self) -> Subscription {
        let (tx, rx) = unbounded();
        self.subscribers.lock().push(tx);
        Subscription { rx }
    }

    pub fn emit(&self, event: &CoreEvent) {
        self.subscribers
            .lock()
            .retain(|tx| tx.send(event.clone()).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fans_out_and_prunes() {
        let bus = EventBus::default();
        let a = bus.subscribe();
        let b = bus.subscribe();
        drop(b);
        bus.emit(&CoreEvent::QueueChanged { len: 3 });
        assert_eq!(a.try_recv(), Some(CoreEvent::QueueChanged { len: 3 }));
        assert_eq!(bus.subscribers.lock().len(), 1);
    }
}
