//! Gecko core.
//!
//! The core owns playback, the queue and the library. Flutter (through
//! flutter_rust_bridge) and the Kotlin shell (through UniFFI) are both thin
//! clients of the same process-wide instance, so the core can start headless
//! from Kotlin for Android Auto or the lockscreen with no Flutter engine.

pub mod events;
pub mod library;
pub mod player;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

pub use events::{CoreEvent, EventBus, Subscription};
pub use library::Library;
pub use player::{PlaybackState, Player, PlayerError, RepeatMode, TrackRef};

/// Version of the core, reported to clients and packages.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Settings the host passes when it starts the core.
#[derive(Debug, Clone)]
pub struct CoreConfig {
    /// App-private folder for the library database and package storage.
    pub data_dir: PathBuf,
    /// Who started the core: "flutter", "kotlin-headless", "test".
    pub started_by: String,
}

/// A snapshot of the core that any client can render.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CoreStatus {
    pub version: String,
    pub started_by: String,
    pub library_schema: u32,
    pub track_count: u64,
    pub state: PlaybackState,
    pub queue_len: usize,
    pub index: Option<usize>,
    pub position_ms: u64,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

pub struct Core {
    config: CoreConfig,
    library: Mutex<Library>,
    player: Mutex<Player>,
    events: EventBus,
}

static CORE: OnceLock<Arc<Core>> = OnceLock::new();

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("the core has not been started")]
    NotStarted,
    #[error("library: {0}")]
    Library(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Player(#[from] PlayerError),
}

impl Core {
    /// Start the process-wide core, or return the running one.
    ///
    /// Whoever calls first wins; later callers (for example Flutter attaching
    /// after Android Auto started the core headless) get the same instance.
    pub fn start(config: CoreConfig) -> Result<Arc<Core>, CoreError> {
        if let Some(core) = CORE.get() {
            return Ok(core.clone());
        }
        let core = Arc::new(Self::open(config)?);
        // Another thread may have won the race; use whichever got stored.
        let stored = CORE.get_or_init(|| core);
        stored.events.emit(CoreEvent::Started {
            started_by: stored.config.started_by.clone(),
        });
        Ok(stored.clone())
    }

    /// The running core, if any.
    pub fn get() -> Result<Arc<Core>, CoreError> {
        CORE.get().cloned().ok_or(CoreError::NotStarted)
    }

    /// Open a core that is not the global one (tests, tools).
    pub fn open(config: CoreConfig) -> Result<Core, CoreError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let library = Library::open(&config.data_dir.join("library.db"))?;
        let events = EventBus::default();
        Ok(Core {
            player: Mutex::new(Player::new(events.clone())),
            library: Mutex::new(library),
            events,
            config,
        })
    }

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
            shuffle: player.shuffle(),
            repeat: player.repeat(),
        })
    }

    pub fn player(&self) -> parking_lot::MutexGuard<'_, Player> {
        self.player.lock()
    }

    pub fn library(&self) -> parking_lot::MutexGuard<'_, Library> {
        self.library.lock()
    }

    pub fn subscribe(&self) -> Subscription {
        self.events.subscribe()
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.config.data_dir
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
}
