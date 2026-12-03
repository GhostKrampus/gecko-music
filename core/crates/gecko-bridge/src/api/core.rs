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
    pub duration_ms: Option<u64>,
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
        duration_ms: s.duration_ms,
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

/// Debug helper: queue `n` simulated (silent) test tracks of 30 s each.
pub fn queue_test_tracks(n: u32) -> anyhow::Result<()> {
    let tracks = (0..n.max(1))
        .map(|i| TrackRef::new(format!("test:{i}"), Some(30_000)))
        .collect();
    Ok(Core::get()?.command(|p| p.set_queue(tracks, 0))?)
}

/// Write the gapless test album (three 8 s tracks of one continuous tone)
/// into app storage and play it. A click between tracks means a gap.
pub fn play_test_album() -> anyhow::Result<()> {
    let core = Core::get()?;
    let files = gecko_audio::testalbum::write_test_album(&core.data_dir().join("test-album"), 8)?;
    let tracks = files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            TrackRef::new(format!("test-album:{}", i + 1), None).with_uri(f.to_string_lossy())
        })
        .collect();
    Ok(core.command(|p| p.set_queue(tracks, 0))?)
}

/// Play one URI: a file path, `file://` or `http(s)://` URL.
pub fn play_uri(uri: String) -> anyhow::Result<()> {
    let track = TrackRef::new(uri.clone(), None).with_uri(uri);
    Ok(Core::get()?.command(|p| p.set_queue(vec![track], 0))?)
}

pub fn toggle() -> anyhow::Result<()> {
    Ok(Core::get()?.command(|p| p.toggle())?)
}

pub fn next() -> anyhow::Result<()> {
    Ok(Core::get()?.command(|p| p.next())?)
}

pub fn previous() -> anyhow::Result<()> {
    Ok(Core::get()?.command(|p| p.previous())?)
}

pub fn seek(position_ms: u64) -> anyhow::Result<()> {
    Ok(Core::get()?.command(|p| p.seek(position_ms))?)
}

/// Clock for simulated test tracks; real tracks follow the audio output.
pub fn tick(elapsed_ms: u64) -> anyhow::Result<()> {
    Ok(Core::get()?.command(|p| {
        p.tick(elapsed_ms);
        Ok(())
    })?)
}

/// Play a 1 kHz test tone at `sample_rate` and `bits` (16, 24 or 32-bit
/// integer): a hi-res output should switch to exactly that format. Tones
/// above 192 kHz last 5 s (a 32-bit 768 kHz file is 6 MB a second).
pub fn play_test_tone(sample_rate: u32, bits: u16) -> anyhow::Result<()> {
    anyhow::ensure!(matches!(bits, 16 | 24 | 32), "bits must be 16, 24 or 32");
    anyhow::ensure!(
        (8_000..=1_536_000).contains(&sample_rate),
        "sample rate must be 8 kHz to 1536 kHz"
    );
    let core = Core::get()?;
    let seconds = if sample_rate > 192_000 { 5 } else { 10 };
    let dir = core.data_dir().join("test-tones");
    // Keep only the tone being played; high-rate files are large.
    let _ = std::fs::remove_dir_all(&dir);
    let path = gecko_audio::testalbum::write_tone(&dir, sample_rate, bits, seconds)?;
    let id = format!("test:tone-{}k-{bits}", sample_rate / 1000);
    let track = TrackRef::new(id, None).with_uri(path.to_string_lossy());
    Ok(core.command(|p| p.set_queue(vec![track], 0))?)
}

/// What the audio output is doing.
pub struct OutputInfo {
    pub backend: String,
    pub route: String,
    pub bit_perfect: bool,
    pub reason: Option<String>,
    pub format: String,
    pub device: String,
    pub source_rate: u32,
    pub source_bits: u32,
    /// "DSD64 as DoP", "DSD128 converted to PCM", or empty for PCM sources.
    pub dsd: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub burst_frames: Option<u32>,
    pub underruns: u64,
    pub buffered_ms: u64,
}

pub fn output_info() -> anyhow::Result<OutputInfo> {
    let s = Core::get()?.output_status();
    Ok(OutputInfo {
        backend: s.backend,
        route: s.route,
        bit_perfect: s.bit_perfect,
        reason: s.reason,
        format: s.format,
        device: s.device,
        source_rate: s.source_rate,
        source_bits: u32::from(s.source_bits),
        dsd: s.dsd,
        sample_rate: s.sample_rate,
        channels: u32::from(s.channels),
        burst_frames: s.burst_frames,
        underruns: s.underruns,
        buffered_ms: s.buffered_ms,
    })
}

/// Live levels of what is audible, linear 0..1 full scale. Zero while
/// paused and for DSD sent as DoP.
pub struct AudioLevels {
    pub peak_left: f32,
    pub peak_right: f32,
    pub rms_left: f32,
    pub rms_right: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    /// Changes on every new reading.
    pub seq: u64,
}

#[frb(sync)]
pub fn audio_levels() -> anyhow::Result<AudioLevels> {
    let l = Core::get()?.levels();
    Ok(AudioLevels {
        peak_left: l.peak[0],
        peak_right: l.peak[1],
        rms_left: l.rms[0],
        rms_right: l.rms[1],
        bass: l.bands[0],
        mid: l.bands[1],
        treble: l.bands[2],
        seq: l.seq,
    })
}

/// How DSD files play: "auto" (native DSD via DoP when the route is
/// bit-perfect, else PCM), "dop" (always) or "pcm" (always convert).
pub fn set_dsd_mode(mode: String) -> anyhow::Result<()> {
    Core::get()?.set_dsd_mode(&mode);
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
    Ok(Core::get()?.command(|p| {
        p.set_shuffle(enabled);
        Ok(())
    })?)
}

/// `mode` is "off", "one" or "all".
pub fn set_repeat(mode: String) -> anyhow::Result<()> {
    let mode = match mode.as_str() {
        "off" => RepeatMode::Off,
        "one" => RepeatMode::One,
        "all" => RepeatMode::All,
        other => anyhow::bail!("unknown repeat mode {other:?}"),
    };
    Ok(Core::get()?.command(|p| {
        p.set_repeat(mode);
        Ok(())
    })?)
}

/// Jump to an entry of the queue (play order).
pub fn play_index(index: u32) -> anyhow::Result<()> {
    Ok(Core::get()?.command(|p| p.play_index(index as usize))?)
}
