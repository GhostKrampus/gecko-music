//! Glue between the player (what should play) and the audio engine (what is
//! playing). The player stays the single source of truth; after every player
//! command [`sync`] makes the engine match it, and [`on_engine_event`] feeds
//! what the device actually played back into the player.
//!
//! Lock order: player, then link.

use std::sync::{Arc, Weak};
use std::time::Duration;

use gecko_audio::{AudioEngine, EngineEvent};
use parking_lot::Mutex;

use crate::events::{CoreEvent, EventBus};
use crate::player::{PlaybackState, Player};

/// What the engine holds right now, by queue entry uid and engine token.
#[derive(Debug, Default)]
pub(crate) struct Link {
    loaded: Option<Entry>,
    loaded_seek_gen: u64,
    preloaded: Option<Entry>,
    preloaded_duration: Option<u64>,
    /// The engine has started decoding the preloaded track into the ring.
    preload_committed: bool,
    next_token: u64,
    /// Tracks that failed to open in a row; reset when one loads.
    failed_in_a_row: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    uid: u64,
    token: u64,
}

impl Link {
    fn alloc_token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }
}

/// Make the engine match the player.
pub(crate) fn sync(p: &mut Player, link: &mut Link, engine: &AudioEngine) {
    let current = p
        .index()
        .and_then(|i| Some((p.uid_at(i)?, p.current()?.uri.clone())));
    let Some((uid, Some(uri))) = current else {
        // Nothing to play, or a simulated track (no audio): stop the engine.
        if link.loaded.take().is_some() {
            engine.stop();
        }
        link.preloaded = None;
        if current.is_some() && p.state() == PlaybackState::Loading {
            let _ = p.on_ready();
        }
        return;
    };
    let moved = link.loaded.map(|e| e.uid) != Some(uid);
    let sought = p.seek_gen() != link.loaded_seek_gen;
    if moved || sought {
        let token = link.alloc_token();
        // A new entry starts at 0 unless it was restored paused mid-track.
        engine.load(token, uri, p.position_ms());
        link.loaded = Some(Entry { uid, token });
        link.loaded_seek_gen = p.seek_gen();
        link.preloaded = None;
        link.preload_committed = false;
    }

    match p.state() {
        PlaybackState::Playing | PlaybackState::Loading => engine.play(),
        PlaybackState::Paused => engine.pause(),
        PlaybackState::Idle | PlaybackState::Ended => {}
    }

    // Preload what plays next, for gapless.
    let next = p
        .peek_next_index()
        .and_then(|i| Some((p.uid_at(i)?, p.queue()[i].uri.clone()?)));
    if link.preload_committed && link.preloaded.map(|e| e.uid) != next.as_ref().map(|n| n.0) {
        // The old next track is already queued behind this one; the only way
        // to change it is to restart the current track where it is.
        if let (Some(loaded), Some(uri)) = (link.loaded, p.current().and_then(|t| t.uri.clone())) {
            let token = link.alloc_token();
            engine.load(token, uri, p.position_ms());
            link.loaded = Some(Entry {
                uid: loaded.uid,
                token,
            });
        }
        link.preloaded = None;
        link.preload_committed = false;
    }
    match next {
        Some((uid, uri)) => {
            // Keep the preload if it already holds this queue entry. With
            // repeat-one the entry is the playing one itself; it still gets
            // a preload slot (and token) of its own.
            let have = link.preloaded.map(|e| e.uid) == Some(uid);
            if !have {
                let token = link.alloc_token();
                engine.preload(token, Some(uri));
                link.preloaded = Some(Entry { uid, token });
                link.preloaded_duration = None;
                link.preload_committed = false;
            }
        }
        None => {
            if link.preloaded.take().is_some() {
                engine.preload(0, None);
            }
        }
    }
}

/// Apply one engine event to the player.
pub(crate) fn on_engine_event(
    p: &mut Player,
    link: &mut Link,
    engine: &AudioEngine,
    event: EngineEvent,
    bus: &EventBus,
) {
    match event {
        EngineEvent::Loaded {
            token, duration_ms, ..
        } => {
            if link.loaded.map(|e| e.token) == Some(token) {
                link.failed_in_a_row = 0;
                p.set_current_duration(duration_ms);
                if p.state() == PlaybackState::Loading {
                    let _ = p.on_ready();
                }
            } else if link.preloaded.map(|e| e.token) == Some(token) {
                link.preloaded_duration = duration_ms;
                link.preload_committed = true;
            }
        }
        EngineEvent::Started { token } => {
            if link.preloaded.map(|e| e.token) == Some(token) {
                // Gapless boundary: the device is already playing the next
                // track, so advance the player without reloading.
                let entry = link.preloaded.take();
                link.preload_committed = false;
                p.on_track_finished();
                link.loaded = entry;
                link.loaded_seek_gen = p.seek_gen();
                p.set_current_duration(link.preloaded_duration.take());
                if p.state() == PlaybackState::Loading {
                    let _ = p.on_ready();
                }
                sync(p, link, engine);
            }
        }
        EngineEvent::Progress {
            frames,
            sample_rate,
        } => p.on_frames_played(frames, sample_rate),
        EngineEvent::Finished { token } => {
            if link.loaded.map(|e| e.token) == Some(token) {
                link.loaded = None;
                p.on_track_finished();
                sync(p, link, engine);
            }
        }
        EngineEvent::Underrun { total } => {
            log::warn!("audio underrun ({total} so far)");
        }
        EngineEvent::Error { token, message } => {
            log::error!("audio error on token {token}: {message}");
            bus.emit(&CoreEvent::Error {
                message: message.clone(),
            });
            if link.loaded.map(|e| e.token) == Some(token) {
                // Skip what cannot play, like most players. With repeat on,
                // `skip_next` wraps, so stop once every entry has failed in a row
                // instead of retrying forever.
                link.loaded = None;
                link.failed_in_a_row += 1;
                if link.failed_in_a_row >= p.queue().len() {
                    link.failed_in_a_row = 0;
                    p.finish();
                    sync(p, link, engine);
                } else if p.skip_next().is_ok() {
                    sync(p, link, engine);
                }
            } else if link.preloaded.map(|e| e.token) == Some(token) {
                link.preloaded = None;
            }
        }
    }
}

/// Run engine events into the player until the engine goes away.
pub(crate) fn spawn_event_loop(
    player: Arc<Mutex<Player>>,
    link: Arc<Mutex<Link>>,
    engine: Weak<AudioEngine>,
    bus: EventBus,
) -> std::io::Result<()> {
    let Some(rx) = engine.upgrade().map(|e| e.events().clone()) else {
        return Ok(());
    };
    std::thread::Builder::new()
        .name("gecko-playback".into())
        .spawn(move || loop {
            let event = match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(e) => e,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    if engine.strong_count() == 0 {
                        return;
                    }
                    continue;
                }
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
            };
            let Some(engine) = engine.upgrade() else {
                return;
            };
            let mut p = player.lock();
            let mut l = link.lock();
            on_engine_event(&mut p, &mut l, &engine, event, &bus);
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::TrackRef;

    fn engine() -> AudioEngine {
        AudioEngine::new(Box::new(gecko_audio::NullOutput::with_speed(8.0))).unwrap()
    }

    fn player(tracks: Vec<TrackRef>) -> Player {
        let mut p = Player::new(EventBus::default());
        p.set_queue(tracks, 0).unwrap();
        p
    }

    #[test]
    fn a_track_without_audio_plays_without_the_engine() {
        let engine = engine();
        let mut p = player(vec![TrackRef::new("silent", Some(1_000))]);
        let mut link = Link::default();
        sync(&mut p, &mut link, &engine);
        assert!(link.loaded.is_none());
        assert_eq!(p.state(), PlaybackState::Playing);
    }

    #[test]
    fn a_track_with_audio_is_loaded_once() {
        let engine = engine();
        let mut p = player(vec![TrackRef::new("a", None).with_uri("/missing.flac")]);
        let mut link = Link::default();
        sync(&mut p, &mut link, &engine);
        let first = link.loaded.unwrap();
        sync(&mut p, &mut link, &engine);
        assert_eq!(
            link.loaded,
            Some(first),
            "nothing changed, nothing reloaded"
        );
    }

    #[test]
    fn errors_skip_and_stop_once_everything_failed() {
        let engine = engine();
        let bus = EventBus::default();
        let errors = bus.subscribe();
        let mut p = player(vec![
            TrackRef::new("a", None).with_uri("/a.flac"),
            TrackRef::new("b", None).with_uri("/b.flac"),
        ]);
        let mut link = Link::default();
        sync(&mut p, &mut link, &engine);
        for expected_index in [1, 0] {
            let token = link.loaded.unwrap().token;
            let error = EngineEvent::Error {
                token,
                message: "can't open".into(),
            };
            on_engine_event(&mut p, &mut link, &engine, error, &bus);
            if expected_index == 1 {
                assert_eq!(p.index(), Some(1), "the bad track is skipped");
            }
        }
        // Both failed in a row: stop instead of retrying forever.
        assert_eq!(p.state(), PlaybackState::Ended);
        assert_eq!(link.failed_in_a_row, 0);
        assert!(matches!(
            errors.recv_timeout(Duration::from_secs(1)),
            Some(CoreEvent::Error { .. })
        ));
    }
}
