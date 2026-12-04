//! Decoding with Symphonia: FLAC, MP3, AAC/M4A, ALAC, Vorbis, WAV/AIFF PCM,
//! ADPCM, Matroska/WebM containers.
//!
//! Output is interleaved 32-bit words ([`SampleKind`]): integer sources
//! (WAV/AIFF PCM, FLAC, ALAC, `WavPack`) as left-justified `i32`, so 16-, 24-
//! and 32-bit samples pass through exactly; float and lossy sources as `f32`
//! bits. Gapless metadata (encoder delay and padding from LAME/iTunes
//! headers) is honoured, so albums meant to run together do.

use std::sync::Arc;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{
    DecoderOptions, CODEC_TYPE_NULL, CODEC_TYPE_PCM_F32BE, CODEC_TYPE_PCM_F32LE,
    CODEC_TYPE_PCM_F64BE, CODEC_TYPE_PCM_F64LE,
};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::convert::{f64_from_u64, u16_from, usize_from};
use crate::source;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    #[error("could not open {uri}: {source}")]
    Open { uri: String, source: std::io::Error },
    #[error("unsupported or unreadable format: {0}")]
    Format(String),
    #[error("no audio track")]
    NoTrack,
    #[error("stream has no sample rate or channel layout")]
    NoSpec,
    #[error("decoding failed: {0}")]
    Decode(String),
    #[error("seek failed: {0}")]
    Seek(String),
}

/// What the 32-bit words in the pipeline hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SampleKind {
    /// `f32` bits, full scale ±1.0 (lossy and float sources).
    #[default]
    Float,
    /// `i32` left-justified to full 32-bit scale (integer PCM sources).
    /// A 16-bit sample `s` is `s << 16`, a 24-bit one `s << 8`.
    Int,
}

/// Sample format of a decoded stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct StreamSpec {
    pub sample_rate: u32,
    pub channels: u16,
    /// Bits per sample of the source (16, 24, 32), 0 if not known (lossy).
    pub bits_per_sample: u16,
    pub kind: SampleKind,
    /// DSD bit rate of the source (2822400 for DSD64), 0 for PCM sources.
    pub dsd_rate: u32,
}

impl StreamSpec {
    /// DSD carried as `DoP` (bit-exact, needs a bit-perfect integer route).
    #[must_use]
    pub fn is_dop(&self) -> bool {
        self.dsd_rate > 0 && self.kind == SampleKind::Int
    }
}

enum Buf {
    Float(SampleBuffer<f32>),
    Int(SampleBuffer<i32>),
}

/// Opens any supported file: Symphonia for PCM codecs, [`crate::dsd`] for
/// DSF/DFF.
pub struct Decoder(Inner, Option<Segmented>);

/// HLS/DASH: seeks reopen the stream at the right segment.
struct Segmented {
    uri: String,
    resolver: Option<Arc<source::Resolver>>,
}

enum Inner {
    Sym(SymDecoder),
    Dsd(DsdDecoder),
}

use crate::dsd::DsdDecoder;
pub use crate::dsd::DsdOutput;

impl Decoder {
    /// Open `uri` ready to play from the start.
    ///
    /// # Errors
    /// [`DecodeError`] if the source can't be opened or has no supported audio track.
    pub fn open(uri: &str) -> Result<Self, DecodeError> {
        Self::open_with(uri, None)
    }

    /// Like [`Decoder::open`], with `resolver` for package (`gko://`) URIs.
    ///
    /// # Errors
    /// [`DecodeError`] if the source can't be opened or has no supported audio track.
    pub fn open_with(
        uri: &str,
        resolver: Option<Arc<source::Resolver>>,
    ) -> Result<Self, DecodeError> {
        Self::open_at(uri, 0, resolver).map(|(d, _)| d)
    }

    /// Open `uri` ready to play from `ms`; returns where it really starts
    /// (always `ms`, unless the stream can't seek there).
    fn open_at(
        uri: &str,
        ms: u64,
        resolver: Option<Arc<source::Resolver>>,
    ) -> Result<(Self, u64), DecodeError> {
        let opened =
            source::open_at(uri, ms, resolver.as_deref()).map_err(|e| DecodeError::Open {
                uri: source::redact(uri).to_string(),
                source: e,
            })?;
        let mut src = opened.source;
        if !opened.segmented && crate::dsd::sniff(&mut *src) {
            return Ok((Decoder(Inner::Dsd(DsdDecoder::open(src)?), None), 0));
        }
        let mut sym = SymDecoder::open(src, opened.hint.as_deref())?;
        let seg = opened.segmented.then(|| Segmented {
            uri: uri.to_string(),
            resolver,
        });
        let mut at = 0;
        if seg.is_some() && ms > 0 {
            // Decode from the segment start and drop up to the target.
            let lead = ms.saturating_sub(opened.start_ms);
            sym.skip_frames = lead * u64::from(sym.spec.sample_rate) / 1000;
            at = ms;
        }
        Ok((Decoder(Inner::Sym(sym), seg), at))
    }

    #[must_use]
    pub fn spec(&self) -> StreamSpec {
        match &self.0 {
            Inner::Sym(d) => d.spec,
            Inner::Dsd(d) => d.spec(),
        }
    }

    #[must_use]
    pub fn duration_ms(&self) -> Option<u64> {
        match &self.0 {
            Inner::Sym(d) => d.duration_ms(),
            Inner::Dsd(d) => d.duration_ms(),
        }
    }

    /// Append the next chunk of interleaved 32-bit words (see
    /// [`SampleKind`]) to `out`. Returns `Ok(false)` at the end of the stream.
    ///
    /// # Errors
    /// [`DecodeError`] on a read or decode failure that can't be skipped.
    pub fn next_chunk(&mut self, out: &mut Vec<u32>) -> Result<bool, DecodeError> {
        match &mut self.0 {
            Inner::Sym(d) => d.next_chunk(out),
            Inner::Dsd(d) => d.next_chunk(out),
        }
    }

    /// Seek to `ms`. Returns the position actually reached, in ms.
    ///
    /// # Errors
    /// [`DecodeError`] if the stream can't seek there.
    pub fn seek(&mut self, ms: u64) -> Result<u64, DecodeError> {
        if let Some(seg) = &self.1 {
            let (d, at) = Self::open_at(&seg.uri.clone(), ms, seg.resolver.clone())?;
            *self = d;
            return Ok(at);
        }
        match &mut self.0 {
            Inner::Sym(d) => d.seek(ms),
            Inner::Dsd(d) => d.seek(ms),
        }
    }

    #[must_use]
    pub fn is_dsd(&self) -> bool {
        matches!(self.0, Inner::Dsd(_))
    }

    /// DSD only: play as `DoP` or convert to PCM (before the first chunk).
    pub fn set_dsd_output(&mut self, output: DsdOutput) {
        if let Inner::Dsd(d) = &mut self.0 {
            d.set_output(output);
        }
    }

    /// `DoP` marker phase, carried across gapless `DoP` tracks.
    #[must_use]
    pub fn dop_phase(&self) -> Option<usize> {
        match &self.0 {
            Inner::Dsd(d) if d.output() == DsdOutput::Dop => Some(d.dop_phase()),
            _ => None,
        }
    }

    pub fn set_dop_phase(&mut self, phase: usize) {
        if let Inner::Dsd(d) = &mut self.0 {
            d.set_dop_phase(phase);
        }
    }
}

struct SymDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::Decoder>,
    track_id: u32,
    spec: StreamSpec,
    /// Total frames after gapless trimming, if the container says.
    total_frames: Option<u64>,
    buf: Option<Buf>,
    /// Frames still to drop after an accurate seek landed early.
    skip_frames: u64,
}

impl SymDecoder {
    fn open(
        src: Box<dyn symphonia::core::io::MediaSource>,
        ext: Option<&str>,
    ) -> Result<Self, DecodeError> {
        let mss = MediaSourceStream::new(src, MediaSourceStreamOptions::default());
        let mut hint = Hint::new();
        if let Some(ext) = ext {
            hint.with_extension(ext);
        }
        let opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let probed = symphonia::default::get_probe()
            .format(&hint, mss, &opts, &MetadataOptions::default())
            .map_err(|e| DecodeError::Format(e.to_string()))?;
        let format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or(DecodeError::NoTrack)?;
        let params = track.codec_params.clone();
        let track_id = track.id;
        let decoder = symphonia::default::get_codecs()
            .make(&params, &DecoderOptions::default())
            .map_err(|e| DecodeError::Format(e.to_string()))?;
        let sample_rate = params.sample_rate.ok_or(DecodeError::NoSpec)?;
        // Some decoders only learn the layout from the first packet; fall
        // back to stereo and correct it then.
        let channels = params.channels.map_or(2, |c| u16_from(c.count()));
        let float_pcm = [
            CODEC_TYPE_PCM_F32LE,
            CODEC_TYPE_PCM_F32BE,
            CODEC_TYPE_PCM_F64LE,
            CODEC_TYPE_PCM_F64BE,
        ]
        .contains(&params.codec);
        // Lossless integer codecs report their bit depth; lossy ones do not.
        let kind = match params.bits_per_sample {
            Some(b) if b > 0 && !float_pcm => SampleKind::Int,
            _ => SampleKind::Float,
        };
        let total_frames = params.n_frames.map(|n| {
            n.saturating_sub(u64::from(params.delay.unwrap_or(0)))
                .saturating_sub(u64::from(params.padding.unwrap_or(0)))
        });
        Ok(SymDecoder {
            format,
            decoder,
            track_id,
            spec: StreamSpec {
                sample_rate,
                channels,
                bits_per_sample: params
                    .bits_per_sample
                    .and_then(|b| u16::try_from(b).ok())
                    .unwrap_or(0),
                kind,
                dsd_rate: 0,
            },
            total_frames,
            buf: None,
            skip_frames: 0,
        })
    }

    fn duration_ms(&self) -> Option<u64> {
        self.total_frames
            .map(|f| f * 1000 / u64::from(self.spec.sample_rate.max(1)))
    }

    fn next_chunk(&mut self, out: &mut Vec<u32>) -> Result<bool, DecodeError> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false)
                }
                Err(SymError::ResetRequired) => {
                    // A chained stream changed parameters; treat as the end.
                    return Ok(false);
                }
                Err(e) => return Err(DecodeError::Decode(e.to_string())),
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                // A corrupt packet: skip it rather than stop the track.
                Err(SymError::DecodeError(e)) => {
                    log::warn!("skipping bad packet: {e}");
                    continue;
                }
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false)
                }
                Err(e) => return Err(DecodeError::Decode(e.to_string())),
            };
            let spec = *decoded.spec();
            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }
            let channels = spec.channels.count();
            self.spec.channels = u16_from(channels);
            let fits = match &self.buf {
                Some(Buf::Float(b)) => {
                    self.spec.kind == SampleKind::Float && b.capacity() >= frames * channels
                }
                Some(Buf::Int(b)) => {
                    self.spec.kind == SampleKind::Int && b.capacity() >= frames * channels
                }
                None => false,
            };
            if !fits {
                self.buf = None;
            }
            let kind = self.spec.kind;
            let buf = self.buf.get_or_insert_with(|| {
                let cap = decoded.capacity() as u64;
                match kind {
                    SampleKind::Float => Buf::Float(SampleBuffer::new(cap, spec)),
                    SampleKind::Int => Buf::Int(SampleBuffer::new(cap, spec)),
                }
            });

            // Gapless: some decoders (MP3) trim delay/padding themselves.
            // If this one did not, the packet is longer than its duration
            // by exactly the trim amounts, so trim here.
            let (mut start, mut end) = (0usize, frames);
            let trim_start = packet.trim_start() as usize;
            let trim_end = packet.trim_end() as usize;
            if (trim_start > 0 || trim_end > 0)
                && frames as u64 == packet.dur() + (trim_start + trim_end) as u64
            {
                start = trim_start;
                end = frames - trim_end;
            }
            // Drop frames before the requested seek point.
            if self.skip_frames > 0 {
                let drop = usize_from(self.skip_frames).min(end - start);
                start += drop;
                self.skip_frames -= drop as u64;
            }
            if start < end {
                let range = start * channels..end * channels;
                match buf {
                    Buf::Float(b) => {
                        b.copy_interleaved_ref(decoded);
                        out.extend(b.samples()[range].iter().map(|s| s.to_bits()));
                    }
                    Buf::Int(b) => {
                        b.copy_interleaved_ref(decoded);
                        out.extend(b.samples()[range].iter().map(|&s| s.cast_unsigned()));
                    }
                }
                return Ok(true);
            }
        }
    }

    fn seek(&mut self, ms: u64) -> Result<u64, DecodeError> {
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time: Time::new(ms / 1000, f64_from_u64(ms % 1000) / 1000.0),
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| DecodeError::Seek(e.to_string()))?;
        self.decoder.reset();
        // Timestamps are in the track's time base, which for audio is frames.
        self.skip_frames = seeked.required_ts.saturating_sub(seeked.actual_ts);
        Ok(ms)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Write a 16-bit PCM WAV file of a phase-continuous sine.
    pub(crate) fn write_wav(path: &std::path::Path, rate: u32, frames: u32, start_frame: u32) {
        crate::testalbum::write_sine_wav(path, rate, 2, frames, start_frame, 440.0).unwrap();
    }

    #[test]
    fn decodes_wav_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 44_100, 44_100, 0);
        let mut d = Decoder::open(path.to_str().unwrap()).unwrap();
        assert_eq!(
            d.spec(),
            StreamSpec {
                sample_rate: 44_100,
                channels: 2,
                bits_per_sample: 16,
                kind: SampleKind::Int,
                dsd_rate: 0,
            }
        );
        assert_eq!(d.duration_ms(), Some(1000));
        let mut out = Vec::new();
        while d.next_chunk(&mut out).unwrap() {}
        assert_eq!(out.len(), 44_100 * 2);
    }

    #[test]
    fn seeks_accurately() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 48_000, 96_000, 0);
        let mut d = Decoder::open(path.to_str().unwrap()).unwrap();
        d.seek(500).unwrap();
        let mut out = Vec::new();
        while d.next_chunk(&mut out).unwrap() {}
        assert_eq!(out.len(), (96_000 - 24_000) * 2);
    }

    #[test]
    fn missing_file_is_an_open_error() {
        assert!(matches!(
            Decoder::open("/nonexistent/x.flac"),
            Err(DecodeError::Open { .. })
        ));
    }
}
