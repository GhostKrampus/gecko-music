//! Output backends. The engine hands a backend a [`Renderer`] and the stream
//! format; the backend calls `render` from its audio thread.
//!
//! * [`aaudio::AAudioOutput`] on Android: `AAudio` in the format the route
//!   policy picked (float, 16-, 24- or 32-bit integer) at the source's rate.
//! * [`NullOutput`] everywhere: a timer thread that consumes audio at real
//!   time (or faster), for tests and CI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::decode::{SampleKind, StreamSpec};
use crate::render::Renderer;

/// Sample format handed to the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SampleFormat {
    #[default]
    F32,
    /// 16-bit integers. Exact for 16-bit sources.
    I16,
    /// 24-bit integers packed in 3 bytes. Exact for 16- and 24-bit sources.
    I24,
    /// 32-bit integers. Exact for every integer source, 32-bit included:
    /// integer samples travel the pipeline as `i32` and are copied as is.
    I32,
}

impl SampleFormat {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            SampleFormat::F32 => "32-bit float",
            SampleFormat::I16 => "16-bit",
            SampleFormat::I24 => "24-bit",
            SampleFormat::I32 => "32-bit",
        }
    }

    /// Parse the shell's names: "float", "i16", "i24", "i32".
    #[must_use]
    pub fn from_shell(name: &str) -> Self {
        match name {
            "i16" => SampleFormat::I16,
            "i24" => SampleFormat::I24,
            "i32" => SampleFormat::I32,
            _ => SampleFormat::F32,
        }
    }

    #[must_use]
    pub fn bytes_per_sample(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::I24 => 3,
            SampleFormat::F32 | SampleFormat::I32 => 4,
        }
    }
}

/// Whether `format` takes the pipeline's words unchanged, so the device
/// buffer can be filled directly with no conversion.
#[must_use]
pub fn is_native(format: SampleFormat, kind: SampleKind) -> bool {
    matches!(
        (format, kind),
        (SampleFormat::F32, SampleKind::Float) | (SampleFormat::I32, SampleKind::Int)
    )
}

/// Write pipeline words (`kind`) into `out` (raw device bytes) in `format`.
///
/// Integer sources: 32-bit output is a straight copy; 24- and 16-bit output
/// is exact for sources of that depth or less (deeper ones are rounded).
/// Float sources: integer conversions are the exact inverse of the
/// decoder's scaling.
pub fn encode_samples(format: SampleFormat, kind: SampleKind, src: &[u32], out: &mut [u8]) {
    let n = format.bytes_per_sample();
    for (&w, o) in src.iter().zip(out.chunks_exact_mut(n)) {
        match kind {
            SampleKind::Int => {
                let v = w as i32;
                match format {
                    SampleFormat::F32 => {
                        o.copy_from_slice(&((f64::from(v) / 2_147_483_648.0) as f32).to_ne_bytes());
                    }
                    SampleFormat::I16 => o.copy_from_slice(&(narrow(v, 16) as i16).to_ne_bytes()),
                    SampleFormat::I24 => o.copy_from_slice(&narrow(v, 8).to_le_bytes()[..3]),
                    SampleFormat::I32 => o.copy_from_slice(&v.to_ne_bytes()),
                }
            }
            SampleKind::Float => {
                let s = f32::from_bits(w);
                match format {
                    SampleFormat::F32 => o.copy_from_slice(&s.to_ne_bytes()),
                    SampleFormat::I16 => o.copy_from_slice(&f32_to_i16(s).to_ne_bytes()),
                    SampleFormat::I24 => o.copy_from_slice(&f32_to_i24(s).to_le_bytes()[..3]),
                    SampleFormat::I32 => o.copy_from_slice(&f32_to_i32(s).to_ne_bytes()),
                }
            }
        }
    }
}

/// A left-justified `i32` shifted down by `shift` bits, rounded to nearest
/// and clamped. Exact (no rounding needed) when the low bits are zero.
fn narrow(v: i32, shift: u32) -> i32 {
    let max = i64::from(i32::MAX >> shift);
    ((i64::from(v) + (1 << (shift - 1))) >> shift).min(max) as i32
}

/// Exact inverse of the decoder's 24-bit scaling (x / 2^23).
#[must_use]
pub fn f32_to_i24(s: f32) -> i32 {
    (s * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32
}

/// Exact inverse of the decoder's 32-bit scaling (x / 2^31) for every value
/// an f32 can hold.
#[must_use]
pub fn f32_to_i32(s: f32) -> i32 {
    (f64::from(s) * 2_147_483_648.0)
        .round()
        .clamp(-2_147_483_648.0, 2_147_483_647.0) as i32
}

/// How the shell routes a stream, decided before each output opens.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct RouteDecision {
    /// "speaker", "wired", "bluetooth", "usb", ...
    pub route: String,
    /// The device mixer passes samples through untouched.
    pub bit_perfect: bool,
    /// Why not bit-perfect, in words for the output panel.
    pub reason: Option<String>,
    pub format: SampleFormat,
    /// The output device's name and what it can do, for the panel.
    pub device: String,
}

impl RouteDecision {
    /// A route through the device mixer (not bit-perfect, no reason given
    /// yet); set [`RouteDecision::bit_perfect`] and
    /// [`RouteDecision::reason`] as they apply.
    pub fn new(route: impl Into<String>, format: SampleFormat, device: impl Into<String>) -> Self {
        RouteDecision {
            route: route.into(),
            bit_perfect: false,
            reason: None,
            format,
            device: device.into(),
        }
    }
}

/// Implemented by the platform shell (Android: USB mixer attributes).
pub trait RoutePolicy: Send + Sync {
    /// Called on the engine thread right before a stream for `spec` opens.
    fn prepare(&self, spec: StreamSpec) -> RouteDecision;
}

/// What the device actually opened with.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutputInfo {
    pub backend: &'static str,
    pub sample_rate: u32,
    pub channels: u16,
    /// Frames per device callback, if known.
    pub burst_frames: Option<u32>,
    pub format: SampleFormat,
}

impl OutputInfo {
    /// An open stream's facts; `burst_frames` starts unknown.
    #[must_use]
    pub fn new(
        backend: &'static str,
        sample_rate: u32,
        channels: u16,
        format: SampleFormat,
    ) -> Self {
        OutputInfo {
            backend,
            sample_rate,
            channels,
            burst_frames: None,
            format,
        }
    }
}

pub trait Output: Send {
    /// Open a stream for `spec` in `format` and start calling `renderer`.
    ///
    /// # Errors
    /// If the device refuses the format or can't be opened.
    fn open(
        &mut self,
        spec: StreamSpec,
        format: SampleFormat,
        renderer: Renderer,
    ) -> anyhow::Result<OutputInfo>;
    /// Stop the stream and drop the renderer.
    fn close(&mut self);
}

/// Exact inverse of the decoder's i16 -> f32 scaling, for tests and hosts.
#[must_use]
pub fn f32_to_i16(s: f32) -> i16 {
    (s * 32768.0).round().clamp(-32768.0, 32767.0) as i16
}

/// The default output for this platform.
#[must_use]
pub fn platform_output() -> Box<dyn Output> {
    #[cfg(target_os = "android")]
    {
        Box::new(aaudio::AAudioOutput::default())
    }
    #[cfg(not(target_os = "android"))]
    {
        Box::new(NullOutput::realtime())
    }
}

/// Consumes audio on a timer thread and discards it.
pub struct NullOutput {
    speed: f64,
    period: Duration,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl NullOutput {
    #[must_use]
    pub fn realtime() -> Self {
        Self::with_speed(1.0)
    }

    /// `speed` > 1 plays faster than real time (tests).
    #[must_use]
    pub fn with_speed(speed: f64) -> Self {
        NullOutput {
            speed,
            period: Duration::from_millis(10),
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }
}

impl Output for NullOutput {
    fn open(
        &mut self,
        spec: StreamSpec,
        format: SampleFormat,
        mut renderer: Renderer,
    ) -> anyhow::Result<OutputInfo> {
        self.close();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        let frames = ((f64::from(spec.sample_rate) * self.period.as_secs_f64() * self.speed)
            as usize)
            .max(1);
        let period = self.period;
        let mut buf = vec![0u32; frames * spec.channels as usize];
        self.thread = Some(
            std::thread::Builder::new()
                .name("gecko-null-output".into())
                .spawn(move || {
                    let mut next = Instant::now();
                    while !stop.load(Ordering::Acquire) {
                        renderer.render(&mut buf);
                        next += period;
                        if let Some(wait) = next.checked_duration_since(Instant::now()) {
                            std::thread::sleep(wait);
                        }
                    }
                })?,
        );
        Ok(OutputInfo {
            backend: "null",
            sample_rate: spec.sample_rate,
            channels: spec.channels,
            burst_frames: Some(frames as u32),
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

impl Drop for NullOutput {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(target_os = "android")]
pub mod aaudio {
    use ndk::audio::{
        AudioCallbackResult, AudioDirection, AudioFormat, AudioPerformanceMode, AudioSharingMode,
        AudioStream, AudioStreamBuilder,
    };

    use super::{encode_samples, is_native, Output, OutputInfo, SampleFormat};
    use crate::decode::StreamSpec;
    use crate::render::Renderer;

    const SCRATCH_FRAMES: usize = 1024;

    /// AAudio in shared mode, opened at the source's rate in the format the
    /// route policy chose (with mixer attributes set, the system passes it
    /// through at that rate, bit-perfect where the device allows).
    #[derive(Default)]
    pub struct AAudioOutput {
        stream: Option<AudioStream>,
    }

    // The stream handle is only used from the engine thread.
    unsafe impl Send for AAudioOutput {}

    impl Output for AAudioOutput {
        fn open(
            &mut self,
            spec: StreamSpec,
            format: SampleFormat,
            mut renderer: Renderer,
        ) -> anyhow::Result<OutputInfo> {
            self.close();
            let channels = spec.channels as usize;
            // Scratch for integer output, allocated here, never in the callback.
            let mut scratch = vec![0u32; SCRATCH_FRAMES * channels];
            let kind = spec.kind;
            let native = is_native(format, kind);
            let bytes = format.bytes_per_sample();
            let stream = AudioStreamBuilder::new()?
                .direction(AudioDirection::Output)
                .format(match format {
                    SampleFormat::F32 => AudioFormat::PCM_Float,
                    SampleFormat::I16 => AudioFormat::PCM_I16,
                    // AAUDIO_FORMAT_PCM_I24_PACKED and _I32 (API 31).
                    SampleFormat::I24 => AudioFormat::from(3),
                    SampleFormat::I32 => AudioFormat::from(4),
                })
                .channel_count(spec.channels as i32)
                .sample_rate(spec.sample_rate as i32)
                .sharing_mode(AudioSharingMode::Shared)
                .performance_mode(AudioPerformanceMode::PowerSaving)
                .data_callback(Box::new(move |_stream, data, num_frames| {
                    let len = num_frames.max(0) as usize * channels;
                    if native {
                        // The device format is the pipeline's own (f32 bits
                        // or i32): fill the buffer directly, untouched.
                        // SAFETY: AAudio gives num_frames frames of 4-byte
                        // samples, suitably aligned.
                        let out = unsafe { std::slice::from_raw_parts_mut(data as *mut u32, len) };
                        renderer.render(out);
                    } else {
                        // SAFETY: AAudio gives num_frames frames of `bytes`-byte samples.
                        let out =
                            unsafe { std::slice::from_raw_parts_mut(data as *mut u8, len * bytes) };
                        for block in out.chunks_mut(scratch.len() * bytes) {
                            let tmp = &mut scratch[..block.len() / bytes];
                            renderer.render(tmp);
                            encode_samples(format, kind, tmp, block);
                        }
                    }
                    AudioCallbackResult::Continue
                }))
                .error_callback(Box::new(|_stream, err| {
                    log::error!("AAudio stream error: {err:?}");
                }))
                .open_stream()?;
            stream.request_start()?;
            let info = OutputInfo {
                backend: "aaudio",
                sample_rate: stream.sample_rate() as u32,
                channels: stream.channel_count() as u16,
                burst_frames: Some(stream.frames_per_burst() as u32),
                format,
            };
            self.stream = Some(stream);
            Ok(info)
        }

        fn close(&mut self) {
            if let Some(stream) = self.stream.take() {
                let _ = stream.request_stop();
                // Dropping the stream closes it.
            }
        }
    }

    impl Drop for AAudioOutput {
        fn drop(&mut self) {
            self.close();
        }
    }
}
