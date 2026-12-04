//! The real-time side: a lock-free ring buffer and the render function the
//! output backend calls from its audio thread.
//!
//! Rules for everything reachable from [`Renderer::render`]:
//! no allocation, no locks, no syscalls, no logging. It only moves samples
//! out of the ring and updates atomics. In debug builds the body runs inside
//! `assert_no_alloc`, so an allocation aborts with a clear message when the
//! global allocator is `assert_no_alloc::AllocDisabler` (the tests set it).

use crate::convert::{f32_from_f64, f32_from_u32, u32_from_f32, usize_from, usize_from_f64};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

/// A track boundary inside the ring: once `at_sample` samples (counted
/// since the last flush) have been played, track `token` is audible.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Marker {
    pub at_sample: u64,
    pub token: u64,
}

/// State shared between the engine thread and the audio thread.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    /// Frames actually handed to the device since the output opened.
    pub frames_played: AtomicU64,
    /// `frames_played` when the current track became audible.
    pub token_since_frame: AtomicU64,
    /// Token of the track being heard now.
    pub current_token: AtomicU64,
    /// Times the device asked for audio while the ring was empty mid-track.
    pub underruns: AtomicU64,
    pub paused: AtomicBool,
    /// Engine asks for a flush by bumping this and setting `flush_token`.
    pub flush_gen: AtomicU64,
    pub flush_token: AtomicU64,
    /// Audio thread acknowledges a flush by copying `flush_gen` here.
    pub render_gen: AtomicU64,
    /// The decoder has written everything it will write (since the flush).
    pub input_done: AtomicBool,
    /// Set by the audio thread once input is done and the ring ran dry.
    pub drained: AtomicBool,
}

/// Live loudness of what the device is playing, for meters and visualizers.
/// The audio thread only reads samples to fill it; the audio itself is never
/// touched, so bit-perfect output stays bit-perfect.
#[derive(Debug, Default)]
pub struct Levels {
    /// Peak and RMS (linear, 0..1 full scale) for left and right over the
    /// last ~33 ms window.
    peak: [AtomicU32; 2],
    rms: [AtomicU32; 2],
    /// RMS of the bass (<150 Hz), mid and treble (>2.5 kHz) of the mono mix.
    bands: [AtomicU32; 3],
    /// Bumped on every published window.
    seq: AtomicU64,
}

/// One reading of [`Levels`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct LevelSnapshot {
    pub peak: [f32; 2],
    pub rms: [f32; 2],
    pub bands: [f32; 3],
    pub seq: u64,
}

impl Levels {
    pub fn snapshot(&self) -> LevelSnapshot {
        let f = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Relaxed));
        LevelSnapshot {
            peak: [f(&self.peak[0]), f(&self.peak[1])],
            rms: [f(&self.rms[0]), f(&self.rms[1])],
            bands: [f(&self.bands[0]), f(&self.bands[1]), f(&self.bands[2])],
            seq: self.seq.load(Ordering::Acquire),
        }
    }

    fn publish(&self, peak: [f32; 2], rms: [f32; 2], bands: [f32; 3]) {
        for i in 0..2 {
            self.peak[i].store(peak[i].to_bits(), Ordering::Relaxed);
            self.rms[i].store(rms[i].to_bits(), Ordering::Relaxed);
        }
        for (a, v) in self.bands.iter().zip(bands) {
            a.store(v.to_bits(), Ordering::Relaxed);
        }
        self.seq.fetch_add(1, Ordering::Release);
    }
}

/// How the meter reads the ring's 32-bit words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterKind {
    /// f32 bits.
    Float,
    /// Left-justified i32.
    Int,
    /// Not PCM (DoP): publish silence.
    Off,
}

struct Meter {
    kind: MeterKind,
    levels: Arc<Levels>,
    a_lo: f32,
    a_hi: f32,
    lp_lo: f32,
    lp_hi: f32,
    window: u32,
    n: u32,
    peak: [f32; 2],
    sq: [f32; 2],
    band_sq: [f32; 3],
    silent: bool,
}

impl Meter {
    fn new(kind: MeterKind, rate: u32, levels: Arc<Levels>) -> Self {
        let rate = f32_from_u32(rate.max(1));
        let coef = |fc: f32| 1.0 - (-2.0 * std::f32::consts::PI * fc / rate).exp();
        Meter {
            kind,
            levels,
            a_lo: coef(150.0),
            a_hi: coef(2500.0),
            lp_lo: 0.0,
            lp_hi: 0.0,
            window: u32_from_f32((rate / 30.0).max(64.0)),
            n: 0,
            peak: [0.0; 2],
            sq: [0.0; 2],
            band_sq: [0.0; 3],
            silent: false,
        }
    }

    #[inline]
    fn sample(&self, w: u32) -> f32 {
        match self.kind {
            MeterKind::Float => f32::from_bits(w),
            MeterKind::Int => f32_from_f64(f64::from(w.cast_signed()) / 2_147_483_648.0),
            MeterKind::Off => 0.0,
        }
    }

    fn silence(&mut self) {
        if !self.silent {
            self.silent = true;
            self.n = 0;
            self.levels.publish([0.0; 2], [0.0; 2], [0.0; 3]);
        }
    }

    fn feed(&mut self, frames: &[u32], channels: usize) {
        if self.kind == MeterKind::Off || channels == 0 {
            self.silence();
            return;
        }
        self.silent = false;
        for f in frames.chunks_exact(channels) {
            let l = self.sample(f[0]);
            let r = if channels > 1 { self.sample(f[1]) } else { l };
            let l = if l.is_finite() { l } else { 0.0 };
            let r = if r.is_finite() { r } else { 0.0 };
            self.peak[0] = self.peak[0].max(l.abs());
            self.peak[1] = self.peak[1].max(r.abs());
            self.sq[0] += l * l;
            self.sq[1] += r * r;
            let m = 0.5 * (l + r);
            self.lp_lo += self.a_lo * (m - self.lp_lo);
            self.lp_hi += self.a_hi * (m - self.lp_hi);
            let (lo, mid, hi) = (self.lp_lo, self.lp_hi - self.lp_lo, m - self.lp_hi);
            self.band_sq[0] += lo * lo;
            self.band_sq[1] += mid * mid;
            self.band_sq[2] += hi * hi;
            self.n += 1;
            if self.n >= self.window {
                let n = f32_from_u32(self.n);
                self.levels.publish(
                    [self.peak[0].min(1.0), self.peak[1].min(1.0)],
                    [(self.sq[0] / n).sqrt(), (self.sq[1] / n).sqrt()],
                    [
                        (self.band_sq[0] / n).sqrt(),
                        (self.band_sq[1] / n).sqrt(),
                        (self.band_sq[2] / n).sqrt(),
                    ],
                );
                self.n = 0;
                self.peak = [0.0; 2];
                self.sq = [0.0; 2];
                self.band_sq = [0.0; 3];
            }
        }
    }
}

pub struct Renderer {
    meter: Meter,
    samples: rtrb::Consumer<u32>,
    markers: rtrb::Consumer<Marker>,
    shared: Arc<Shared>,
    channels: usize,
    gen: u64,
    consumed: u64,
    /// Something has played since the last flush (so an empty ring now is
    /// an underrun, not start-up).
    primed: bool,
}

/// The engine-side ends of the ring.
pub(crate) struct RingWriter {
    pub samples: rtrb::Producer<u32>,
    pub markers: rtrb::Producer<Marker>,
}

/// Create a ring holding `seconds` of audio for `channels` at `rate`.
pub(crate) fn ring(
    rate: u32,
    channels: u16,
    seconds: f32,
    shared: Arc<Shared>,
    meter: MeterKind,
    levels: Arc<Levels>,
) -> (RingWriter, Renderer) {
    let cap = usize_from_f64(f64::from(rate) * f64::from(seconds)) * usize::from(channels);
    let (sp, sc) = rtrb::RingBuffer::new(cap.max(4096));
    let (mp, mc) = rtrb::RingBuffer::new(64);
    let gen = shared.flush_gen.load(Ordering::Acquire);
    shared.render_gen.store(gen, Ordering::Release);
    (
        RingWriter {
            samples: sp,
            markers: mp,
        },
        Renderer {
            meter: Meter::new(meter, rate, levels),
            samples: sc,
            markers: mc,
            shared,
            channels: channels as usize,
            gen,
            consumed: 0,
            primed: false,
        },
    )
}

impl Renderer {
    /// Fill `out` (interleaved 32-bit words, see [`crate::SampleKind`]) with
    /// the next audio, or silence (0 for both kinds).
    pub fn render(&mut self, out: &mut [u32]) {
        #[cfg(debug_assertions)]
        assert_no_alloc::assert_no_alloc(|| self.render_inner(out));
        #[cfg(not(debug_assertions))]
        self.render_inner(out);
    }

    fn render_inner(&mut self, out: &mut [u32]) {
        let s = &*self.shared;

        // Flush requested: drop everything queued before it.
        let want = s.flush_gen.load(Ordering::Acquire);
        if want != self.gen {
            let n = self.samples.slots();
            if let Ok(chunk) = self.samples.read_chunk(n) {
                chunk.commit_all();
            }
            while self.markers.pop().is_ok() {}
            self.gen = want;
            self.consumed = 0;
            self.primed = false;
            s.current_token
                .store(s.flush_token.load(Ordering::Acquire), Ordering::Release);
            s.token_since_frame
                .store(s.frames_played.load(Ordering::Relaxed), Ordering::Release);
            s.drained.store(false, Ordering::Release);
            s.render_gen.store(want, Ordering::Release);
        }

        if s.paused.load(Ordering::Acquire) {
            out.fill(0);
            self.meter.silence();
            return;
        }

        let mut written = 0;
        while written < out.len() {
            // Stop at the next boundary so it is reported on the exact frame.
            let mut limit = out.len() - written;
            if let Ok(m) = self.markers.peek() {
                if m.at_sample <= self.consumed {
                    let m = *m;
                    let _ = self.markers.pop();
                    let frame =
                        s.frames_played.load(Ordering::Relaxed) + (written / self.channels) as u64;
                    s.token_since_frame.store(frame, Ordering::Release);
                    s.current_token.store(m.token, Ordering::Release);
                    continue;
                }
                limit = limit.min(usize_from(m.at_sample - self.consumed));
            }
            let (got, _) = self
                .samples
                .pop_partial_slice(&mut out[written..written + limit]);
            let n = got.len();
            if n == 0 {
                break;
            }
            written += n;
            self.consumed += n as u64;
        }
        // Keep whole frames only, so channels never swap.
        let whole = written - written % self.channels;
        if whole > 0 {
            self.meter.feed(&out[..whole], self.channels);
            self.primed = true;
            s.drained.store(false, Ordering::Release);
        }
        if whole < out.len() {
            out[whole..].fill(0);
            if s.input_done.load(Ordering::Acquire) && self.samples.slots() == 0 {
                s.drained.store(true, Ordering::Release);
            } else if self.primed {
                s.underruns.fetch_add(1, Ordering::Relaxed);
            }
        }
        s.frames_played
            .fetch_add((whole / self.channels) as u64, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::i32_from_f64;

    fn run(kind: MeterKind, word: impl Fn(f32) -> u32) -> LevelSnapshot {
        let levels = Arc::new(Levels::default());
        let shared = Arc::new(Shared::default());
        let (mut w, mut r) = ring(48_000, 2, 0.5, shared, kind, levels.clone());
        // 0.5 amplitude 100 Hz sine on the left, silence on the right.
        for i in 0..9600u16 {
            let x = 0.5 * (2.0 * std::f32::consts::PI * 100.0 * f32::from(i) / 48_000.0).sin();
            w.samples.push(word(x)).unwrap();
            w.samples.push(word(0.0)).unwrap();
        }
        let mut out = vec![0u32; 19200];
        r.render(&mut out);
        levels.snapshot()
    }

    #[test]
    fn meter_reads_float_and_int() {
        for (kind, s) in [
            (MeterKind::Float, run(MeterKind::Float, f32::to_bits)),
            (
                MeterKind::Int,
                run(MeterKind::Int, |x| {
                    i32_from_f64(f64::from(x) * 2_147_483_647.0).cast_unsigned()
                }),
            ),
        ] {
            assert!(s.seq > 0, "{kind:?}");
            assert!((s.peak[0] - 0.5).abs() < 0.01, "{kind:?} {s:?}");
            assert!((s.rms[0] - 0.3536).abs() < 0.01, "{kind:?} {s:?}");
            assert!(s.peak[1] < 1e-6);
            // A 100 Hz tone is bass.
            assert!(s.bands[0] > s.bands[1] && s.bands[0] > s.bands[2], "{s:?}");
        }
        let off = run(MeterKind::Off, f32::to_bits);
        assert!(off.peak.iter().all(|p| p.abs() < f32::EPSILON));
    }
}
