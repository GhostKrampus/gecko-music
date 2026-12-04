//! DSD playback: DSF and DSDIFF (DFF) files at any DSD rate (DSD64 to
//! DSD512 and beyond, 44.1 and 48 kHz families).
//!
//! Two ways out, chosen per track before it opens ([`DsdOutput`]):
//!
//! * **`DoP`** (DSD over PCM, v1.1): the 1-bit stream is packed 16 bits per
//!   channel per frame into 24-bit words marked 0x05/0xFA, at DSD rate / 16
//!   (DSD64: 176.4 kHz). A DoP-capable DAC sees the markers and plays native
//!   DSD. Only valid on a bit-perfect integer route: any volume, mixing or
//!   resampling turns it into noise, so the engine uses it only when the
//!   route policy reports bit-perfect.
//! * **PCM**: a linear-phase FIR low-pass (windowed sinc, 30 kHz) decimates
//!   to 4x the base rate (176.4 or 192 kHz) as 32-bit float. Works on any
//!   output. Unity gain: full DSD modulation is ±1.0 (SACD content peaks
//!   near -6 dB, so it never clips).
//!
//! DST-compressed DFF is not supported (it is rare outside SACD rips).

use std::io::{self, Read, Seek, SeekFrom};

use symphonia::core::io::MediaSource;

use crate::convert::{f32_from_f64, f64_from, u16_from, usize_from};
use crate::decode::{DecodeError, SampleKind, StreamSpec};

/// The DSD idle pattern: equal ones and zeros, i.e. silence.
pub const DSD_SILENCE: u8 = 0x69;

/// `DoP` marker bytes; consecutive frames alternate.
pub const DOP_MARKERS: [u8; 2] = [0x05, 0xFA];

/// Bytes per channel read at a time from DFF (DSF reads whole blocks).
const DFF_CHUNK: usize = 4096;

/// FIR cutoff for DSD to PCM.
const PCM_CUTOFF_HZ: f64 = 30_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DsdOutput {
    Dop,
    Pcm,
}

enum Layout {
    /// Block-interleaved: `block` bytes of channel 0, then channel 1, ...
    Dsf { block: usize, lsb_first: bool },
    /// Byte-interleaved, MSB first.
    Dff,
}

/// Does this look like a DSD file? Checks the magic and rewinds.
pub fn sniff(src: &mut dyn MediaSource) -> bool {
    let mut magic = [0u8; 4];
    let ok = src.read_exact(&mut magic).is_ok();
    let _ = src.seek(SeekFrom::Start(0));
    ok && (&magic == b"DSD " || &magic == b"FRM8")
}

pub struct DsdDecoder {
    src: Box<dyn MediaSource>,
    layout: Layout,
    channels: usize,
    dsd_rate: u32,
    data_start: u64,
    /// DSD bytes per channel in the file.
    total_bytes: u64,
    /// Index (per channel) of the next byte `fill` reads.
    pos: u64,
    /// Bytes to drop from the next fill (DSF seeks land mid-block).
    skip: usize,
    raw: Vec<u8>,
    /// Per-channel MSB-first bytes from the last fill.
    chans: Vec<Vec<u8>>,
    output: DsdOutput,
    /// Index into [`DOP_MARKERS`] for the next frame.
    dop_phase: usize,
    pcm: Option<PcmFilter>,
    /// PCM frames to drop after a seek (filter warm-up).
    discard_frames: usize,
}

impl DsdDecoder {
    /// Read a DSF or DFF header from `src`.
    ///
    /// # Errors
    /// [`DecodeError`] if the file isn't a valid DSF or DFF.
    pub fn open(mut src: Box<dyn MediaSource>) -> Result<Self, DecodeError> {
        let mut magic = [0u8; 4];
        src.read_exact(&mut magic).map_err(fmt_err)?;
        let h = match &magic {
            b"DSD " => parse_dsf(&mut src)?,
            b"FRM8" => parse_dff(&mut src)?,
            _ => return Err(DecodeError::Format("not a DSD file".into())),
        };
        if h.channels == 0 || h.dsd_rate < 1_000_000 || h.dsd_rate % 8 != 0 {
            return Err(DecodeError::Format(format!(
                "unsupported DSD stream: {} channels at {} Hz",
                h.channels, h.dsd_rate
            )));
        }
        src.seek(SeekFrom::Start(h.data_start)).map_err(fmt_err)?;
        let mut d = DsdDecoder {
            src,
            layout: h.layout,
            channels: h.channels,
            dsd_rate: h.dsd_rate,
            data_start: h.data_start,
            total_bytes: h.total_bytes,
            pos: 0,
            skip: 0,
            raw: Vec::new(),
            chans: vec![Vec::new(); h.channels],
            output: DsdOutput::Pcm,
            dop_phase: 0,
            pcm: None,
            discard_frames: 0,
        };
        d.set_output(DsdOutput::Pcm);
        Ok(d)
    }

    /// Choose `DoP` or PCM. Call before the first `next_chunk`.
    pub fn set_output(&mut self, output: DsdOutput) {
        self.output = output;
        self.pcm = match output {
            DsdOutput::Dop => None,
            DsdOutput::Pcm => Some(PcmFilter::new(self.dsd_rate, self.channels)),
        };
    }

    #[must_use]
    pub fn output(&self) -> DsdOutput {
        self.output
    }

    #[must_use]
    pub fn dsd_rate(&self) -> u32 {
        self.dsd_rate
    }

    /// Continue the `DoP` marker sequence from the previous track, so a DAC
    /// never sees two equal markers in a row at a gapless boundary.
    pub fn set_dop_phase(&mut self, phase: usize) {
        self.dop_phase = phase % 2;
    }

    #[must_use]
    pub fn dop_phase(&self) -> usize {
        self.dop_phase
    }

    #[must_use]
    pub fn spec(&self) -> StreamSpec {
        match &self.pcm {
            None => StreamSpec {
                sample_rate: self.dsd_rate / 16,
                channels: u16_from(self.channels),
                bits_per_sample: 24,
                kind: SampleKind::Int,
                dsd_rate: self.dsd_rate,
            },
            Some(f) => StreamSpec {
                sample_rate: f.out_rate,
                channels: u16_from(self.channels),
                bits_per_sample: 0,
                kind: SampleKind::Float,
                dsd_rate: self.dsd_rate,
            },
        }
    }

    #[must_use]
    pub fn duration_ms(&self) -> Option<u64> {
        Some(self.total_bytes * 8 * 1000 / u64::from(self.dsd_rate))
    }

    /// Read the next stretch of DSD into `chans`. Returns bytes per channel.
    fn fill(&mut self) -> io::Result<usize> {
        if self.pos >= self.total_bytes {
            return Ok(0);
        }
        let ch = self.channels;
        let (n, start) = match self.layout {
            Layout::Dsf { block, lsb_first } => {
                self.raw.resize(block * ch, 0);
                read_full(&mut *self.src, &mut self.raw)?;
                let block_start = self.pos - self.skip as u64;
                let valid = usize_from(self.total_bytes - block_start).min(block);
                for (c, out) in self.chans.iter_mut().enumerate() {
                    out.clear();
                    let src = &self.raw[c * block..c * block + valid];
                    if lsb_first {
                        out.extend(src.iter().map(|b| b.reverse_bits()));
                    } else {
                        out.extend_from_slice(src);
                    }
                }
                (valid, std::mem::take(&mut self.skip))
            }
            Layout::Dff => {
                let want = usize_from(self.total_bytes - self.pos).min(DFF_CHUNK);
                self.raw.resize(want * ch, 0);
                read_full(&mut *self.src, &mut self.raw)?;
                for (c, out) in self.chans.iter_mut().enumerate() {
                    out.clear();
                    out.extend(self.raw.iter().skip(c).step_by(ch).copied());
                }
                (want, 0)
            }
        };
        if start > 0 {
            for out in &mut self.chans {
                out.drain(..start.min(out.len()));
            }
        }
        let got = n.saturating_sub(start);
        self.pos += got as u64;
        Ok(got)
    }

    /// Append the next chunk of interleaved words to `out` (Int `DoP` words or
    /// Float PCM, see [`Self::spec`]). Returns `Ok(false)` at the end.
    ///
    /// # Errors
    /// [`DecodeError`] on a read failure.
    pub fn next_chunk(&mut self, out: &mut Vec<u32>) -> Result<bool, DecodeError> {
        loop {
            let n = self
                .fill()
                .map_err(|e| DecodeError::Decode(e.to_string()))?;
            if n == 0 {
                return Ok(false);
            }
            let before = out.len();
            match &mut self.pcm {
                None => {
                    // An odd last byte is padded with DSD silence.
                    let frames = n.div_ceil(2);
                    out.reserve(frames * self.channels);
                    for f in 0..frames {
                        let marker = u32::from(DOP_MARKERS[self.dop_phase]);
                        self.dop_phase ^= 1;
                        for c in &self.chans {
                            let b0 = u32::from(c[2 * f]);
                            let b1 = u32::from(c.get(2 * f + 1).copied().unwrap_or(DSD_SILENCE));
                            out.push((marker << 24) | (b0 << 16) | (b1 << 8));
                        }
                    }
                }
                Some(f) => {
                    let start = out.len();
                    f.process(&self.chans, n, out);
                    if self.discard_frames > 0 {
                        let have = (out.len() - start) / self.channels;
                        let drop = have.min(self.discard_frames);
                        out.drain(start..start + drop * self.channels);
                        self.discard_frames -= drop;
                    }
                }
            }
            if out.len() > before {
                return Ok(true);
            }
        }
    }

    /// Seek to `ms`. Returns the position reached, in ms.
    ///
    /// # Errors
    /// [`DecodeError`] if the source can't seek.
    pub fn seek(&mut self, ms: u64) -> Result<u64, DecodeError> {
        let byte_rate = u64::from(self.dsd_rate / 8);
        let mut target = (ms * byte_rate / 1000).min(self.total_bytes);
        // DoP frames are byte pairs.
        target -= target % 2;
        // PCM: start a filter length early and drop the warm-up output.
        let mut start = target;
        if let Some(f) = &mut self.pcm {
            let pre = (f.len as u64).min(target);
            start = target - pre;
            start -= start % f.step as u64;
            self.discard_frames = usize_from((target - start) / f.step as u64);
            f.reset();
        }
        let offset = match self.layout {
            Layout::Dsf { block, .. } => {
                let group = start / block as u64;
                self.skip = usize_from(start % block as u64);
                self.data_start + group * (block * self.channels) as u64
            }
            Layout::Dff => self.data_start + start * self.channels as u64,
        };
        self.src
            .seek(SeekFrom::Start(offset))
            .map_err(|e| DecodeError::Seek(e.to_string()))?;
        self.pos = start;
        Ok(target * 1000 / byte_rate)
    }
}

/// DSD to PCM: a symmetric FIR applied a byte (8 DSD bits) at a time through
/// per-position lookup tables, producing one output frame every `step`
/// bytes.
struct PcmFilter {
    out_rate: u32,
    /// Filter length in bytes.
    len: usize,
    /// Bytes per output sample.
    step: usize,
    /// `table[j * 256 + b]`: the filter's response to byte `b` at window
    /// position `j`.
    table: Vec<f32>,
    /// Per channel, a doubled ring so each window is one contiguous slice.
    hist: Vec<Vec<u8>>,
    idx: usize,
    phase: usize,
}

impl PcmFilter {
    fn new(dsd_rate: u32, channels: usize) -> Self {
        let base = if dsd_rate.is_multiple_of(44_100) {
            44_100
        } else {
            48_000
        };
        let out_rate = base * 4;
        let decim_bits = (dsd_rate / out_rate).max(8); // DSD bits per output
        let decim = decim_bits as usize;
        let step = decim / 8;
        // About 32 output periods long, capped for DSD512+.
        let taps = (decim * 32).min(2048);
        let len = taps / 8;
        let fc = PCM_CUTOFF_HZ / f64::from(dsd_rate);
        let span = f64_from(taps) - 1.0;
        let mid = span / 2.0;
        let mut h: Vec<f64> = (0..taps)
            .map(|n| {
                let x = f64_from(n) - mid;
                let sinc = if x == 0.0 {
                    2.0 * fc
                } else {
                    (std::f64::consts::TAU * fc * x).sin() / (std::f64::consts::PI * x)
                };
                // Blackman window.
                let a = std::f64::consts::TAU * f64_from(n) / span;
                sinc * (0.42 - 0.5 * a.cos() + 0.08 * (2.0 * a).cos())
            })
            .collect();
        let sum: f64 = h.iter().sum();
        for v in &mut h {
            *v /= sum;
        }
        let mut table = vec![0f32; len * 256];
        for j in 0..len {
            for b in 0..256usize {
                let mut acc = 0.0;
                for k in 0..8 {
                    let bit = (b >> (7 - k)) & 1;
                    acc += h[j * 8 + k] * if bit == 1 { 1.0 } else { -1.0 };
                }
                table[j * 256 + b] = f32_from_f64(acc);
            }
        }
        PcmFilter {
            out_rate: dsd_rate / decim_bits,
            len,
            step,
            table,
            hist: vec![vec![DSD_SILENCE; 2 * len]; channels],
            idx: 0,
            phase: 0,
        }
    }

    fn reset(&mut self) {
        self.hist.iter_mut().for_each(|h| h.fill(DSD_SILENCE));
        self.idx = 0;
        self.phase = 0;
    }

    fn process(&mut self, chans: &[Vec<u8>], n: usize, out: &mut Vec<u32>) {
        out.reserve(n / self.step * chans.len() + chans.len());
        for i in 0..n {
            for (c, h) in chans.iter().zip(self.hist.iter_mut()) {
                let b = c[i];
                h[self.idx] = b;
                h[self.idx + self.len] = b;
            }
            self.idx = (self.idx + 1) % self.len;
            self.phase += 1;
            if self.phase == self.step {
                self.phase = 0;
                for h in &self.hist {
                    let w = &h[self.idx..self.idx + self.len];
                    let mut acc = 0f32;
                    for (j, &b) in w.iter().enumerate() {
                        acc += self.table[j * 256 + b as usize];
                    }
                    out.push(acc.to_bits());
                }
            }
        }
    }
}

struct Header {
    layout: Layout,
    channels: usize,
    dsd_rate: u32,
    data_start: u64,
    total_bytes: u64,
}

fn fmt_err(e: impl std::fmt::Display) -> DecodeError {
    DecodeError::Format(format!("bad DSD header: {e}"))
}

fn read_full(src: &mut dyn MediaSource, buf: &mut [u8]) -> io::Result<()> {
    let mut got = 0;
    while got < buf.len() {
        match src.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    // A short last block: the rest is silence.
    buf[got..].fill(DSD_SILENCE);
    Ok(())
}

// Header fields are read from fixed-size arrays, so the slices are always
// long enough; a short one reads as 0.
fn u32le(b: &[u8]) -> u32 {
    b.first_chunk().map_or(0, |a| u32::from_le_bytes(*a))
}
fn u64le(b: &[u8]) -> u64 {
    b.first_chunk().map_or(0, |a| u64::from_le_bytes(*a))
}
fn u64be(b: &[u8]) -> u64 {
    b.first_chunk().map_or(0, |a| u64::from_be_bytes(*a))
}

/// DSF (Sony): little-endian; "DSD " chunk, "fmt " chunk, "data" chunk.
fn parse_dsf(src: &mut Box<dyn MediaSource>) -> Result<Header, DecodeError> {
    let mut dsd = [0u8; 24];
    src.read_exact(&mut dsd).map_err(fmt_err)?;
    let dsd_size = u64le(&dsd[0..]);
    src.seek(SeekFrom::Start(dsd_size)).map_err(fmt_err)?;
    let mut fmt = [0u8; 52];
    src.read_exact(&mut fmt).map_err(fmt_err)?;
    if &fmt[0..4] != b"fmt " {
        return Err(DecodeError::Format("DSF without fmt chunk".into()));
    }
    let fmt_size = u64le(&fmt[4..]);
    let format_id = u32le(&fmt[16..]);
    let channels = u32le(&fmt[24..]) as usize;
    let dsd_rate = u32le(&fmt[28..]);
    let bits = u32le(&fmt[32..]);
    let samples = u64le(&fmt[36..]);
    let block = u32le(&fmt[44..]) as usize;
    if format_id != 0 {
        return Err(DecodeError::Format("unsupported DSF format".into()));
    }
    if block == 0 || block > 1 << 20 {
        return Err(DecodeError::Format("bad DSF block size".into()));
    }
    let data_at = dsd_size + fmt_size;
    src.seek(SeekFrom::Start(data_at)).map_err(fmt_err)?;
    let mut data = [0u8; 12];
    src.read_exact(&mut data).map_err(fmt_err)?;
    if &data[0..4] != b"data" {
        return Err(DecodeError::Format("DSF without data chunk".into()));
    }
    Ok(Header {
        layout: Layout::Dsf {
            block,
            lsb_first: bits == 1,
        },
        channels,
        dsd_rate,
        data_start: data_at + 12,
        total_bytes: samples.div_ceil(8),
    })
}

/// DSDIFF (Philips): big-endian IFF; FRM8/"DSD " form with PROP/SND (FS,
/// CHNL, CMPR) and a "DSD " sound data chunk.
fn parse_dff(src: &mut Box<dyn MediaSource>) -> Result<Header, DecodeError> {
    let mut head = [0u8; 12];
    src.read_exact(&mut head).map_err(fmt_err)?;
    if &head[8..12] != b"DSD " {
        return Err(DecodeError::Format("not a DSDIFF DSD file".into()));
    }
    let form_end = 12 + u64be(&head[0..]);
    let mut at = 16u64;
    let (mut rate, mut channels) = (0u32, 0usize);
    while at + 12 <= form_end {
        src.seek(SeekFrom::Start(at)).map_err(fmt_err)?;
        let mut ck = [0u8; 12];
        src.read_exact(&mut ck).map_err(fmt_err)?;
        let size = u64be(&ck[4..]);
        let body = at + 12;
        match &ck[0..4] {
            b"PROP" => {
                let mut sub = body + 4; // skip "SND "
                while sub + 12 <= body + size {
                    src.seek(SeekFrom::Start(sub)).map_err(fmt_err)?;
                    let mut sc = [0u8; 12];
                    src.read_exact(&mut sc).map_err(fmt_err)?;
                    let sub_size = u64be(&sc[4..]);
                    let mut v = [0u8; 4];
                    match &sc[0..4] {
                        b"FS  " => {
                            src.read_exact(&mut v).map_err(fmt_err)?;
                            rate = u32::from_be_bytes(v);
                        }
                        b"CHNL" => {
                            src.read_exact(&mut v[..2]).map_err(fmt_err)?;
                            channels = u16::from_be_bytes([v[0], v[1]]) as usize;
                        }
                        b"CMPR" => {
                            src.read_exact(&mut v).map_err(fmt_err)?;
                            if &v != b"DSD " {
                                return Err(DecodeError::Format(
                                    "DST-compressed DFF is not supported".into(),
                                ));
                            }
                        }
                        _ => {}
                    }
                    sub += 12 + sub_size + sub_size % 2;
                }
            }
            b"DSD " => {
                if channels == 0 || rate == 0 {
                    return Err(DecodeError::Format("DFF sound data before PROP".into()));
                }
                return Ok(Header {
                    layout: Layout::Dff,
                    channels,
                    dsd_rate: rate,
                    data_start: body,
                    total_bytes: size / channels as u64,
                });
            }
            b"DST " => {
                return Err(DecodeError::Format(
                    "DST-compressed DFF is not supported".into(),
                ))
            }
            _ => {}
        }
        at = body + size + size % 2;
    }
    Err(DecodeError::Format("DFF without sound data".into()))
}

/// Test signal writers: a sigma-delta modulated sine as DSF or DFF.
pub mod testfiles {
    use std::io::{self, Write};
    use std::path::Path;

    /// MSB-first DSD bytes per channel: a 2nd-order sigma-delta sine at
    /// `amp` (of full modulation).
    #[must_use]
    pub fn modulate(dsd_rate: u32, bytes: usize, freq: f64, amp: f64) -> Vec<u8> {
        let (mut i1, mut i2, mut y) = (0.0f64, 0.0f64, 0.0f64);
        let mut out = Vec::with_capacity(bytes);
        for n in 0..bytes {
            let mut byte = 0u8;
            for k in 0..8 {
                let t = crate::convert::f64_from(n * 8 + k) / f64::from(dsd_rate);
                let x = amp * (std::f64::consts::TAU * freq * t).sin();
                i1 += x - y;
                i2 += i1 - y;
                y = if i2 >= 0.0 { 1.0 } else { -1.0 };
                if y > 0.0 {
                    byte |= 0x80 >> k;
                }
            }
            out.push(byte);
        }
        out
    }

    /// Write a stereo DSF (LSB first, 4096-byte blocks) of `bytes` per
    /// channel; returns the MSB-first bytes written (same for both channels).
    ///
    /// # Errors
    /// If the file can't be written.
    pub fn write_dsf(path: &Path, dsd_rate: u32, bytes: usize, freq: f64) -> io::Result<Vec<u8>> {
        let block = 4096usize;
        let msb = modulate(dsd_rate, bytes, freq, 0.5);
        let groups = bytes.div_ceil(block);
        let data_len = (groups * block * 2) as u64;
        let mut f = Vec::new();
        f.extend_from_slice(b"DSD ");
        f.extend_from_slice(&28u64.to_le_bytes());
        f.extend_from_slice(&(28 + 52 + 12 + data_len).to_le_bytes());
        f.extend_from_slice(&0u64.to_le_bytes());
        f.extend_from_slice(b"fmt ");
        f.extend_from_slice(&52u64.to_le_bytes());
        for v in [1u32, 0, 2, 2, dsd_rate, 1] {
            f.extend_from_slice(&v.to_le_bytes());
        }
        f.extend_from_slice(&(bytes as u64 * 8).to_le_bytes());
        f.extend_from_slice(&4096u32.to_le_bytes());
        f.extend_from_slice(&0u32.to_le_bytes());
        f.extend_from_slice(b"data");
        f.extend_from_slice(&(12 + data_len).to_le_bytes());
        for g in 0..groups {
            for _ch in 0..2 {
                for i in 0..block {
                    let b = msb.get(g * block + i).copied().unwrap_or(0);
                    f.push(b.reverse_bits());
                }
            }
        }
        std::fs::File::create(path)?.write_all(&f)?;
        Ok(msb)
    }

    /// Write a stereo uncompressed DFF; returns the MSB-first bytes.
    ///
    /// # Errors
    /// If the file can't be written.
    pub fn write_dff(path: &Path, dsd_rate: u32, bytes: usize, freq: f64) -> io::Result<Vec<u8>> {
        let msb = modulate(dsd_rate, bytes, freq, 0.5);
        let mut prop = Vec::new();
        prop.extend_from_slice(b"SND ");
        prop.extend_from_slice(b"FS  ");
        prop.extend_from_slice(&4u64.to_be_bytes());
        prop.extend_from_slice(&dsd_rate.to_be_bytes());
        prop.extend_from_slice(b"CHNL");
        prop.extend_from_slice(&10u64.to_be_bytes());
        prop.extend_from_slice(&2u16.to_be_bytes());
        prop.extend_from_slice(b"SLFTSRGT");
        prop.extend_from_slice(b"CMPR");
        prop.extend_from_slice(&20u64.to_be_bytes());
        prop.extend_from_slice(b"DSD ");
        prop.push(14);
        prop.extend_from_slice(b"not compressed\0"); // 4 + 1 + 15 = 20
        let sound_len = (bytes * 2) as u64;
        let mut body = Vec::new();
        body.extend_from_slice(b"DSD ");
        body.extend_from_slice(b"FVER");
        body.extend_from_slice(&4u64.to_be_bytes());
        body.extend_from_slice(&0x0105_0000u32.to_be_bytes());
        body.extend_from_slice(b"PROP");
        body.extend_from_slice(&(prop.len() as u64).to_be_bytes());
        body.extend_from_slice(&prop);
        body.extend_from_slice(b"DSD ");
        body.extend_from_slice(&sound_len.to_be_bytes());
        for &b in &msb {
            body.push(b);
            body.push(b);
        }
        let mut f = Vec::new();
        f.extend_from_slice(b"FRM8");
        f.extend_from_slice(&(body.len() as u64).to_be_bytes());
        f.extend_from_slice(&body);
        std::fs::File::create(path)?.write_all(&f)?;
        Ok(msb)
    }
}

#[cfg(test)]
mod tests {
    use super::testfiles::*;
    use super::*;

    const DSD64: u32 = 2_822_400;

    fn open(path: &std::path::Path) -> DsdDecoder {
        let src = crate::source::open_at(path.to_str().unwrap(), 0, None)
            .unwrap()
            .source;
        DsdDecoder::open(src).unwrap()
    }

    fn all(d: &mut DsdDecoder) -> Vec<u32> {
        let mut out = Vec::new();
        while d.next_chunk(&mut out).unwrap() {}
        out
    }

    /// Unpack `DoP` words back to the DSD bytes of channel 0 and check the
    /// markers alternate.
    fn undop(words: &[u32], channels: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut last = None;
        for frame in words.chunks_exact(channels) {
            let [marker, hi, lo, _] = frame[0].to_be_bytes();
            assert!(DOP_MARKERS.contains(&marker));
            assert_ne!(Some(marker), last, "markers must alternate");
            last = Some(marker);
            assert!(frame
                .iter()
                .all(|w| w.to_be_bytes()[0] == marker && w.trailing_zeros() >= 8));
            bytes.push(hi);
            bytes.push(lo);
        }
        bytes
    }

    #[test]
    fn dsf_dop_is_bit_exact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.dsf");
        let bytes = 10_000; // not a whole number of blocks
        let msb = write_dsf(&path, DSD64, bytes, 1_000.0).unwrap();
        let mut d = open(&path);
        d.set_output(DsdOutput::Dop);
        let s = d.spec();
        assert_eq!(
            (s.sample_rate, s.bits_per_sample, s.kind),
            (176_400, 24, SampleKind::Int)
        );
        assert_eq!(s.dsd_rate, DSD64);
        let words = all(&mut d);
        assert_eq!(undop(&words, 2), msb);
    }

    #[test]
    fn dff_dop_is_bit_exact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.dff");
        let msb = write_dff(&path, DSD64 * 2, 9_000, 1_000.0).unwrap();
        let mut d = open(&path);
        d.set_output(DsdOutput::Dop);
        assert_eq!(d.spec().sample_rate, 352_800);
        assert_eq!(undop(&all(&mut d), 2), msb);
    }

    #[test]
    fn pcm_conversion_recovers_the_sine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.dsf");
        let bytes = DSD64 as usize / 8 / 4; // 0.25 s
        write_dsf(&path, DSD64, bytes, 1_000.0).unwrap();
        let mut d = open(&path);
        let s = d.spec();
        assert_eq!((s.sample_rate, s.kind), (176_400, SampleKind::Float));
        let words = all(&mut d);
        let left: Vec<f64> = words
            .iter()
            .step_by(2)
            .map(|&w| f64::from(f32::from_bits(w)))
            .collect();
        assert_eq!(left.len(), bytes / 2);
        // Skip the filter's start-up, then fit the 1 kHz sine: amplitude
        // 0.5 and a small residual (DSD noise above 30 kHz is filtered out).
        let body = &left[2_000..left.len() - 2_000];
        let (mut sc, mut cc) = (0.0, 0.0);
        for (i, v) in body.iter().enumerate() {
            let t = f64_from(i + 2_000) / 176_400.0;
            let a = std::f64::consts::TAU * 1_000.0 * t;
            sc += v * a.sin();
            cc += v * a.cos();
        }
        let n = f64_from(body.len());
        let amp = 2.0 * (sc * sc + cc * cc).sqrt() / n;
        assert!((amp - 0.5).abs() < 0.01, "amplitude {amp}");
        let phase = cc.atan2(sc);
        let mut err = 0.0;
        for (i, v) in body.iter().enumerate() {
            let t = f64_from(i + 2_000) / 176_400.0;
            let fit = amp * (std::f64::consts::TAU * 1_000.0 * t + phase).sin();
            err += (v - fit).powi(2);
        }
        let snr_db = 10.0 * ((amp * amp / 2.0) / (err / n)).log10();
        assert!(snr_db > 60.0, "SNR {snr_db:.1} dB");
    }

    #[test]
    fn seek_lands_on_time_in_both_modes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.dsf");
        let bytes = DSD64 as usize / 8; // 1 s
        let msb = write_dsf(&path, DSD64, bytes, 1_000.0).unwrap();
        let mut d = open(&path);
        d.set_output(DsdOutput::Dop);
        assert_eq!(d.duration_ms(), Some(1000));
        d.seek(500).unwrap();
        let got = undop(&all(&mut d), 2);
        assert_eq!(got, msb[bytes / 2..]);

        let mut d = open(&path);
        d.seek(500).unwrap();
        let frames = all(&mut d).len() / 2;
        assert!(
            (88_190..=88_210).contains(&frames),
            "{frames} frames after seek"
        );
    }
}
