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
    /// 16-bit integers: used for bit-perfect output of 16-bit sources when
    /// the device mixer has no float bit-perfect mode. Exact for them, since
    /// 16-bit samples survive the trip through f32 unchanged.
    I16,
}

impl SampleFormat {
    pub fn name(self) -> &'static str {
        match self {
            SampleFormat::F32 => "float",
            SampleFormat::I16 => "16-bit",
        }
    }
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

    use super::{f32_to_i16, Output, OutputInfo, SampleFormat};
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
            let stream = AudioStreamBuilder::new()?
                .direction(AudioDirection::Output)
                .format(match format {
                    SampleFormat::F32 => AudioFormat::PCM_Float,
                    SampleFormat::I16 => AudioFormat::PCM_I16,
                })
                .channel_count(spec.channels as i32)
                .sample_rate(spec.sample_rate as i32)
                .sharing_mode(AudioSharingMode::Shared)
                .performance_mode(AudioPerformanceMode::PowerSaving)
                .data_callback(Box::new(move |_stream, data, num_frames| {
                    let len = num_frames.max(0) as usize * channels;
                    match format {
                        SampleFormat::F32 => {
                            // SAFETY: AAudio gives num_frames frames of f32.
                            let out =
                                unsafe { std::slice::from_raw_parts_mut(data as *mut f32, len) };
                            renderer.render(out);
                        }
                        SampleFormat::I16 => {
                            // SAFETY: AAudio gives num_frames frames of i16.
                            let out =
                                unsafe { std::slice::from_raw_parts_mut(data as *mut i16, len) };
                            for block in out.chunks_mut(scratch.len()) {
                                let tmp = &mut scratch[..block.len()];
                                renderer.render(tmp);
                                for (o, s) in block.iter_mut().zip(tmp.iter()) {
                                    *o = f32_to_i16(*s);
                                }
                            }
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
