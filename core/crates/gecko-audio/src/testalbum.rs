//! A generated gapless test album: one continuous tone split across several
//! WAV files. Played gaplessly it sounds like a single unbroken note; any gap
//! or misaligned sample at a track change is heard as a click.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Write a 16-bit PCM WAV of a sine whose phase continues from
/// `start_frame`, so consecutive files join without a discontinuity.
///
/// # Errors
/// If the file can't be written.
pub fn write_sine_wav(
    path: &Path,
    rate: u32,
    channels: u16,
    frames: u32,
    start_frame: u32,
    freq: f64,
) -> io::Result<()> {
    write_sine_wav_bits(path, rate, channels, 16, frames, start_frame, freq)
}

/// [`write_sine_wav`] with 16-, 24- or 32-bit integer samples.
///
/// # Errors
/// If `bits` is not 16, 24 or 32, or the file can't be written.
pub fn write_sine_wav_bits(
    path: &Path,
    rate: u32,
    channels: u16,
    bits: u16,
    frames: u32,
    start_frame: u32,
    freq: f64,
) -> io::Result<()> {
    if !matches!(bits, 16 | 24 | 32) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "16, 24 or 32 bits",
        ));
    }
    let bytes = u32::from(bits / 8);
    let block_align16 = channels * (bits / 8);
    let block_align = u32::from(block_align16);
    let data_len = frames * block_align;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * block_align).to_le_bytes());
    out.extend_from_slice(&block_align16.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..frames {
        let t = f64::from(start_frame + i) / f64::from(rate);
        let v = (t * freq * std::f64::consts::TAU).sin() * 0.2;
        let full = f64::from(i32::MAX >> (32 - u32::from(bits)));
        let s = crate::convert::i32_from_f64(v * full);
        for _ in 0..channels {
            out.extend_from_slice(&s.to_le_bytes()[..bytes as usize]);
        }
    }
    std::fs::File::create(path)?.write_all(&out)
}

/// Write the test album into `dir` and return the file paths in order.
/// Three tracks of `seconds` each at 44.1 kHz stereo.
///
/// # Errors
/// If a file can't be written.
pub fn write_test_album(dir: &Path, seconds: u32) -> io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let rate = 44_100;
    let frames = rate * seconds;
    (0..3)
        .map(|i| {
            let path = dir.join(format!("gapless-{}.wav", i + 1));
            write_sine_wav(&path, rate, 2, frames, i * frames, 330.0)?;
            Ok(path)
        })
        .collect()
}

/// A 10 s, 24-bit 96 kHz tone for checking that a DAC switches to the
/// file's rate and depth.
///
/// # Errors
/// If the file can't be written.
pub fn write_hires_tone(dir: &Path) -> io::Result<PathBuf> {
    write_tone(dir, 96_000, 24, 10)
}

/// A 1 kHz stereo tone of `seconds` at `rate` and `bits` (16, 24 or 32),
/// named after its format, for checking what a DAC switches to.
///
/// # Errors
/// If the file can't be written.
pub fn write_tone(dir: &Path, rate: u32, bits: u16, seconds: u32) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("tone-{}k-{bits}bit.wav", rate / 1000));
    write_sine_wav_bits(&path, rate, 2, bits, rate * seconds, 0, 1_000.0)?;
    Ok(path)
}
