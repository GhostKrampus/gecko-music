//! The real-time side: a lock-free ring buffer and the render function the
//! output backend calls from its audio thread.
//!
//! Rules for everything reachable from [`Renderer::render`]:
//! no allocation, no locks, no syscalls, no logging. It only moves samples
//! out of the ring and updates atomics. In debug builds the body runs inside
//! `assert_no_alloc`, so an allocation aborts with a clear message when the
//! global allocator is `assert_no_alloc::AllocDisabler` (the tests set it).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// A track boundary inside the ring: once `at_sample` samples (counted
/// since the last flush) have been played, track `token` is audible.
#[derive(Debug, Clone, Copy)]
pub struct Marker {
    pub at_sample: u64,
    pub token: u64,
}

/// State shared between the engine thread and the audio thread.
#[derive(Debug, Default)]
pub struct Shared {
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

pub struct Renderer {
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
pub struct RingWriter {
    pub samples: rtrb::Producer<u32>,
    pub markers: rtrb::Producer<Marker>,
}

/// Create a ring holding `seconds` of audio for `channels` at `rate`.
pub fn ring(rate: u32, channels: u16, seconds: f32, shared: Arc<Shared>) -> (RingWriter, Renderer) {
    let cap = (rate as f32 * seconds) as usize * channels as usize;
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
                limit = limit.min((m.at_sample - self.consumed) as usize);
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
