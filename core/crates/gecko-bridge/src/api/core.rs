//! Dart API (flutter_rust_bridge). Keep this file small and boring: every
//! function maps to one core call. Regenerate bindings after changing it:
//! `cd app && flutter_rust_bridge_codegen generate`.

use flutter_rust_bridge::frb;
use gecko_core::{Core, CoreConfig, RepeatMode, TrackRef};

use crate::frb_generated::StreamSink;

/// Mirror of `gecko_core::CoreStatus` for Dart.
pub struct CoreStatus {
    pub version: String,
    pub started_by: String,
    pub library_schema: u32,
    pub track_count: u64,
    pub state: String,
    pub queue_len: u32,
    /// Index of the current track in play order, if any.
    pub index: Option<u32>,
    pub position_ms: u64,
    pub shuffle: bool,
    /// "off", "one" or "all".
    pub repeat: String,
}

fn status_of(core: &Core) -> anyhow::Result<CoreStatus> {
    let s = core.status()?;
    Ok(CoreStatus {
        version: s.version,
        started_by: s.started_by,
        library_schema: s.library_schema,
        track_count: s.track_count,
        state: serde_json::to_value(s.state)?
            .as_str()
            .unwrap_or("unknown")
            .to_string(),
        queue_len: s.queue_len as u32,
        index: s.index.map(|i| i as u32),
        position_ms: s.position_ms,
        shuffle: s.shuffle,
        repeat: serde_json::to_value(s.repeat)?
            .as_str()
            .unwrap_or("off")
            .to_string(),
    })
}

#[frb(init)]
pub fn init_app() {
    flutter_rust_bridge::setup_default_user_utils();
}

/// Start the core, or attach to the one Kotlin already started.
pub fn start_core(data_dir: String) -> anyhow::Result<CoreStatus> {
    let core = Core::start(CoreConfig {
        data_dir: data_dir.into(),
        started_by: "flutter".into(),
    })?;
    status_of(&core)
}

pub fn core_status() -> anyhow::Result<CoreStatus> {
    status_of(&*Core::get()?)
}

#[frb(sync)]
pub fn ping() -> String {
    format!("gecko-core {}", gecko_core::CORE_VERSION)
}

/// Debug helper: queue `n` silent test tracks of 30 s each.
pub fn queue_test_tracks(n: u32) -> anyhow::Result<()> {
    let core = Core::get()?;
    let tracks = (0..n.max(1))
        .map(|i| TrackRef::new(format!("test:{i}"), Some(30_000)))
        .collect();
    let mut p = core.player();
    p.set_queue(tracks, 0)?;
    p.on_ready()?;
    Ok(())
}

pub fn toggle() -> anyhow::Result<()> {
    Ok(Core::get()?.player().toggle()?)
}

pub fn next() -> anyhow::Result<()> {
    let core = Core::get()?;
    let mut p = core.player();
    p.next()?;
    if p.state() == gecko_core::PlaybackState::Loading {
        p.on_ready()?;
    }
    Ok(())
}

pub fn previous() -> anyhow::Result<()> {
    let core = Core::get()?;
    let mut p = core.player();
    p.previous()?;
    if p.state() == gecko_core::PlaybackState::Loading {
        p.on_ready()?;
    }
    Ok(())
}

pub fn seek(position_ms: u64) -> anyhow::Result<()> {
    Ok(Core::get()?.player().seek(position_ms)?)
}

/// Debug clock until the phase 1 output clock exists.
pub fn tick(elapsed_ms: u64) -> anyhow::Result<()> {
    let core = Core::get()?;
    let mut p = core.player();
    p.tick(elapsed_ms);
    if p.state() == gecko_core::PlaybackState::Loading {
        p.on_ready()?;
    }
    Ok(())
}

/// Every core event, as JSON, for as long as Dart listens.
pub fn core_events(sink: StreamSink<String>) -> anyhow::Result<()> {
    let sub = Core::get()?.subscribe();
    std::thread::Builder::new()
        .name("gecko-events-dart".into())
        .spawn(move || {
            while let Some(event) = sub.recv() {
                let json = serde_json::to_string(&event).unwrap_or_default();
                if sink.add(json).is_err() {
                    break; // Dart stopped listening.
                }
            }
        })?;
    Ok(())
}

/// Phase 0 spike: load a signed native package from app-private storage.
pub fn native_spike(
    package_dir: String,
    official_key_hex: String,
    method: String,
    input_json: String,
) -> anyhow::Result<String> {
    crate::spike::load_and_call(&package_dir, &official_key_hex, &method, &input_json)
}

pub fn set_shuffle(enabled: bool) -> anyhow::Result<()> {
    Core::get()?.player().set_shuffle(enabled);
    Ok(())
}

/// `mode` is "off", "one" or "all".
pub fn set_repeat(mode: String) -> anyhow::Result<()> {
    let mode = match mode.as_str() {
        "off" => RepeatMode::Off,
        "one" => RepeatMode::One,
        "all" => RepeatMode::All,
        other => anyhow::bail!("unknown repeat mode {other:?}"),
    };
    Core::get()?.player().set_repeat(mode);
    Ok(())
}
