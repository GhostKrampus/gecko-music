//! Dart API (`flutter_rust_bridge`). Keep this file small and boring: every
//! function maps to one core call. Regenerate bindings after changing it:
//! `cd app && flutter_rust_bridge_codegen generate`.

use crate::api::error::BridgeError;
use flutter_rust_bridge::frb;
use gecko_core::player::Player;
use gecko_core::{Core, CoreConfig, RepeatMode, TrackRef};

use crate::frb_generated::StreamSink;

/// Mirror of `gecko_core::CoreStatus` for Dart.
#[non_exhaustive]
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

fn status_of(core: &Core) -> Result<CoreStatus, BridgeError> {
    let s = core.status()?;
    Ok(CoreStatus {
        version: s.version,
        started_by: s.started_by,
        library_schema: s.library_schema,
        track_count: s.track_count,
        state: s.state.as_str().to_string(),
        queue_len: u32::try_from(s.queue_len).unwrap_or(u32::MAX),
        index: s.index.and_then(|i| u32::try_from(i).ok()),
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
        shuffle: s.shuffle,
        repeat: s.repeat.as_str().to_string(),
    })
}

#[frb(init)]
pub fn init_app() {
    flutter_rust_bridge::setup_default_user_utils();
}

/// Start the core, or attach to the one Kotlin already started, and set
/// the keys packages must be signed by (`trusted_keys`: hex, comma
/// separated). The core keeps them, so a later headless start trusts the
/// same keys.
pub fn start_core(data_dir: String, trusted_keys: &str) -> Result<CoreStatus, BridgeError> {
    let core = Core::start(CoreConfig::new(data_dir, "flutter"))?;
    core.packages()
        .set_trusted_keys(gko_loader::parse_trusted_keys(trusted_keys)?)?;
    status_of(&core)
}

pub fn core_status() -> Result<CoreStatus, BridgeError> {
    status_of(&*Core::get()?)
}

#[frb(sync)]
pub fn ping() -> String {
    format!("gecko-core {}", gecko_core::CORE_VERSION)
}

/// Write the gapless test album (three 8 s tracks of one continuous tone)
/// into app storage and play it. A click between tracks means a gap.
pub fn play_test_album() -> Result<(), BridgeError> {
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
pub fn play_uri(uri: String) -> Result<(), BridgeError> {
    let track = TrackRef::new(uri.clone(), None).with_uri(uri);
    Ok(Core::get()?.command(|p| p.set_queue(vec![track], 0))?)
}

pub fn toggle() -> Result<(), BridgeError> {
    Ok(Core::get()?.command(Player::toggle)?)
}

pub fn next() -> Result<(), BridgeError> {
    Ok(Core::get()?.command(Player::skip_next)?)
}

pub fn previous() -> Result<(), BridgeError> {
    Ok(Core::get()?.command(Player::skip_previous)?)
}

pub fn seek(position_ms: u64) -> Result<(), BridgeError> {
    Ok(Core::get()?.command(|p| p.seek(position_ms))?)
}

/// Play a 1 kHz test tone at `sample_rate` and `bits` (16, 24 or 32-bit
/// integer): a hi-res output should switch to exactly that format. Tones
/// above 192 kHz last 5 s (a 32-bit 768 kHz file is 6 MB a second).
pub fn play_test_tone(sample_rate: u32, bits: u16) -> Result<(), BridgeError> {
    if !matches!(bits, 16 | 24 | 32) {
        return Err(BridgeError::bad_input("bits must be 16, 24 or 32"));
    }
    if !(8_000..=1_536_000).contains(&sample_rate) {
        return Err(BridgeError::bad_input(
            "sample rate must be 8 kHz to 1536 kHz",
        ));
    }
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
#[non_exhaustive]
pub struct OutputInfo {
    pub backend: String,
    pub route: String,
    pub bit_perfect: bool,
    pub reason: Option<String>,
    pub format: String,
    pub device: String,
    pub source_rate: u32,
    pub source_bits: u32,
    /// "DSD64 as `DoP`", "DSD128 converted to PCM", or empty for PCM sources.
    pub dsd: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub burst_frames: Option<u32>,
    pub underruns: u64,
    pub buffered_ms: u64,
}

pub fn output_info() -> Result<OutputInfo, BridgeError> {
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
/// paused and for DSD sent as `DoP`.
#[non_exhaustive]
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
pub fn audio_levels() -> Result<AudioLevels, BridgeError> {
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

/// How DSD files play: "auto" (native DSD via `DoP` when the route is
/// bit-perfect, else PCM), "dop" (always) or "pcm" (always convert).
/// Anything else fails.
pub fn set_dsd_mode(mode: &str) -> Result<(), BridgeError> {
    Core::get()?.set_dsd_mode(mode.parse()?);
    Ok(())
}

/// Every core event, as JSON, for as long as Dart listens.
pub fn core_events(sink: StreamSink<String>) -> Result<(), BridgeError> {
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

pub fn set_shuffle(enabled: bool) -> Result<(), BridgeError> {
    Ok(Core::get()?.command(|p| {
        p.set_shuffle(enabled);
        Ok(())
    })?)
}

/// `mode` is "off", "one" or "all".
pub fn set_repeat(mode: &str) -> Result<(), BridgeError> {
    let mode: RepeatMode = mode.parse()?;
    Ok(Core::get()?.command(|p| {
        p.set_repeat(mode);
        Ok(())
    })?)
}

/// Jump to an entry of the queue (play order).
pub fn play_index(index: u32) -> Result<(), BridgeError> {
    Ok(Core::get()?.command(|p| p.play_index(index as usize))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::error::ErrorKind;

    #[test]
    fn status_and_settings_through_the_dart_api() {
        crate::testing::start_core();
        let status = core_status().unwrap();
        assert_eq!(status.started_by, "kotlin-headless");
        assert!(!ping().is_empty());
        assert!(output_info().is_ok());
        let levels = audio_levels().unwrap();
        assert!(levels.peak_left >= 0.0);
        set_dsd_mode("pcm").unwrap();
        set_dsd_mode("auto").unwrap();
        assert_eq!(set_dsd_mode("loud").unwrap_err().kind, ErrorKind::BadInput);
        assert_eq!(
            set_repeat("sideways").unwrap_err().kind,
            ErrorKind::BadInput
        );
    }
}
