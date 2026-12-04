//! Kotlin API (`UniFFI`). The Kotlin shell uses this for headless starts
//! (Android Auto, lockscreen, Media3 session) with no Flutter engine.
//!
//! # Errors
//! Every fallible call fails with a [`GeckoError`]. Its variants name the
//! cases the shell can act on (the core not started, a bad index, an
//! unknown node, bad input); everything else is [`GeckoError::Failed`] with
//! a readable reason to show or log.
#![allow(
    clippy::missing_errors_doc,
    reason = "one error convention for every export, documented above"
)]

use std::sync::Arc;

use gecko_core::player::Player;
use gecko_core::{Core, CoreConfig};

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[non_exhaustive]
pub enum GeckoError {
    /// Start the core with [`shell_start_core`] first.
    #[error("the core has not been started")]
    NotStarted,
    #[error("the queue is empty")]
    EmptyQueue,
    #[error("index {index} is outside the queue")]
    OutOfRange { index: u32 },
    /// The player can't do that in its current state.
    #[error("{reason}")]
    InvalidTransition { reason: String },
    #[error("no such node: {id}")]
    NoNode { id: String },
    /// An argument the shell passed couldn't be understood.
    #[error("bad input: {reason}")]
    BadInput { reason: String },
    #[error("{reason}")]
    Failed { reason: String },
}

impl GeckoError {
    fn failed(e: impl std::fmt::Display) -> Self {
        GeckoError::Failed {
            reason: e.to_string(),
        }
    }
}

impl From<std::io::Error> for GeckoError {
    fn from(e: std::io::Error) -> Self {
        GeckoError::failed(e)
    }
}

impl From<anyhow::Error> for GeckoError {
    fn from(e: anyhow::Error) -> Self {
        GeckoError::failed(format!("{e:#}"))
    }
}

impl From<gecko_core::PlayerError> for GeckoError {
    fn from(e: gecko_core::PlayerError) -> Self {
        use gecko_core::PlayerError as P;
        match e {
            P::EmptyQueue => GeckoError::EmptyQueue,
            P::OutOfRange(i) => GeckoError::OutOfRange {
                index: u32::try_from(i).unwrap_or(u32::MAX),
            },
            P::InvalidTransition { .. } => GeckoError::InvalidTransition {
                reason: e.to_string(),
            },
        }
    }
}

impl From<gecko_core::library::LibraryError> for GeckoError {
    fn from(e: gecko_core::library::LibraryError) -> Self {
        match e {
            gecko_core::library::LibraryError::NoNode(id) => GeckoError::NoNode { id },
            e @ gecko_core::library::LibraryError::Sql(_) => GeckoError::failed(e),
        }
    }
}

impl From<gecko_core::CoreError> for GeckoError {
    fn from(e: gecko_core::CoreError) -> Self {
        use gecko_core::CoreError as C;
        match e {
            C::NotStarted => GeckoError::NotStarted,
            C::Player(p) => p.into(),
            C::Library(l) => l.into(),
            C::Io(e) => GeckoError::failed(e),
        }
    }
}

impl From<gecko_core::UnknownRepeatMode> for GeckoError {
    fn from(e: gecko_core::UnknownRepeatMode) -> Self {
        GeckoError::BadInput {
            reason: e.to_string(),
        }
    }
}

#[derive(uniffi::Record)]
#[non_exhaustive]
pub struct ShellStatus {
    pub version: String,
    pub started_by: String,
    pub track_count: u64,
    pub state: String,
    pub queue_len: u32,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub index: Option<u32>,
    pub track_id: Option<String>,
    pub shuffle: bool,
    pub repeat: String,
}

fn shell_status(core: &Core) -> Result<ShellStatus, GeckoError> {
    let s = core.status()?;
    let track_id = core.player().current().map(|t| t.id.clone());
    Ok(ShellStatus {
        version: s.version,
        started_by: s.started_by,
        track_count: s.track_count,
        state: s.state.as_str().to_string(),
        queue_len: u32::try_from(s.queue_len).unwrap_or(u32::MAX),
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
        index: s.index.and_then(|i| u32::try_from(i).ok()),
        track_id,
        shuffle: s.shuffle,
        repeat: s.repeat.as_str().to_string(),
    })
}

/// Receives every core event as JSON on a core-owned thread.
#[uniffi::export(with_foreign)]
pub trait CoreListener: Send + Sync {
    fn on_event(&self, json: String);
}

/// Start the core from Kotlin (headless), or attach to the running one.
#[uniffi::export]
pub fn shell_start_core(data_dir: String, started_by: String) -> Result<ShellStatus, GeckoError> {
    let core = Core::start(CoreConfig::new(data_dir, started_by))?;
    shell_status(&core)
}

#[uniffi::export]
pub fn shell_status_now() -> Result<ShellStatus, GeckoError> {
    shell_status(&*Core::get()?)
}

#[uniffi::export]
#[must_use]
pub fn shell_ping() -> String {
    format!("gecko-core {}", gecko_core::CORE_VERSION)
}

#[uniffi::export]
pub fn shell_toggle() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(Player::toggle)?)
}

#[uniffi::export]
pub fn shell_next() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(Player::skip_next)?)
}

#[uniffi::export]
pub fn shell_previous() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(Player::skip_previous)?)
}

#[uniffi::export]
pub fn shell_seek(position_ms: u64) -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| p.seek(position_ms))?)
}

#[uniffi::export]
pub fn shell_play_index(index: u32) -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| p.play_index(index as usize))?)
}

/// Queue entry ids in play order (for the media session's playlist).
#[uniffi::export]
pub fn shell_queue_ids() -> Result<Vec<String>, GeckoError> {
    Ok(Core::get()?
        .player()
        .queue()
        .iter()
        .map(|t| t.id.clone())
        .collect())
}

/// A browse node for Android Auto and other media browsers.
#[derive(uniffi::Record)]
#[non_exhaustive]
pub struct ShellNode {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    /// File name in [`shell_artwork_dir`].
    pub artwork: Option<String>,
    pub browsable: bool,
    pub playable: bool,
    pub quality: Option<String>,
    pub duration_ms: Option<u64>,
}

impl From<gecko_core::library::BrowseNode> for ShellNode {
    fn from(n: gecko_core::library::BrowseNode) -> Self {
        ShellNode {
            id: n.id,
            title: n.title,
            subtitle: n.subtitle,
            artwork: n.artwork,
            browsable: n.browsable,
            playable: n.playable,
            quality: n.quality,
            duration_ms: n.duration_ms,
        }
    }
}

#[derive(uniffi::Record)]
#[non_exhaustive]
pub struct ShellPage {
    pub node: ShellNode,
    pub children: Vec<ShellNode>,
    pub total: u64,
}

/// Browse the library: `root`, `recent`, `albums`, `artists`, `tracks`,
/// `album:<id>`, `artist:<id>`, `track:<id>`.
#[uniffi::export]
pub fn shell_browse(node_id: &str, offset: u64, limit: u64) -> Result<ShellPage, GeckoError> {
    let page = Core::get()?.library().browse(node_id, offset, limit)?;
    Ok(ShellPage {
        node: page.node.into(),
        children: page.children.into_iter().map(Into::into).collect(),
        total: page.total,
    })
}

/// Artists, albums and tracks matching `query`.
#[uniffi::export]
pub fn shell_search(query: &str, limit: u32) -> Result<Vec<ShellNode>, GeckoError> {
    let found = Core::get()?.library().search(query, u64::from(limit))?;
    Ok(found.into_iter().map(Into::into).collect())
}

/// Play an album, artist, track or `tracks` node from its `start`-th track.
/// `shuffle` turns shuffle on first (for "shuffle all" and voice requests).
#[uniffi::export]
pub fn shell_play_node(node_id: &str, start: u32, shuffle: bool) -> Result<(), GeckoError> {
    let core = Core::get()?;
    if shuffle {
        Ok(core.shuffle_node(node_id)?)
    } else {
        Ok(core.play_node(node_id, start as usize)?)
    }
}

/// One queue entry as the media session shows it.
#[derive(uniffi::Record)]
#[non_exhaustive]
pub struct ShellSong {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// File name in [`shell_artwork_dir`].
    pub artwork: Option<String>,
    /// "FLAC 24/96", "DSD128", or empty.
    pub quality: String,
    pub duration_ms: Option<u64>,
}

/// The queue in play order, with titles and covers from the library.
#[uniffi::export]
pub fn shell_queue_songs() -> Result<Vec<ShellSong>, GeckoError> {
    let core = Core::get()?;
    let queue: Vec<gecko_core::TrackRef> = core.player().queue().to_vec();
    Ok(queue
        .into_iter()
        .map(|t| match core.library_row(&t) {
            Some(r) => ShellSong {
                id: t.id.clone(),
                quality: r.quality(),
                title: r.title,
                artist: r.artist,
                album: r.album,
                artwork: r.artwork,
                duration_ms: t.duration_ms.or(r.duration_ms),
            },
            None => ShellSong {
                title: t.fallback_title().to_string(),
                id: t.id,
                artist: None,
                album: None,
                artwork: None,
                quality: String::new(),
                duration_ms: t.duration_ms,
            },
        })
        .collect())
}

/// Folder holding cover images.
#[uniffi::export]
pub fn shell_artwork_dir() -> Result<String, GeckoError> {
    Ok(Core::get()?.artwork_dir().to_string_lossy().into_owned())
}

#[uniffi::export]
pub fn shell_set_shuffle(on: bool) -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| {
        p.set_shuffle(on);
        Ok(())
    })?)
}

/// "off", "one" or "all"; anything else fails.
#[uniffi::export]
pub fn shell_set_repeat(mode: &str) -> Result<(), GeckoError> {
    let mode: gecko_core::RepeatMode = mode.parse()?;
    Ok(Core::get()?.command(|p| {
        p.set_repeat(mode);
        Ok(())
    })?)
}

/// Bring back the last run's queue, paused, if nothing is queued now.
#[uniffi::export]
pub fn shell_restore_session() -> Result<bool, GeckoError> {
    Ok(Core::get()?.restore_session())
}

/// How the shell wants the next stream routed.
#[derive(uniffi::Record)]
#[non_exhaustive]
pub struct ShellRoute {
    pub route: String,
    pub bit_perfect: bool,
    pub reason: Option<String>,
    /// "float", "i16", "i24" or "i32".
    pub format: String,
    /// The output device and what it supports, for the output panel.
    pub device: String,
}

/// Implemented in Kotlin: picks the output route and the device format
/// (mixer attributes on Android 14+: bit-perfect or hi-res) right before
/// each stream opens.
#[uniffi::export(with_foreign)]
pub trait RouteProvider: Send + Sync {
    /// `integer` is true for integer PCM sources (WAV, FLAC, ALAC...), whose
    /// samples reach a 32-bit integer device exactly; false for float and
    /// lossy sources.
    fn prepare(
        &self,
        sample_rate: u32,
        channels: u16,
        bits_per_sample: u16,
        integer: bool,
    ) -> ShellRoute;
}

struct PolicyAdapter(Arc<dyn RouteProvider>);

impl gecko_audio::RoutePolicy for PolicyAdapter {
    fn prepare(&self, spec: gecko_audio::StreamSpec) -> gecko_audio::RouteDecision {
        let r = self.0.prepare(
            spec.sample_rate,
            spec.channels,
            spec.bits_per_sample,
            spec.kind == gecko_audio::SampleKind::Int,
        );
        let mut d = gecko_audio::RouteDecision::new(
            r.route,
            gecko_audio::SampleFormat::from_shell(&r.format),
            r.device,
        );
        d.bit_perfect = r.bit_perfect;
        d.reason = r.reason;
        d
    }
}

#[uniffi::export]
pub fn shell_set_route_provider(provider: Arc<dyn RouteProvider>) -> Result<(), GeckoError> {
    Core::get()?.set_route_policy(Some(Arc::new(PolicyAdapter(provider))));
    Ok(())
}

/// The output device changed: reopen the stream so the route is decided again.
#[uniffi::export]
pub fn shell_reroute() -> Result<(), GeckoError> {
    Ok(Core::get()?.reroute()?)
}

/// Pause, for audio focus loss, headphones unplugged, calls.
#[uniffi::export]
pub fn shell_pause() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| match p.state() {
        gecko_core::PlaybackState::Playing | gecko_core::PlaybackState::Loading => p.pause(),
        _ => Ok(()),
    })?)
}

/// Resume after a transient focus loss.
#[uniffi::export]
pub fn shell_play() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| match p.state() {
        gecko_core::PlaybackState::Paused => p.play(),
        _ => Ok(()),
    })?)
}

#[uniffi::export]
pub fn shell_listen(listener: Arc<dyn CoreListener>) -> Result<(), GeckoError> {
    let sub = Core::get()?.subscribe();
    std::thread::Builder::new()
        .name("gecko-events-kotlin".into())
        .spawn(move || {
            while let Some(event) = sub.recv() {
                listener.on_event(serde_json::to_string(&event).unwrap_or_default());
            }
        })
        .map_err(GeckoError::failed)?;
    Ok(())
}

/// Android code from a verified package, installed read-only.
#[derive(uniffi::Record)]
#[non_exhaustive]
pub struct AndroidCodeInfo {
    pub id: String,
    pub version: String,
    pub dex_paths: Vec<String>,
    pub entry: String,
}

/// Verify a package's signature against the core's trusted keys and
/// install its dex files read-only. Kotlin then loads them with
/// `PackageClassLoader`.
#[uniffi::export]
pub fn shell_install_android_code(package_dir: &str) -> Result<AndroidCodeInfo, GeckoError> {
    let code = Core::get()?
        .packages()
        .install_android(std::path::Path::new(package_dir))
        .map_err(anyhow::Error::from)?;
    Ok(AndroidCodeInfo {
        id: code.id,
        version: code.version,
        dex_paths: code
            .dex_paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        entry: code.entry,
    })
}

/// Mark the start of a call into package code, so a process death inside it
/// is blamed on the package at the next start.
#[uniffi::export]
pub fn shell_package_call_begin(id: &str) -> Result<(), GeckoError> {
    Ok(Core::get()?.packages().crash_guard()?.begin_call(id)?)
}

/// The call returned (`ok = true`) or threw. Returns whether the package is
/// now disabled (two crashes in a row).
#[uniffi::export]
pub fn shell_package_call_end(id: &str, ok: bool) -> Result<bool, GeckoError> {
    Ok(Core::get()?.packages().crash_guard()?.end_call(id, ok)?)
}

/// Re-enable a package the crash guard turned off.
#[uniffi::export]
pub fn shell_package_reenable(id: &str) -> Result<(), GeckoError> {
    Ok(Core::get()?.packages().crash_guard()?.reenable(id)?)
}

/// Ids of the packages the app registered (kept across restarts), so a
/// headless start can hand over their secrets.
#[uniffi::export]
pub fn shell_registered_packages() -> Result<Vec<String>, GeckoError> {
    Ok(Core::get()?.packages().registered())
}

/// Package `id`'s secrets from the keystore, as a JSON object, for this
/// run (a headless start has no Flutter side to send them).
#[uniffi::export]
pub fn shell_package_secrets(id: &str, secrets_json: &str) -> Result<(), GeckoError> {
    let secrets: serde_json::Map<String, serde_json::Value> = serde_json::from_str(secrets_json)
        .map_err(|e| GeckoError::BadInput {
            reason: e.to_string(),
        })?;
    Core::get()?.packages().set_secrets(id, secrets);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests share the process-wide core; opening it from two threads at
    /// once races on the database file.
    fn start_test_core() -> ShellStatus {
        static START: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = START.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("gecko-bridge-test-{}", std::process::id()));
        shell_start_core(dir.to_string_lossy().into(), "kotlin-headless".into()).unwrap()
    }

    #[test]
    fn kotlin_and_dart_share_one_core() {
        let k = start_test_core();
        assert_eq!(k.started_by, "kotlin-headless");
        let dir = std::env::temp_dir().join(format!("gecko-bridge-test-{}", std::process::id()));
        let d = crate::api::core::start_core(dir.to_string_lossy().into(), "").unwrap();
        assert_eq!(d.started_by, "kotlin-headless");
        assert_eq!(shell_ping(), crate::api::core::ping());
    }

    /// What the shell read back that the last event of its kind disagrees with.
    fn disagreements(
        last: &std::collections::HashMap<String, serde_json::Value>,
        s: &ShellStatus,
        songs: &[ShellSong],
    ) -> Vec<&'static str> {
        let mut wrong = Vec::new();
        if u32::try_from(songs.len()).ok() != Some(s.queue_len) {
            wrong.push("queue length");
        }
        if last
            .get("state")
            .is_some_and(|e| e["state"] != s.state.as_str())
        {
            wrong.push("state");
        }
        if let Some(e) = last.get("track-changed") {
            if e["index"].as_u64().and_then(|i| u32::try_from(i).ok()) != s.index {
                wrong.push("index");
            }
            if e["track_id"].as_str() != s.track_id.as_deref() {
                wrong.push("track");
            }
            if let Some(i) = s.index {
                if songs.get(i as usize).map(|x| x.id.as_str()) != s.track_id.as_deref() {
                    wrong.push("song");
                }
            }
        }
        if last
            .get("queue-changed")
            .is_some_and(|e| e["len"].as_u64() != Some(u64::from(s.queue_len)))
        {
            wrong.push("queue event");
        }
        if let Some(e) = last.get("modes-changed") {
            if e["shuffle"].as_bool() != Some(s.shuffle) {
                wrong.push("shuffle");
            }
            if e["repeat"] != s.repeat.as_str() {
                wrong.push("repeat");
            }
        }
        wrong
    }

    /// Shell contract (P4.3): after any command, the last event of each kind
    /// the shell received agrees with what the shell reads back, so the
    /// media session never shows a stale state for more than one event.
    #[test]
    fn shell_reflects_core_state_within_one_event() {
        use std::sync::mpsc;
        use std::time::Duration;

        struct Tap(std::sync::Mutex<mpsc::Sender<String>>);
        impl CoreListener for Tap {
            fn on_event(&self, json: String) {
                let _ = self.0.lock().unwrap().send(json);
            }
        }

        start_test_core();
        let (tx, rx) = mpsc::channel();
        shell_listen(Arc::new(Tap(std::sync::Mutex::new(tx)))).unwrap();

        // Events a loaded machine delivers late are waited for: the check
        // passes as soon as the last event of each kind agrees, and fails
        // only if they still disagree after a few seconds.
        let check = |what: &str| {
            let mut last: std::collections::HashMap<String, serde_json::Value> =
                std::collections::HashMap::default();
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                while let Ok(json) = rx.recv_timeout(Duration::from_millis(150)) {
                    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
                    last.insert(v["type"].as_str().unwrap().to_string(), v);
                }
                let s = shell_status_now().unwrap();
                let songs = shell_queue_songs().unwrap();
                let wrong = disagreements(&last, &s, &songs);
                if wrong.is_empty() {
                    return s;
                }
                assert!(std::time::Instant::now() < deadline, "{what}: {wrong:?}");
            }
        };

        let core = Core::get().unwrap();
        let tracks = (0..5)
            .map(|i| gecko_core::TrackRef::new(format!("contract-{i}"), Some(120_000)))
            .collect();
        core.command(|p| p.set_queue(tracks, 1)).unwrap();
        let s = check("set queue");
        assert_eq!(s.state, "playing");
        assert_eq!(s.index, Some(1));

        shell_pause().unwrap();
        assert_eq!(check("pause").state, "paused");
        shell_play().unwrap();
        assert_eq!(check("play").state, "playing");
        shell_next().unwrap();
        assert_eq!(check("next").index, Some(2));
        shell_play_index(4).unwrap();
        assert_eq!(check("play index").index, Some(4));
        shell_set_shuffle(true).unwrap();
        let s = check("shuffle on");
        assert!(s.shuffle);
        assert_eq!(s.track_id.as_deref(), Some("contract-4"));
        shell_set_repeat("one").unwrap();
        assert_eq!(check("repeat one").repeat, "one");
        shell_set_shuffle(false).unwrap();
        let s = check("shuffle off");
        assert_eq!(s.index, Some(4));
        shell_seek(30_000).unwrap();
        assert!(check("seek").position_ms >= 30_000);
        shell_previous().unwrap();
        check("previous");
        shell_set_repeat("off").unwrap();
        check("repeat off");
    }
}
