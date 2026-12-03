//! Output backends. The engine hands a backend a [`Renderer`] and the stream
//! format; the backend calls `render` from its audio thread.
//!
//! * [`aaudio::AAudioOutput`] on Android: shared (mixer) mode, float samples.
//!   Bit-perfect and exclusive paths come in phase 2.
//! * [`NullOutput`] everywhere: a timer thread that consumes audio at real
//!   time (or faster), for tests and CI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::decode::StreamSpec;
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
    /// 32-bit integers. Exact for 16- and 24-bit sources; 32-bit integer
    /// sources keep their top 24 bits (the internal pipeline is f32, which
    /// is beyond what any DAC resolves).
    I32,
}

impl SampleFormat {
    pub fn name(self) -> &'static str {
        match self {
            SampleFormat::F32 => "32-bit float",
            SampleFormat::I16 => "16-bit",
            SampleFormat::I24 => "24-bit",
            SampleFormat::I32 => "32-bit",
        }
    }

    /// Parse the shell's names: "float", "i16", "i24", "i32".
    pub fn from_shell(name: &str) -> Self {
        match name {
            "i16" => SampleFormat::I16,
            "i24" => SampleFormat::I24,
            "i32" => SampleFormat::I32,
            _ => SampleFormat::F32,
        }
    }

    pub fn bytes_per_sample(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::I24 => 3,
            SampleFormat::F32 | SampleFormat::I32 => 4,
        }
    }
}

/// Write f32 samples into `out` (raw device bytes) in `format`. Integer
/// conversions are the exact inverse of the decoder's scaling, so 16- and
/// 24-bit sources come out bit-identical.
pub fn encode_samples(format: SampleFormat, src: &[f32], out: &mut [u8]) {
    let n = format.bytes_per_sample();
    for (s, o) in src.iter().zip(out.chunks_exact_mut(n)) {
        match format {
            SampleFormat::F32 => o.copy_from_slice(&s.to_ne_bytes()),
            SampleFormat::I16 => o.copy_from_slice(&f32_to_i16(*s).to_ne_bytes()),
            SampleFormat::I24 => {
                let v = f32_to_i24(*s).to_le_bytes();
                o.copy_from_slice(&v[..3]);
            }
            SampleFormat::I32 => o.copy_from_slice(&f32_to_i32(*s).to_ne_bytes()),
        }
    }
}

/// Exact inverse of the decoder's 24-bit scaling (x / 2^23).
pub fn f32_to_i24(s: f32) -> i32 {
    (s * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32
}

/// Exact inverse of the decoder's 32-bit scaling (x / 2^31) for every value
/// an f32 can hold.
pub fn f32_to_i32(s: f32) -> i32 {
    (f64::from(s) * 2_147_483_648.0)
        .round()
        .clamp(-2_147_483_648.0, 2_147_483_647.0) as i32
}

/// How the shell routes a stream, decided before each output opens.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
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

/// Implemented by the platform shell (Android: USB mixer attributes).
pub trait RoutePolicy: Send + Sync {
    /// Called on the engine thread right before a stream for `spec` opens.
    fn prepare(&self, spec: StreamSpec) -> RouteDecision;
}

/// What the device actually opened with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputInfo {
    pub backend: &'static str,
    pub sample_rate: u32,
    pub channels: u16,
    /// Frames per device callback, if known.
    pub burst_frames: Option<u32>,
    pub format: SampleFormat,
}

pub trait Output: Send {
    /// Open a stream for `spec` in `format` and start calling `renderer`.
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
pub fn f32_to_i16(s: f32) -> i16 {
    (s * 32768.0).round().clamp(-32768.0, 32767.0) as i16
}

/// The default output for this platform.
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
    pub fn realtime() -> Self {
        Self::with_speed(1.0)
    }

    /// `speed` > 1 plays faster than real time (tests).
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
        let mut buf = vec![0.0f32; frames * spec.channels as usize];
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

    use super::{encode_samples, Output, OutputInfo, SampleFormat};
    use crate::decode::StreamSpec;
    use crate::render::Renderer;

    const SCRATCH_FRAMES: usize = 1024;

    /// AAudio in shared (mixer) mode. The system resamples to the device
    /// rate if needed; phase 2 adds exclusive and USB bit-perfect paths.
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
            let mut scratch = vec![0.0f32; SCRATCH_FRAMES * channels];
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
                    if format == SampleFormat::F32 {
                        // SAFETY: AAudio gives num_frames frames of f32.
                        let out = unsafe { std::slice::from_raw_parts_mut(data as *mut f32, len) };
                        renderer.render(out);
                    } else {
                        // SAFETY: AAudio gives num_frames frames of `bytes`-byte samples.
                        let out =
                            unsafe { std::slice::from_raw_parts_mut(data as *mut u8, len * bytes) };
                        for block in out.chunks_mut(scratch.len() * bytes) {
                            let tmp = &mut scratch[..block.len() / bytes];
                            renderer.render(tmp);
                            encode_samples(format, tmp, block);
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
