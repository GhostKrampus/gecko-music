//! Gecko core.
//!
//! The core owns playback, the queue and the library. Flutter (through
//! `flutter_rust_bridge`) and the Kotlin shell (through `UniFFI`) are both thin
//! clients of the same process-wide instance, so the core can start headless
//! from Kotlin for Android Auto or the lockscreen with no Flutter engine.

pub mod events;
pub mod library;
pub mod packages;
mod playback;
pub mod player;
mod session;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

pub use events::{CoreEvent, EventBus, Subscription};
pub use gecko_audio::OutputStatus;
pub use library::Library;
pub use player::{
    PlaybackState, Player, PlayerError, RepeatMode, SavedQueue, TrackRef, UnknownRepeatMode,
};

use gecko_audio::AudioEngine;
use playback::Link;

/// Version of the core, reported to clients and packages.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Settings the host passes when it starts the core.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CoreConfig {
    /// App-private folder for the library database and package storage.
    pub data_dir: PathBuf,
    /// Who started the core: "flutter", "kotlin-headless", "test".
    pub started_by: String,
}

impl CoreConfig {
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>, started_by: impl Into<String>) -> Self {
        CoreConfig {
            data_dir: data_dir.into(),
            started_by: started_by.into(),
        }
    }
}

/// A snapshot of the core that any client can render.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[non_exhaustive]
pub struct CoreStatus {
    pub version: String,
    pub started_by: String,
    pub library_schema: u32,
    pub track_count: u64,
    pub state: PlaybackState,
    pub queue_len: usize,
    pub index: Option<usize>,
    pub position_ms: u64,
    /// Duration of the current track, once known.
    pub duration_ms: Option<u64>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

pub struct Core {
    config: CoreConfig,
    library: Mutex<Library>,
    player: Arc<Mutex<Player>>,
    link: Arc<Mutex<Link>>,
    engine: Arc<AudioEngine>,
    events: EventBus,
    packages: Arc<packages::PackageHost>,
}

static CORE: OnceLock<Arc<Core>> = OnceLock::new();

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("the core has not been started")]
    NotStarted,
    #[error("library: {0}")]
    Library(#[from] library::LibraryError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Player(#[from] PlayerError),
}

/// A locked, read-only view of the player (see [`Core::player`]). Changes
/// go through [`Core::command`] so the audio engine follows them.
pub struct PlayerRef<'a>(parking_lot::MutexGuard<'a, Player>);

impl std::ops::Deref for PlayerRef<'_> {
    type Target = Player;
    fn deref(&self) -> &Player {
        &self.0
    }
}

impl Core {
    /// Start the process-wide core, or return the running one.
    ///
    /// Whoever calls first wins; later callers (for example Flutter attaching
    /// after Android Auto started the core headless) get the same instance.
    ///
    /// # Errors
    /// If the data directory or the library database can't be opened.
    pub fn start(config: CoreConfig) -> Result<Arc<Core>, CoreError> {
        // One opener at a time: two threads opening the database together
        // race on the file.
        static OPENING: Mutex<()> = parking_lot::const_mutex(());
        if let Some(core) = CORE.get() {
            return Ok(core.clone());
        }
        let _opening = OPENING.lock();
        if let Some(core) = CORE.get() {
            return Ok(core.clone());
        }
        let core = Self::open(config)?;
        // CORE is still empty and only set under OPENING, so this core is
        // the one stored.
        let stored = CORE.get_or_init(|| Arc::new(core));
        stored.restore_session();
        session::spawn_saver(stored);
        stored.events.emit(&CoreEvent::Started {
            started_by: stored.config.started_by.clone(),
        });
        Ok(stored.clone())
    }

    /// The running core, if any.
    ///
    /// # Errors
    /// [`CoreError::NotStarted`] before [`Core::start`].
    pub fn get() -> Result<Arc<Core>, CoreError> {
        CORE.get().cloned().ok_or(CoreError::NotStarted)
    }

    /// Open a core that is not the global one (tests, tools).
    ///
    /// # Errors
    /// As [`Core::open_with_output`].
    pub fn open(config: CoreConfig) -> Result<Core, CoreError> {
        Self::open_with_output(config, gecko_audio::platform_output())
    }

    /// Like [`Core::open`] with a chosen audio output (tests use a fast
    /// null output).
    ///
    /// # Errors
    /// If the data directory can't be created or the library database can't be opened or migrated.
    pub fn open_with_output(
        config: CoreConfig,
        output: Box<dyn gecko_audio::Output>,
    ) -> Result<Core, CoreError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let library = Library::open(&config.data_dir.join("library.db"))?;
        let events = EventBus::default();
        let player = Arc::new(Mutex::new(Player::new(events.clone())));
        let link = Arc::new(Mutex::new(Link::default()));
        let engine = Arc::new(AudioEngine::new(output)?);
        playback::spawn_event_loop(
            player.clone(),
            link.clone(),
            Arc::downgrade(&engine),
            events.clone(),
        )?;
        let packages = Arc::new(packages::PackageHost::open(&config.data_dir));
        // Package tracks (`gko://`) resolve through this core's own host,
        // headless starts too.
        engine.set_resolver(Some(packages::resolver(&packages)));
        Ok(Core {
            packages,
            player,
            link,
            engine,
            library: Mutex::new(library),
            events,
            config,
        })
    }

    /// A snapshot of the core for clients.
    ///
    /// # Errors
    /// If the library database can't be read.
    pub fn status(&self) -> Result<CoreStatus, CoreError> {
        let library = self.library.lock();
        let player = self.player.lock();
        Ok(CoreStatus {
            version: CORE_VERSION.to_string(),
            started_by: self.config.started_by.clone(),
            library_schema: library.schema_version()?,
            track_count: library.track_count()?,
            state: player.state(),
            queue_len: player.queue().len(),
            index: player.index(),
            position_ms: player.position_ms(),
            duration_ms: player.current().and_then(|t| t.duration_ms),
            shuffle: player.is_shuffled(),
            repeat: player.repeat(),
        })
    }

    /// Read-only access to the player. Use [`Core::command`] to change it,
    /// so the audio engine follows.
    pub fn player(&self) -> PlayerRef<'_> {
        PlayerRef(self.player.lock())
    }

    /// Run a player command, then bring the audio engine in line with it.
    ///
    /// # Errors
    /// Whatever `f` returns; the engine is brought in line either way.
    pub fn command<T>(
        &self,
        f: impl FnOnce(&mut Player) -> Result<T, PlayerError>,
    ) -> Result<T, PlayerError> {
        let mut p = self.player.lock();
        let out = f(&mut p);
        let mut link = self.link.lock();
        playback::sync(&mut p, &mut link, &self.engine);
        out
    }

    /// Let the platform shell choose route and format per stream.
    pub fn set_route_policy(&self, policy: Option<Arc<dyn gecko_audio::RoutePolicy>>) {
        self.engine.set_route_policy(policy);
    }

    /// The output device changed: reopen the stream where playback is.
    ///
    /// # Errors
    /// As [`Player::seek`].
    pub fn reroute(&self) -> Result<(), PlayerError> {
        self.engine.reroute();
        self.command(|p| {
            if p.current().is_some_and(|t| t.uri.is_some()) {
                let pos = p.position_ms();
                p.seek(pos)?;
            }
            Ok(())
        })
    }

    /// What the audio output is doing (for the output panel).
    pub fn output_status(&self) -> OutputStatus {
        self.engine.status()
    }

    /// Live levels of what is audible (for meters and visualizers).
    pub fn levels(&self) -> gecko_audio::LevelSnapshot {
        self.engine.levels()
    }

    pub fn library(&self) -> parking_lot::MutexGuard<'_, Library> {
        self.library.lock()
    }

    /// Tell every client the library changed (after a scan batch).
    pub fn notify_library_changed(&self) {
        let lib = self.library.lock();
        let tracks = lib.track_count().unwrap_or(0);
        drop(lib);
        self.events.emit(&CoreEvent::LibraryChanged { tracks });
    }

    /// Play a library node (an album, artist, track or "tracks") from its
    /// `start`-th track.
    ///
    /// # Errors
    /// [`CoreError`] if the node doesn't exist or the library can't be read.
    pub fn play_node(&self, node_id: &str, start: usize) -> Result<(), CoreError> {
        let rows = self.library.lock().tracks_for(node_id)?;
        let queue: Vec<TrackRef> = rows
            .into_iter()
            .map(|t| TrackRef::library(t.id, t.duration_ms, t.uri))
            .collect();
        let start = start.min(queue.len().saturating_sub(1));
        Ok(self.command(|p| p.set_queue(queue, start))?)
    }

    /// How DSD files play (see [`gecko_audio::DsdMode`]).
    pub fn set_dsd_mode(&self, mode: gecko_audio::DsdMode) {
        self.engine.set_dsd_mode(mode);
    }

    /// Bring back the queue saved by the last run, paused where it was.
    /// Nothing is opened until play is pressed. Returns whether a queue
    /// came back.
    pub fn restore_session(&self) -> bool {
        match session::load(&self.config.data_dir) {
            Some(saved) => self.player.lock().restore(saved),
            None => false,
        }
    }

    /// Save the queue now (tests, and before the process may die).
    ///
    /// # Errors
    /// If the session file can't be written.
    pub fn save_session(&self) -> std::io::Result<()> {
        let saved = self.player.lock().saved();
        session::save(&self.config.data_dir, saved.as_ref())
    }

    pub fn subscribe(&self) -> Subscription {
        self.events.subscribe()
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.config.data_dir
    }

    /// The folder holding cover images; a track's `artwork` is a file name
    /// in it.
    #[must_use]
    pub fn artwork_dir(&self) -> PathBuf {
        self.config.data_dir.join("artwork")
    }

    /// The library row behind a queue entry, if it came from the library and
    /// is still there.
    #[must_use]
    pub fn library_row(&self, track: &TrackRef) -> Option<library::TrackRow> {
        let id = track.library_id()?;
        self.library.lock().track(id).ok().flatten()
    }

    /// Play a library node shuffled, starting from a random track ("shuffle
    /// all", voice requests).
    ///
    /// # Errors
    /// [`CoreError`] if the node doesn't exist, has no tracks, or the library
    /// can't be read. Shuffle is left as it was then.
    pub fn shuffle_node(&self, node_id: &str) -> Result<(), CoreError> {
        let queue: Vec<TrackRef> = self
            .library
            .lock()
            .tracks_for(node_id)?
            .into_iter()
            .map(|t| TrackRef::library(t.id, t.duration_ms, t.uri))
            .collect();
        if queue.is_empty() {
            return Err(PlayerError::EmptyQueue.into());
        }
        // A random first track, so "shuffle all" doesn't always open the same way.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let start = usize::try_from(nanos).unwrap_or(0) % queue.len();
        Ok(self.command(|p| {
            p.set_shuffle(true);
            p.set_queue(queue, start)
        })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_and_reports_status() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(CoreConfig {
            data_dir: dir.path().into(),
            started_by: "test".into(),
        })
        .unwrap();
        let status = core.status().unwrap();
        assert_eq!(status.state, PlaybackState::Idle);
        assert_eq!(status.track_count, 0);
        assert_eq!(status.library_schema, library::SCHEMA_VERSION);
    }

    #[test]
    fn a_queue_where_nothing_plays_ends_even_with_repeat() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open_with_output(
            CoreConfig {
                data_dir: dir.path().into(),
                started_by: "test".into(),
            },
            Box::new(gecko_audio::NullOutput::with_speed(10.0)),
        )
        .unwrap();
        let missing = dir.path().join("missing.flac");
        let tracks = (0..3)
            .map(|i| TrackRef::new(format!("t{i}"), None).with_uri(missing.to_string_lossy()))
            .collect();
        core.command(|p| {
            p.set_repeat(RepeatMode::All);
            p.set_queue(tracks, 0)
        })
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while core.player().state() != PlaybackState::Ended {
            assert!(std::time::Instant::now() < deadline, "still retrying");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn queue_survives_a_restart_paused() {
        let dir = tempfile::tempdir().unwrap();
        let config = CoreConfig {
            data_dir: dir.path().into(),
            started_by: "test".into(),
        };
        {
            let core = Core::open(config.clone()).unwrap();
            let tracks = (0..4)
                .map(|i| TrackRef::new(format!("t{i}"), Some(60_000)))
                .collect();
            core.command(|p| {
                p.set_queue(tracks, 2)?;
                p.set_shuffle(true);
                p.set_repeat(RepeatMode::All);
                p.seek(12_345)
            })
            .unwrap();
            core.save_session().unwrap();
        }
        let core = Core::open(config).unwrap();
        assert!(core.restore_session());
        let s = core.status().unwrap();
        assert_eq!(s.state, PlaybackState::Paused);
        assert_eq!(s.queue_len, 4);
        assert_eq!(s.index, Some(0));
        assert_eq!(s.position_ms, 12_345);
        assert!(s.shuffle);
        assert_eq!(s.repeat, RepeatMode::All);
        assert_eq!(core.player().current().unwrap().id, "t2");
        // Unshuffling brings back the user's order around the same track.
        core.command(|p| {
            p.set_shuffle(false);
            Ok(())
        })
        .unwrap();
        let ids: Vec<_> = core.player().queue().iter().map(|t| t.id.clone()).collect();
        assert_eq!(ids, ["t0", "t1", "t2", "t3"]);
        assert_eq!(core.player().index(), Some(2));
        // A queue that is already playing is never replaced.
        assert!(!core.restore_session());
    }

    #[test]
    fn global_start_is_shared() {
        let dir = tempfile::tempdir().unwrap();
        let a = Core::start(CoreConfig {
            data_dir: dir.path().into(),
            started_by: "kotlin-headless".into(),
        })
        .unwrap();
        let b = Core::start(CoreConfig {
            data_dir: dir.path().join("ignored"),
            started_by: "flutter".into(),
        })
        .unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(b.status().unwrap().started_by, "kotlin-headless");
    }

    #[test]
    fn plays_a_gapless_album_through_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let files = gecko_audio::testalbum::write_test_album(&dir.path().join("album"), 1).unwrap();
        let core = Core::open_with_output(
            CoreConfig {
                data_dir: dir.path().into(),
                started_by: "test".into(),
            },
            Box::new(gecko_audio::NullOutput::with_speed(10.0)),
        )
        .unwrap();
        let sub = core.subscribe();
        let tracks = files
            .iter()
            .enumerate()
            .map(|(i, f)| TrackRef::new(format!("t{i}"), None).with_uri(f.to_str().unwrap()))
            .collect();
        core.command(|p| p.set_queue(tracks, 0)).unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut changes = Vec::new();
        let mut states = Vec::new();
        while std::time::Instant::now() < deadline {
            match sub.recv_timeout(std::time::Duration::from_millis(100)) {
                Some(CoreEvent::TrackChanged { index, .. }) => changes.push(index),
                Some(CoreEvent::State { state }) => {
                    states.push(state);
                    if state == PlaybackState::Ended {
                        break;
                    }
                }
                Some(CoreEvent::Error { message }) => panic!("{message}"),
                _ => {}
            }
        }
        assert_eq!(changes, vec![Some(0), Some(1), Some(2)]);
        assert_eq!(states.last(), Some(&PlaybackState::Ended));
        let s = core.status().unwrap();
        assert_eq!(s.duration_ms, Some(1000));
        assert_eq!(s.position_ms, 1000);
    }

    #[test]
    fn seek_and_pause_follow_the_player() {
        let dir = tempfile::tempdir().unwrap();
        let files = gecko_audio::testalbum::write_test_album(&dir.path().join("album"), 4).unwrap();
        let core = Core::open_with_output(
            CoreConfig {
                data_dir: dir.path().into(),
                started_by: "test".into(),
            },
            Box::new(gecko_audio::NullOutput::realtime()),
        )
        .unwrap();
        let t = TrackRef::new("a", None).with_uri(files[0].to_str().unwrap());
        core.command(|p| p.set_queue(vec![t], 0)).unwrap();
        let wait_for = |cond: &dyn Fn(&CoreStatus) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                let s = core.status().unwrap();
                if cond(&s) {
                    return s;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("timed out: {:?}", core.status().unwrap());
        };
        wait_for(&|s| s.state == PlaybackState::Playing && s.position_ms > 100);
        let asked = std::time::Instant::now();
        core.command(|p| p.seek(3_000)).unwrap();
        let s = wait_for(&|s| s.position_ms >= 3_100);
        // However slow the machine, playback can't be further on than the
        // time since the seek allows.
        let elapsed = u64::try_from(asked.elapsed().as_millis()).unwrap();
        assert!(
            s.position_ms <= 3_000 + elapsed + 50,
            "{s:?} after {elapsed} ms"
        );

        core.command(super::player::Player::pause).unwrap();
        wait_for(&|s| s.state == PlaybackState::Paused);
        // Let progress already on its way arrive, then the clock must hold.
        let mut a = core.status().unwrap().position_ms;
        let settle = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let b = core.status().unwrap().position_ms;
            if b == a || std::time::Instant::now() > settle {
                break;
            }
            a = b;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(
            core.status().unwrap().position_ms,
            a,
            "paused clock must not move"
        );
    }

    fn fast_core(dir: &std::path::Path, speed: f64) -> Core {
        Core::open_with_output(
            CoreConfig {
                data_dir: dir.into(),
                started_by: "test".into(),
            },
            Box::new(gecko_audio::NullOutput::with_speed(speed)),
        )
        .unwrap()
    }

    /// Track ids in the order they became current, until playback ends.
    fn play_order(sub: &Subscription, core: &Core, errors: &mut Vec<String>) -> Vec<String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut ids = Vec::new();
        while std::time::Instant::now() < deadline {
            match sub.recv_timeout(std::time::Duration::from_millis(100)) {
                Some(CoreEvent::TrackChanged {
                    track_id: Some(id), ..
                }) => ids.push(id),
                Some(CoreEvent::Error { message }) => errors.push(message),
                Some(CoreEvent::State {
                    state: PlaybackState::Ended,
                }) => return ids,
                _ => {}
            }
        }
        panic!("never ended: {ids:?}, {:?}", core.status());
    }

    #[test]
    fn a_track_that_cannot_open_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let files = gecko_audio::testalbum::write_test_album(&dir.path().join("album"), 1).unwrap();
        let core = fast_core(dir.path(), 10.0);
        let sub = core.subscribe();
        let missing = dir.path().join("missing.flac");
        let tracks = vec![
            TrackRef::new("good-1", None).with_uri(files[0].to_string_lossy()),
            TrackRef::new("missing", None).with_uri(missing.to_string_lossy()),
            TrackRef::new("good-2", None).with_uri(files[1].to_string_lossy()),
        ];
        core.command(|p| p.set_queue(tracks, 0)).unwrap();
        let mut errors = Vec::new();
        let order = play_order(&sub, &core, &mut errors);
        assert_eq!(order.first().map(String::as_str), Some("good-1"));
        assert_eq!(order.last().map(String::as_str), Some("good-2"));
        assert!(!errors.is_empty(), "the missing file is reported");
    }

    #[test]
    fn changing_what_plays_next_after_preload_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let files = gecko_audio::testalbum::write_test_album(&dir.path().join("album"), 2).unwrap();
        let core = fast_core(dir.path(), 4.0);
        let sub = core.subscribe();
        let track =
            |id: &str, i: usize| TrackRef::new(id, None).with_uri(files[i].to_string_lossy());
        core.command(|p| p.set_queue(vec![track("first", 0), track("planned", 1)], 0))
            .unwrap();
        // Decoding runs far ahead of playback, so by the time the first
        // track has played a little the planned one is already preloaded.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while core.status().unwrap().position_ms < 200 {
            assert!(std::time::Instant::now() < deadline, "never started");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        core.command(|p| {
            p.play_next(track("inserted", 2));
            Ok(())
        })
        .unwrap();
        let mut errors = Vec::new();
        let order = play_order(&sub, &core, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(order, ["first", "inserted", "planned"]);
    }
}
