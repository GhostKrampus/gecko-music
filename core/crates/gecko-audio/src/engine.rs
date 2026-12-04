//! The audio engine: one thread that decodes into the ring, opens and
//! reopens the output when the format changes, and reports what is audible.
//!
//! Gapless: while track A decodes, the next track can be preloaded. When A's
//! decoder ends, B continues in the same ring with a boundary marker, so the
//! output never stops. The engine reports `Started` for B on the exact frame
//! the device reaches it. Tracks of different formats cannot share a stream:
//! the engine plays A out, reopens the output and starts B (a short gap).

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use parking_lot::Mutex;

use crate::decode::{Decoder, DsdOutput, SampleKind, StreamSpec};
use crate::output::{Output, OutputInfo, RouteDecision, RoutePolicy, SampleFormat};
use crate::render::{self, LevelSnapshot, Levels, Marker, MeterKind, RingWriter, Shared};

/// Seconds of decoded audio held ahead of the device.
const RING_SECONDS: f32 = 2.0;
/// How often the engine thread reports progress.
const POLL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// A track opened; `duration_ms` if the container knows it.
    Loaded {
        token: u64,
        duration_ms: Option<u64>,
        sample_rate: u32,
        channels: u16,
    },
    /// Track `token` became audible (after a load or a gapless boundary).
    Started {
        token: u64,
    },
    /// `frames` more frames of the audible track were played at `sample_rate`.
    Progress {
        frames: u64,
        sample_rate: u32,
    },
    /// The last track played out and nothing follows.
    Finished {
        token: u64,
    },
    /// The device asked for audio the decoder could not supply in time.
    Underrun {
        total: u64,
    },
    Error {
        token: u64,
        message: String,
    },
}

/// How DSD files play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DsdMode {
    /// `DoP` when the route is bit-perfect with an integer format (a
    /// DoP-capable DAC then plays native DSD), PCM otherwise.
    #[default]
    Auto,
    /// Always `DoP`, even when the route policy cannot promise bit-perfect.
    Dop,
    /// Always convert to PCM.
    Pcm,
}

/// A DSD mode name that isn't "auto", "dop" or "pcm".
#[derive(Debug, thiserror::Error)]
#[error("unknown DSD mode {0:?}")]
pub struct UnknownDsdMode(pub String);

impl std::str::FromStr for DsdMode {
    type Err = UnknownDsdMode;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto" => Ok(DsdMode::Auto),
            "dop" => Ok(DsdMode::Dop),
            "pcm" => Ok(DsdMode::Pcm),
            other => Err(UnknownDsdMode(other.to_string())),
        }
    }
}

/// "DSD64", "DSD128", ... for a DSD bit rate.
#[must_use]
pub fn dsd_name(rate: u32) -> String {
    let base = if rate.is_multiple_of(44_100) {
        44_100
    } else {
        48_000
    };
    format!("DSD{}", rate / base)
}

/// Snapshot for the output panel.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct OutputStatus {
    pub backend: String,
    /// "speaker", "wired", "bluetooth", "usb", ... as the shell reports it.
    pub route: String,
    pub bit_perfect: bool,
    /// Why the output is not bit-perfect, if it is not.
    pub reason: Option<String>,
    /// Sample format sent to the device ("32-bit float", "24-bit", ...).
    pub format: String,
    /// The output device and what it supports, as the shell describes it.
    pub device: String,
    /// The source's own format, for comparison.
    pub source_rate: u32,
    pub source_bits: u16,
    /// For DSD sources: "DSD64 as `DoP`" or "DSD64 converted to PCM"; empty
    /// for PCM.
    pub dsd: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub burst_frames: Option<u32>,
    pub underruns: u64,
    pub buffered_ms: u64,
}

enum Cmd {
    Load {
        token: u64,
        uri: String,
        start_ms: u64,
    },
    Preload {
        token: u64,
        uri: Option<String>,
    },
    Play,
    Pause,
    Stop,
    Reroute,
    Shutdown,
}

/// What the host can change while the engine runs, shared with its thread.
/// Each applies from the next track that opens.
#[derive(Clone, Default)]
struct Knobs {
    policy: Arc<Mutex<Option<Arc<dyn RoutePolicy>>>>,
    resolver: Arc<Mutex<Option<Arc<crate::Resolver>>>>,
    dsd_mode: Arc<Mutex<DsdMode>>,
}

pub struct AudioEngine {
    knobs: Knobs,
    tx: Sender<Cmd>,
    events: Receiver<EngineEvent>,
    status: Arc<Mutex<OutputStatus>>,
    levels: Arc<Levels>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AudioEngine {
    /// Start the engine thread with `output`.
    ///
    /// # Errors
    /// If the operating system refuses to start the thread.
    pub fn new(output: Box<dyn Output>) -> std::io::Result<Self> {
        let (tx, rx) = unbounded();
        let (etx, events) = unbounded();
        let status = Arc::new(Mutex::new(OutputStatus::default()));
        let knobs = Knobs::default();
        let st = status.clone();
        let kn = knobs.clone();
        let levels = Arc::new(Levels::default());
        let lv = levels.clone();
        let thread = std::thread::Builder::new()
            .name("gecko-audio-engine".into())
            .spawn(move || EngineThread::new(output, rx, etx, st, kn, lv).run())?;
        Ok(AudioEngine {
            knobs,
            tx,
            events,
            status,
            levels,
            thread: Some(thread),
        })
    }

    /// Open `uri` and start decoding from `start_ms`. Replaces whatever was
    /// playing. Playback starts unless paused.
    pub fn load(&self, token: u64, uri: impl Into<String>, start_ms: u64) {
        let _ = self.tx.send(Cmd::Load {
            token,
            uri: uri.into(),
            start_ms,
        });
    }

    /// The track to continue into gaplessly when the current one ends
    /// (`None` clears it).
    pub fn preload(&self, token: u64, uri: Option<String>) {
        let _ = self.tx.send(Cmd::Preload { token, uri });
    }

    pub fn play(&self) {
        let _ = self.tx.send(Cmd::Play);
    }
    pub fn pause(&self) {
        let _ = self.tx.send(Cmd::Pause);
    }
    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }

    /// The output device changed (USB DAC plugged in, headphones): the next
    /// load reopens the stream so the route policy can decide again.
    pub fn reroute(&self) {
        let _ = self.tx.send(Cmd::Reroute);
    }

    #[must_use]
    pub fn events(&self) -> &Receiver<EngineEvent> {
        &self.events
    }

    #[must_use]
    pub fn status(&self) -> OutputStatus {
        self.status.lock().clone()
    }

    /// Live levels of what is audible now (silence while paused or for `DoP`).
    #[must_use]
    pub fn levels(&self) -> LevelSnapshot {
        self.levels.snapshot()
    }

    /// Let the platform shell pick the route and format before each stream
    /// opens (bit-perfect USB on Android). Applies from the next open.
    pub fn set_route_policy(&self, policy: Option<Arc<dyn RoutePolicy>>) {
        *self.knobs.policy.lock() = policy;
    }

    /// How this engine opens package (`gko://`) URIs. Applies from the
    /// next track that opens.
    pub fn set_resolver(&self, resolver: Option<Arc<crate::Resolver>>) {
        *self.knobs.resolver.lock() = resolver;
    }

    /// How DSD files play. Applies from the next track that opens.
    pub fn set_dsd_mode(&self, mode: DsdMode) {
        *self.knobs.dsd_mode.lock() = mode;
    }

    #[must_use]
    pub fn dsd_mode(&self) -> DsdMode {
        *self.knobs.dsd_mode.lock()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Track {
    token: u64,
    decoder: Decoder,
}

struct EngineThread {
    output: Box<dyn Output>,
    rx: Receiver<Cmd>,
    events: Sender<EngineEvent>,
    status: Arc<Mutex<OutputStatus>>,
    knobs: Knobs,
    levels: Arc<Levels>,
    shared: Arc<Shared>,
    writer: Option<RingWriter>,
    out_spec: Option<StreamSpec>,
    current: Option<Track>,
    next: Option<(u64, String)>,
    /// A preloaded track whose format needs a new stream: start it once
    /// the ring has played out.
    after_drain: Option<Track>,
    /// Samples written since the last flush.
    pushed: u64,
    /// `DoP` marker phase where the last `DoP` track ended.
    dop_phase: Option<usize>,
    /// Decoded samples not yet in the ring.
    pending: Vec<u32>,
    pending_pos: usize,
    paused: bool,
    // Reporting state.
    last_frames: u64,
    last_token: u64,
    reported_underruns: u64,
    finished_reported: bool,
}

impl EngineThread {
    fn new(
        output: Box<dyn Output>,
        rx: Receiver<Cmd>,
        events: Sender<EngineEvent>,
        status: Arc<Mutex<OutputStatus>>,
        knobs: Knobs,
        levels: Arc<Levels>,
    ) -> Self {
        EngineThread {
            output,
            rx,
            events,
            status,
            knobs,
            levels,
            shared: Arc::new(Shared::default()),
            writer: None,
            out_spec: None,
            current: None,
            next: None,
            after_drain: None,
            dop_phase: None,
            pushed: 0,
            pending: Vec::with_capacity(16 * 1024),
            pending_pos: 0,
            paused: false,
            last_frames: 0,
            last_token: 0,
            reported_underruns: 0,
            finished_reported: true,
        }
    }

    fn emit(&self, e: EngineEvent) {
        let _ = self.events.send(e);
    }

    fn run(mut self) {
        loop {
            // Wait for a command when idle; otherwise just peek.
            let busy = self.current.is_some() || self.pending_pos < self.pending.len();
            let cmd = if busy {
                self.rx.try_recv().ok()
            } else {
                match self.rx.recv_timeout(POLL) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            if let Some(cmd) = cmd {
                match cmd {
                    Cmd::Load {
                        token,
                        uri,
                        start_ms,
                    } => self.load(token, &uri, start_ms),
                    Cmd::Preload { token, uri } => self.preload(token, uri),
                    Cmd::Play => {
                        self.paused = false;
                        self.shared.paused.store(false, Ordering::Release);
                    }
                    Cmd::Pause => {
                        self.paused = true;
                        self.shared.paused.store(true, Ordering::Release);
                    }
                    Cmd::Stop => self.stop(),
                    Cmd::Reroute => self.out_spec = None,
                    Cmd::Shutdown => {
                        self.output.close();
                        return;
                    }
                }
                continue;
            }
            let wrote = self.feed();
            self.report();
            if !wrote {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn stop(&mut self) {
        self.current = None;
        self.next = None;
        self.after_drain = None;
        self.pending.clear();
        self.pending_pos = 0;
        self.flush(0);
        self.shared.input_done.store(true, Ordering::Release);
        self.finished_reported = true;
    }

    fn preload(&mut self, token: u64, uri: Option<String>) {
        self.next = uri.map(|u| (token, u));
        // The current track may have finished decoding already (short
        // tracks fit in the ring). If the ring has not run dry yet, continue
        // into the new track right away so it is still gapless.
        let waiting = self.current.is_none()
            && self.next.is_some()
            && self.out_spec.is_some()
            && self.after_drain.is_none()
            && !self.finished_reported;
        if waiting {
            self.shared.input_done.store(false, Ordering::Release);
            if self.shared.drained.load(Ordering::Acquire) {
                // Too late: the device already played everything.
                self.shared.input_done.store(true, Ordering::Release);
            } else {
                self.advance_to_next();
            }
        }
    }

    fn load(&mut self, token: u64, uri: &str, start_ms: u64) {
        self.after_drain = None;
        // The player re-sends the preload after a load.
        self.next = None;
        self.pending.clear();
        self.pending_pos = 0;
        let resolver = self.knobs.resolver.lock().clone();
        let mut decoder = match Decoder::open_with(uri, resolver) {
            Ok(d) => d,
            Err(e) => {
                self.current = None;
                self.flush(token);
                self.shared.input_done.store(true, Ordering::Release);
                self.finished_reported = true;
                self.emit(EngineEvent::Error {
                    token,
                    message: e.to_string(),
                });
                return;
            }
        };
        self.choose_dsd(&mut decoder);
        if start_ms > 0 {
            if let Err(e) = decoder.seek(start_ms) {
                log::warn!("seek to {start_ms} ms failed, playing from the start: {e}");
            }
        }
        self.start_track(Track { token, decoder });
    }

    /// Make `track` the current one, reopening the output if its format
    /// differs, and flush whatever was queued.
    fn start_track(&mut self, track: Track) {
        let spec = track.decoder.spec();
        self.emit(EngineEvent::Loaded {
            token: track.token,
            duration_ms: track.decoder.duration_ms(),
            sample_rate: spec.sample_rate,
            channels: spec.channels,
        });
        // Clear before flushing: otherwise the audio thread could see the
        // old track's "input done" with an empty ring and report a drain.
        self.shared.input_done.store(false, Ordering::Release);
        if self.out_spec == Some(spec) {
            self.flush(track.token);
        } else if let Err(e) = self.reopen(spec, track.token) {
            self.emit(EngineEvent::Error {
                token: track.token,
                message: format!("could not open audio output: {e:#}"),
            });
            self.current = None;
            return;
        }
        self.finished_reported = false;
        self.current = Some(track);
    }

    /// DSD: `DoP` or PCM, per [`DsdMode`]. In auto mode `DoP` is used only when
    /// the route policy offers a bit-perfect integer path at the `DoP` rate.
    fn choose_dsd(&mut self, decoder: &mut Decoder) {
        if !decoder.is_dsd() {
            return;
        }
        let mode = *self.knobs.dsd_mode.lock();
        let dop = match mode {
            DsdMode::Pcm => false,
            DsdMode::Dop => true,
            DsdMode::Auto => {
                decoder.set_dsd_output(DsdOutput::Dop);
                let spec = decoder.spec();
                if self.out_spec == Some(spec) {
                    // Already playing DoP at this rate (gapless): keep it.
                    true
                } else {
                    match self.knobs.policy.lock().clone() {
                        Some(p) => {
                            let r = p.prepare(spec);
                            r.bit_perfect
                                && matches!(r.format, SampleFormat::I24 | SampleFormat::I32)
                        }
                        None => false,
                    }
                }
            }
        };
        decoder.set_dsd_output(if dop { DsdOutput::Dop } else { DsdOutput::Pcm });
    }

    fn reopen(&mut self, spec: StreamSpec, token: u64) -> anyhow::Result<()> {
        self.output.close();
        self.writer = None;
        self.out_spec = None;
        let shared = Arc::new(Shared::default());
        shared.paused.store(self.paused, Ordering::Release);
        shared.current_token.store(token, Ordering::Release);
        shared.flush_token.store(token, Ordering::Release);
        let meter = if spec.is_dop() {
            MeterKind::Off
        } else if spec.kind == SampleKind::Float {
            MeterKind::Float
        } else {
            MeterKind::Int
        };
        let (writer, renderer) = render::ring(
            spec.sample_rate,
            spec.channels,
            RING_SECONDS,
            shared.clone(),
            meter,
            self.levels.clone(),
        );
        self.shared = shared;
        self.pushed = 0;
        self.last_frames = 0;
        self.last_token = 0;
        self.reported_underruns = 0;
        let policy = self.knobs.policy.lock().clone();
        let decision = policy.map_or_else(
            || {
                let mut d = RouteDecision::new("default", SampleFormat::F32, "");
                d.reason = Some("no route policy (tests or desktop)".into());
                d
            },
            |p| p.prepare(spec),
        );
        let info: OutputInfo = self.output.open(spec, decision.format, renderer)?;
        log::info!("audio output open: {info:?} route {decision:?}");
        {
            let mut st = self.status.lock();
            st.backend = info.backend.to_string();
            st.route = decision.route;
            // The device must also have opened at the source's own rate.
            st.bit_perfect = decision.bit_perfect && info.sample_rate == spec.sample_rate;
            st.reason = if decision.bit_perfect && !st.bit_perfect {
                Some(format!(
                    "device opened at {} Hz instead of {} Hz",
                    info.sample_rate, spec.sample_rate
                ))
            } else {
                decision.reason
            };
            st.format = info.format.name().to_string();
            st.device = decision.device;
            st.source_rate = spec.sample_rate;
            st.source_bits = spec.bits_per_sample;
            st.dsd = match spec.dsd_rate {
                0 => String::new(),
                r if spec.is_dop() => format!("{} as DoP", dsd_name(r)),
                r => format!("{} converted to PCM", dsd_name(r)),
            };
            st.sample_rate = info.sample_rate;
            st.channels = info.channels;
            st.burst_frames = info.burst_frames;
            st.underruns = 0;
        }
        self.writer = Some(writer);
        self.out_spec = Some(spec);
        Ok(())
    }

    /// Drop queued audio and make `token` the audible track.
    fn flush(&mut self, token: u64) {
        let s = self.shared.clone();
        s.flush_token.store(token, Ordering::Release);
        let gen = s.flush_gen.fetch_add(1, Ordering::AcqRel) + 1;
        // Wait for the audio thread to drop the old samples, so new ones
        // written now are not dropped with them. Bounded: if the device has
        // stalled, carry on rather than hang.
        for _ in 0..200 {
            if s.render_gen.load(Ordering::Acquire) == gen {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.pushed = 0;
        self.last_token = 0;
        self.last_frames = s.frames_played.load(Ordering::Acquire);
    }

    /// Decode and write one chunk. Returns whether anything was written.
    fn feed(&mut self) -> bool {
        let Some(spec) = self.out_spec else {
            return false;
        };
        let channels = spec.channels as usize;
        if self.pending_pos >= self.pending.len() {
            self.pending.clear();
            self.pending_pos = 0;
            if !self.decode_more() {
                return false;
            }
        }
        let Some(writer) = &mut self.writer else {
            return false;
        };
        let free = writer.samples.slots();
        let take = (free - free % channels).min(self.pending.len() - self.pending_pos);
        if take == 0 {
            return false;
        }
        let (done, _) = writer
            .samples
            .push_partial_slice(&self.pending[self.pending_pos..self.pending_pos + take]);
        let n = done.len();
        self.pending_pos += n;
        self.pushed += n as u64;
        n > 0
    }

    /// Fill `pending` from the current decoder, moving on to the preloaded
    /// track at its end. Returns false when there is nothing to decode.
    fn decode_more(&mut self) -> bool {
        let Some(track) = &mut self.current else {
            return false;
        };
        match track.decoder.next_chunk(&mut self.pending) {
            Ok(true) => true,
            Ok(false) => {
                self.dop_phase = track.decoder.dop_phase();
                self.current = None;
                self.advance_to_next();
                !self.pending.is_empty()
            }
            Err(e) => {
                let token = track.token;
                self.current = None;
                self.emit(EngineEvent::Error {
                    token,
                    message: e.to_string(),
                });
                self.advance_to_next();
                false
            }
        }
    }

    fn advance_to_next(&mut self) {
        let Some((token, uri)) = self.next.take() else {
            self.shared.input_done.store(true, Ordering::Release);
            return;
        };
        let resolver = self.knobs.resolver.lock().clone();
        let mut decoder = match Decoder::open_with(&uri, resolver) {
            Ok(d) => d,
            Err(e) => {
                self.shared.input_done.store(true, Ordering::Release);
                self.emit(EngineEvent::Error {
                    token,
                    message: e.to_string(),
                });
                return;
            }
        };
        self.choose_dsd(&mut decoder);
        if let Some(phase) = self.dop_phase.take() {
            decoder.set_dop_phase(phase);
        }
        let spec = decoder.spec();
        let track = Track { token, decoder };
        if Some(spec) == self.out_spec {
            // Gapless: same stream, boundary marker at the current end.
            if let Some(w) = &mut self.writer {
                let _ = w.markers.push(Marker {
                    at_sample: self.pushed,
                    token,
                });
            }
            self.emit(EngineEvent::Loaded {
                token,
                duration_ms: track.decoder.duration_ms(),
                sample_rate: spec.sample_rate,
                channels: spec.channels,
            });
            self.current = Some(track);
        } else {
            // New format: play out what is queued, then reopen.
            self.shared.input_done.store(true, Ordering::Release);
            self.after_drain = Some(track);
        }
    }

    fn report(&mut self) {
        let s = self.shared.clone();
        let Some(spec) = self.out_spec else { return };
        let rate = spec.sample_rate;
        let frames = s.frames_played.load(Ordering::Acquire);
        let token = s.current_token.load(Ordering::Acquire);
        let since = s.token_since_frame.load(Ordering::Acquire);
        if token != self.last_token && frames > since {
            // Frames of the previous track up to the boundary come first.
            if self.last_token != 0 && since > self.last_frames {
                self.emit(EngineEvent::Progress {
                    frames: since - self.last_frames,
                    sample_rate: rate,
                });
            }
            self.last_frames = self.last_frames.max(since);
            self.last_token = token;
            self.emit(EngineEvent::Started { token });
        }
        if self.last_token != 0 && frames > self.last_frames {
            self.emit(EngineEvent::Progress {
                frames: frames - self.last_frames,
                sample_rate: rate,
            });
            self.last_frames = frames;
        }

        let underruns = s.underruns.load(Ordering::Relaxed);
        if underruns > self.reported_underruns {
            self.reported_underruns = underruns;
            self.emit(EngineEvent::Underrun { total: underruns });
        }

        let buffered = self.writer.as_ref().map_or(0, |w| {
            (w.samples.buffer().capacity() - w.samples.slots()) as u64
        });
        {
            let mut st = self.status.lock();
            st.underruns = underruns;
            st.buffered_ms = buffered * 1000 / (u64::from(rate) * u64::from(spec.channels)).max(1);
        }

        if s.drained.load(Ordering::Acquire) && self.pending_pos >= self.pending.len() {
            if let Some(track) = self.after_drain.take() {
                self.start_track(track);
            } else if !self.finished_reported && self.current.is_none() {
                self.finished_reported = true;
                self.emit(EngineEvent::Finished { token });
            }
        }
    }
}
