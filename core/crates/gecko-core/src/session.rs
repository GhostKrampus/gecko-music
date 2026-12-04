//! Saves the queue between runs and brings it back paused, so playback can
//! resume from the lockscreen, a Bluetooth play button or Android Auto after
//! Android killed the process.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crate::events::CoreEvent;
use crate::player::{PlaybackState, SavedQueue};
use crate::Core;

/// While playing, the position is saved at most this often.
const POSITION_EVERY: Duration = Duration::from_secs(10);
/// Bursts of events (a queue change is several) are saved once: after
/// this long without events...
const SETTLE: Duration = Duration::from_millis(300);
/// ...or this long after the first, since position events never pause
/// while playing.
const SETTLE_AT_MOST: Duration = Duration::from_secs(1);

pub(crate) fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("session.json")
}

pub(crate) fn load(data_dir: &Path) -> Option<SavedQueue> {
    let text = std::fs::read_to_string(path(data_dir)).ok()?;
    serde_json::from_str(&text)
        .map_err(|e| log::warn!("ignoring an unreadable session file: {e}"))
        .ok()
}

/// Write atomically: a crash mid-write keeps the previous session.
pub(crate) fn save(data_dir: &Path, saved: Option<&SavedQueue>) -> std::io::Result<()> {
    let target = path(data_dir);
    let Some(saved) = saved else {
        return match std::fs::remove_file(&target) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    let tmp = target.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(saved)?)?;
    std::fs::rename(tmp, target)
}

/// Follow the core's events and save the queue when it changes, when
/// playback pauses, and every few seconds while playing.
pub(crate) fn spawn_saver(core: &Arc<Core>) {
    let sub = core.subscribe();
    let weak: Weak<Core> = Arc::downgrade(core);
    let spawned = std::thread::Builder::new()
        .name("gecko-session".into())
        .spawn(move || {
            let mut last_position_save = Instant::now();
            while let Some(event) = sub.recv() {
                let urgent = match &event {
                    CoreEvent::Position { .. } => {
                        if last_position_save.elapsed() < POSITION_EVERY {
                            continue;
                        }
                        false
                    }
                    CoreEvent::State { state } => {
                        matches!(state, PlaybackState::Paused | PlaybackState::Ended)
                    }
                    CoreEvent::TrackChanged { .. }
                    | CoreEvent::QueueChanged { .. }
                    | CoreEvent::ModesChanged { .. } => false,
                    _ => continue,
                };
                if !urgent {
                    // Let a burst finish, then save once.
                    let deadline = Instant::now() + SETTLE_AT_MOST;
                    while Instant::now() < deadline && sub.recv_timeout(SETTLE).is_some() {}
                }
                let Some(core) = weak.upgrade() else { break };
                let saved = core.player().saved();
                if let Err(e) = save(core.data_dir(), saved.as_ref()) {
                    log::warn!("could not save the session: {e}");
                }
                last_position_save = Instant::now();
            }
        });
    if let Err(e) = spawned {
        log::error!("could not start the session saver: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::player::{Player, TrackRef};

    fn queue() -> SavedQueue {
        let mut p = Player::new(EventBus::default());
        let tracks = vec![
            TrackRef::new("a", Some(1_000)).with_uri("/a.flac"),
            TrackRef::new("b", Some(2_000)),
        ];
        p.set_queue(tracks, 1).unwrap();
        p.saved().unwrap()
    }

    #[test]
    fn saves_loads_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).is_none());
        let saved = queue();
        save(dir.path(), Some(&saved)).unwrap();
        let back = load(dir.path()).unwrap();
        assert_eq!(back.index, 1);
        assert_eq!(back.tracks.len(), 2);
        assert_eq!(back.tracks[0].uri.as_deref(), Some("/a.flac"));
        assert!(!dir.path().join("session.json.tmp").exists());
        save(dir.path(), None).unwrap();
        assert!(load(dir.path()).is_none());
        // Clearing twice is fine.
        save(dir.path(), None).unwrap();
    }

    #[test]
    fn unreadable_session_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(path(dir.path()), "{not json").unwrap();
        assert!(load(dir.path()).is_none());
    }
}
