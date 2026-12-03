//! Engine tests. The global allocator aborts on any allocation inside
//! `assert_no_alloc`, which wraps every render call in debug builds, so these
//! tests also prove the render thread never allocates.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use assert_no_alloc::AllocDisabler;
use gecko_audio::render::Renderer;
use gecko_audio::{
    AudioEngine, Decoder, EngineEvent, NullOutput, Output, OutputInfo, RouteDecision, RoutePolicy,
    SampleFormat, SampleKind, StreamSpec,
};
use parking_lot::Mutex;

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

/// Plays fast and records every sample the device would have played.
struct CaptureOutput {
    captured: Arc<Mutex<Vec<u32>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl CaptureOutput {
    fn new() -> (Self, Arc<Mutex<Vec<u32>>>) {
        let captured = Arc::new(Mutex::new(Vec::new()));
        (
            CaptureOutput {
                captured: captured.clone(),
                stop: Arc::new(AtomicBool::new(false)),
                thread: None,
            },
            captured,
        )
    }
}

impl Output for CaptureOutput {
    fn open(
        &mut self,
        spec: StreamSpec,
        format: SampleFormat,
        mut r: Renderer,
    ) -> anyhow::Result<OutputInfo> {
        self.close();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        let captured = self.captured.clone();
        let mut buf = vec![0u32; 512 * spec.channels as usize];
        self.thread = Some(std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                r.render(&mut buf);
                captured.lock().extend_from_slice(&buf);
                std::thread::sleep(Duration::from_micros(300));
            }
        }));
        Ok(OutputInfo {
            backend: "capture",
            sample_rate: spec.sample_rate,
            channels: spec.channels,
            burst_frames: Some(512),
            format,
        })
    }
    fn close(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn collect_until(engine: &AudioEngine, done: impl Fn(&EngineEvent) -> bool) -> Vec<EngineEvent> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut out = Vec::new();
    while Instant::now() < deadline {
        if let Ok(e) = engine.events().recv_timeout(Duration::from_millis(100)) {
            let stop = done(&e);
            out.push(e);
            if stop {
                return out;
            }
        }
    }
    panic!("timed out; events so far: {out:?}");
}

fn decode_all(path: &std::path::Path) -> Vec<u32> {
    let mut d = Decoder::open(path.to_str().unwrap()).unwrap();
    let mut out = Vec::new();
    while d.next_chunk(&mut out).unwrap() {}
    out
}

fn started(events: &[EngineEvent]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::Started { token } => Some(*token),
            _ => None,
        })
        .collect()
}

fn progress_frames(events: &[EngineEvent]) -> u64 {
    events
        .iter()
        .map(|e| match e {
            EngineEvent::Progress { frames, .. } => *frames,
            _ => 0,
        })
        .sum()
}

#[test]
fn gapless_album_is_sample_exact() {
    let dir = tempfile::tempdir().unwrap();
    let files = gecko_audio::testalbum::write_test_album(dir.path(), 1).unwrap();
    let (out, captured) = CaptureOutput::new();
    let engine = AudioEngine::new(Box::new(out));
    engine.load(1, files[0].to_str().unwrap(), 0);
    engine.preload(2, Some(files[1].to_str().unwrap().into()));

    // The core preloads the next track as soon as the previous one is
    // decoding (Loaded), long before it is audible.
    let mut events = collect_until(&engine, |e| {
        matches!(e, EngineEvent::Loaded { token: 2, .. })
    });
    engine.preload(3, Some(files[2].to_str().unwrap().into()));
    events.extend(collect_until(&engine, |e| {
        matches!(e, EngineEvent::Finished { .. })
    }));

    assert_eq!(started(&events), vec![1, 2, 3]);
    assert_eq!(progress_frames(&events), 3 * 44_100);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::Underrun { .. })),
        "{events:?}"
    );

    // What the device got is exactly the three files back to back.
    let expected: Vec<u32> = files.iter().flat_map(|f| decode_all(f)).collect();
    let got = captured.lock().clone();
    let first = got.iter().position(|&s| s != 0).unwrap();
    let start = first - first % 2;
    // The tone starts at phase 0, so the first frame is silent in the file too.
    let got = &got[start.saturating_sub(2)..];
    let got = &got[..expected.len()];
    let offset = if got[..2] == [0, 0] && expected[..2] == [0, 0] {
        0
    } else {
        2
    };
    assert_eq!(&got[offset..], &expected[..expected.len() - offset]);
}

#[test]
fn load_replaces_and_reports_new_track() {
    let dir = tempfile::tempdir().unwrap();
    let files = gecko_audio::testalbum::write_test_album(dir.path(), 2).unwrap();
    let engine = AudioEngine::new(Box::new(NullOutput::with_speed(8.0)));
    engine.load(1, files[0].to_str().unwrap(), 0);
    collect_until(&engine, |e| matches!(e, EngineEvent::Started { token: 1 }));
    // Seek is a load at a position: 1.5 s into a 2 s track.
    engine.load(5, files[0].to_str().unwrap(), 1_500);
    let events = collect_until(&engine, |e| matches!(e, EngineEvent::Finished { .. }));
    assert_eq!(started(&events), vec![5], "{events:?}");
    // Progress already queued for track 1 comes before Started{5}.
    let from = events
        .iter()
        .position(|e| matches!(e, EngineEvent::Started { token: 5 }))
        .unwrap();
    let after: u64 = progress_frames(&events[from..]);
    assert!(
        (22_000..=22_100).contains(&after),
        "played {after} frames after the seek"
    );
}

#[test]
fn format_change_reopens_output() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    gecko_audio::testalbum::write_sine_wav(&a, 44_100, 2, 22_050, 0, 440.0).unwrap();
    gecko_audio::testalbum::write_sine_wav(&b, 48_000, 2, 24_000, 0, 440.0).unwrap();
    let engine = AudioEngine::new(Box::new(NullOutput::with_speed(8.0)));
    engine.load(1, a.to_str().unwrap(), 0);
    engine.preload(2, Some(b.to_str().unwrap().into()));
    let events = collect_until(&engine, |e| matches!(e, EngineEvent::Finished { .. }));
    assert_eq!(started(&events), vec![1, 2]);
    assert_eq!(engine.status().sample_rate, 48_000);
}

#[test]
fn pause_stops_the_clock() {
    let dir = tempfile::tempdir().unwrap();
    let files = gecko_audio::testalbum::write_test_album(dir.path(), 5).unwrap();
    let engine = AudioEngine::new(Box::new(NullOutput::realtime()));
    engine.load(1, files[0].to_str().unwrap(), 0);
    collect_until(&engine, |e| matches!(e, EngineEvent::Started { .. }));
    engine.pause();
    std::thread::sleep(Duration::from_millis(100));
    while engine.events().try_recv().is_ok() {}
    std::thread::sleep(Duration::from_millis(300));
    let progressed: u64 = engine
        .events()
        .try_iter()
        .map(|e| match e {
            EngineEvent::Progress { frames, .. } => frames,
            _ => 0,
        })
        .sum();
    assert_eq!(progressed, 0);
    assert_eq!(engine.status().backend, "null");
}

#[test]
fn missing_file_reports_error() {
    let engine = AudioEngine::new(Box::new(NullOutput::with_speed(8.0)));
    engine.load(9, "/nonexistent/song.flac", 0);
    let events = collect_until(&engine, |e| matches!(e, EngineEvent::Error { .. }));
    assert!(matches!(
        events.last(),
        Some(EngineEvent::Error { token: 9, .. })
    ));
}

struct UsbPolicy;

impl RoutePolicy for UsbPolicy {
    fn prepare(&self, spec: StreamSpec) -> RouteDecision {
        RouteDecision {
            route: "usb".into(),
            bit_perfect: spec.sample_rate == 44_100,
            reason: (spec.sample_rate != 44_100).then(|| "no mode at this rate".into()),
            format: SampleFormat::I16,
            device: "Test DAC".into(),
        }
    }
}

#[test]
fn route_policy_reaches_the_status() {
    let dir = tempfile::tempdir().unwrap();
    let files = gecko_audio::testalbum::write_test_album(dir.path(), 1).unwrap();
    let engine = AudioEngine::new(Box::new(NullOutput::with_speed(8.0)));
    engine.set_route_policy(Some(std::sync::Arc::new(UsbPolicy)));
    engine.load(1, files[0].to_str().unwrap(), 0);
    collect_until(&engine, |e| matches!(e, EngineEvent::Started { .. }));
    let s = engine.status();
    assert_eq!(
        (s.route.as_str(), s.bit_perfect, s.format.as_str()),
        ("usb", true, "16-bit")
    );
    assert_eq!((s.source_rate, s.source_bits), (44_100, 16));
    assert_eq!(s.device, "Test DAC");

    let hires = gecko_audio::testalbum::write_hires_tone(dir.path()).unwrap();
    engine.load(2, hires.to_str().unwrap(), 0);
    collect_until(&engine, |e| matches!(e, EngineEvent::Started { token: 2 }));
    let s = engine.status();
    assert!(!s.bit_perfect);
    assert_eq!(s.reason.as_deref(), Some("no mode at this rate"));
    assert_eq!(s.sample_rate, 96_000);
}

#[test]
fn i16_round_trip_is_exact() {
    for v in [i16::MIN, -12345, -1, 0, 1, 777, i16::MAX] {
        let f = f32::from(v) / 32768.0;
        assert_eq!(gecko_audio::output::f32_to_i16(f), v);
    }
}

#[test]
fn hires_tone_is_24_bit_96k_and_encodes_exactly() {
    use gecko_audio::output::encode_samples;
    let dir = tempfile::tempdir().unwrap();
    let path = gecko_audio::testalbum::write_hires_tone(dir.path()).unwrap();
    let raw = std::fs::read(&path).unwrap();
    let mut d = Decoder::open(path.to_str().unwrap()).unwrap();
    assert_eq!(
        (
            d.spec().sample_rate,
            d.spec().bits_per_sample,
            d.spec().kind
        ),
        (96_000, 24, SampleKind::Int)
    );
    let mut samples = Vec::new();
    d.next_chunk(&mut samples).unwrap();
    // Re-encode as 24-bit packed: identical to the file's own bytes.
    let mut out = vec![0u8; samples.len() * 3];
    encode_samples(SampleFormat::I24, SampleKind::Int, &samples, &mut out);
    assert_eq!(&out[..], &raw[44..44 + out.len()]);
    // 32-bit output carries the same 24 bits, shifted up.
    let mut out32 = vec![0u8; samples.len() * 4];
    encode_samples(SampleFormat::I32, SampleKind::Int, &samples, &mut out32);
    for (i, b) in out32.chunks_exact(4).take(1000).enumerate() {
        let file = i32::from_le_bytes([0, raw[44 + i * 3], raw[45 + i * 3], raw[46 + i * 3]]);
        assert_eq!(i32::from_ne_bytes(b.try_into().unwrap()), file);
    }
}

/// Every sample of a 32-bit integer file, as the file stores it.
fn file_samples_i32(raw: &[u8]) -> Vec<i32> {
    raw[44..]
        .chunks_exact(4)
        .map(|b| i32::from_le_bytes(b.try_into().unwrap()))
        .collect()
}

#[test]
fn i32_384k_is_bit_exact() {
    use gecko_audio::output::encode_samples;
    let dir = tempfile::tempdir().unwrap();
    let path = gecko_audio::testalbum::write_tone(dir.path(), 384_000, 32, 1).unwrap();
    let raw = std::fs::read(&path).unwrap();
    let d = Decoder::open(path.to_str().unwrap()).unwrap();
    assert_eq!(
        (
            d.spec().sample_rate,
            d.spec().bits_per_sample,
            d.spec().kind
        ),
        (384_000, 32, SampleKind::Int)
    );
    let words = decode_all(&path);
    let file = file_samples_i32(&raw);
    assert_eq!(words.len(), 384_000 * 2);
    // The low 8 bits are really used, so a 24-bit (or f32) path would lose them.
    assert!(file.iter().any(|s| s & 0xff != 0));
    assert!(words.iter().zip(&file).all(|(&w, &f)| w as i32 == f));
    // 32-bit device output is the file's bytes exactly.
    let mut out = vec![0u8; words.len() * 4];
    encode_samples(SampleFormat::I32, SampleKind::Int, &words, &mut out);
    assert_eq!(&out[..], &raw[44..]);
}

#[test]
fn narrowing_int_samples_rounds_and_clamps() {
    use gecko_audio::output::encode_samples;
    let words = [
        i32::MAX as u32,
        i32::MIN as u32,
        0x0000_0180,
        0xffff_ff7f_u32,
    ];
    let mut out = vec![0u8; words.len() * 3];
    encode_samples(SampleFormat::I24, SampleKind::Int, &words, &mut out);
    let got: Vec<i32> = out
        .chunks_exact(3)
        .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8)
        .collect();
    assert_eq!(got, vec![8_388_607, -8_388_608, 2, -1]);
}

struct I32Policy;

impl RoutePolicy for I32Policy {
    fn prepare(&self, _spec: StreamSpec) -> RouteDecision {
        RouteDecision {
            route: "usb".into(),
            bit_perfect: true,
            reason: None,
            format: SampleFormat::I32,
            device: "Test DAC (up to 768 kHz, 32-bit)".into(),
        }
    }
}

/// 32-bit 768 kHz goes through the whole engine at its own rate, and every
/// sample the device gets is the file's own.
#[test]
fn i32_768k_plays_bit_exact_through_the_engine() {
    let dir = tempfile::tempdir().unwrap();
    let path = gecko_audio::testalbum::write_tone(dir.path(), 768_000, 32, 1).unwrap();
    let raw = std::fs::read(&path).unwrap();
    let (out, captured) = CaptureOutput::new();
    let engine = AudioEngine::new(Box::new(out));
    engine.set_route_policy(Some(Arc::new(I32Policy)));
    engine.load(1, path.to_str().unwrap(), 0);
    let events = collect_until(&engine, |e| matches!(e, EngineEvent::Finished { .. }));
    assert_eq!(progress_frames(&events), 768_000);
    let s = engine.status();
    assert_eq!(
        (
            s.sample_rate,
            s.source_bits,
            s.format.as_str(),
            s.bit_perfect
        ),
        (768_000, 32, "32-bit", true)
    );
    let file = file_samples_i32(&raw);
    let got = captured.lock().clone();
    // The tone starts at 0; line up on the first non-zero sample.
    let first_file = file.iter().position(|&s| s != 0).unwrap();
    let first_got = got.iter().position(|&s| s != 0).unwrap();
    let got = &got[first_got..first_got + file.len() - first_file];
    assert!(got
        .iter()
        .zip(&file[first_file..])
        .all(|(&w, &f)| w as i32 == f));
}

/// DSD in auto mode: `DoP` on a bit-perfect integer route (bit-exact through
/// the engine, markers intact), PCM without one.
#[test]
fn dsd_plays_as_dop_when_bit_perfect_else_pcm() {
    use gecko_audio::dsd::{testfiles::write_dsf, DOP_MARKERS};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.dsf");
    let bytes = 2_822_400 / 8 / 4; // 0.25 s of DSD64
    let msb = write_dsf(&path, 2_822_400, bytes, 1_000.0).unwrap();

    let (out, captured) = CaptureOutput::new();
    let engine = AudioEngine::new(Box::new(out));
    engine.set_route_policy(Some(Arc::new(I32Policy)));
    engine.load(1, path.to_str().unwrap(), 0);
    collect_until(&engine, |e| matches!(e, EngineEvent::Finished { .. }));
    let s = engine.status();
    assert_eq!(
        (s.sample_rate, s.dsd.as_str(), s.bit_perfect),
        (176_400, "DSD64 as DoP", true)
    );
    let got = captured.lock().clone();
    let first = got.iter().position(|&w| w != 0).unwrap();
    let frames: Vec<&[u32]> = got[first..].chunks_exact(2).take(bytes / 2).collect();
    let mut dsd = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        assert_eq!((f[0] >> 24) as u8, DOP_MARKERS[i % 2]);
        dsd.push((f[0] >> 16) as u8);
        dsd.push((f[0] >> 8) as u8);
    }
    assert_eq!(dsd, msb);

    let engine = AudioEngine::new(Box::new(NullOutput::with_speed(8.0)));
    engine.load(1, path.to_str().unwrap(), 0);
    collect_until(&engine, |e| matches!(e, EngineEvent::Finished { .. }));
    let s = engine.status();
    assert_eq!(
        (s.sample_rate, s.dsd.as_str(), s.format.as_str()),
        (176_400, "DSD64 converted to PCM", "32-bit float")
    );
}
