//! The numeric conversions the audio path needs, kept in one place so each
//! has one documented meaning instead of a bare `as` at every call site.
//!
//! Float to integer: Rust's `as` rounds toward zero and saturates (NaN
//! becomes 0), which is what sample and time conversion want once the value
//! is rounded or clamped. Integer to float: counts of frames, bytes and
//! milliseconds stay far below 2^52, where `f64` is exact.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

/// Seconds (or any float) times 1000, rounded, as whole milliseconds.
/// Negative and NaN inputs give 0.
pub(crate) fn ms_from_secs(secs: f64) -> u64 {
    (secs * 1000.0).round() as u64
}

/// A count as `f64`; exact for every count the engine handles.
pub(crate) fn f64_from(n: usize) -> f64 {
    n as f64
}

/// A 64-bit count as `f64`; exact below 2^52.
pub(crate) fn f64_from_u64(n: u64) -> f64 {
    n as f64
}

/// A rate or count as `f32`, for meters.
pub(crate) fn f32_from_u32(n: u32) -> f32 {
    n as f32
}

/// A non-negative float as `u32` (rounds down, saturating).
pub(crate) fn u32_from_f32(x: f32) -> u32 {
    x as u32
}

/// Narrow an `f64` to `f32` (nearest representable value).
pub(crate) fn f32_from_f64(x: f64) -> f32 {
    x as f32
}

/// An already rounded or clamped float as `i32` (saturating).
pub(crate) fn i32_from_f64(x: f64) -> i32 {
    x as i32
}

/// An already rounded or clamped float as `i16` (saturating).
pub(crate) fn i16_from_f32(x: f32) -> i16 {
    x as i16
}

/// A non-negative float as `usize` (rounds down, saturating; negative and
/// NaN give 0).
pub(crate) fn usize_from_f64(x: f64) -> usize {
    x as usize
}

/// A 64-bit count as `usize`, saturating on 32-bit targets (callers then
/// take the smaller of it and a buffer length).
pub(crate) fn usize_from(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// A channel count or similar small number as `u16`, saturating.
pub(crate) fn u16_from(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturating_and_rounding() {
        assert_eq!(ms_from_secs(1.2345), 1235);
        assert_eq!(ms_from_secs(-3.0), 0);
        assert_eq!(ms_from_secs(f64::NAN), 0);
        assert_eq!(i32_from_f64(3e10), i32::MAX);
        assert_eq!(i16_from_f32(-1e9), i16::MIN);
        assert_eq!(usize_from_f64(-1.0), 0);
        assert_eq!(u16_from(70_000), u16::MAX);
        assert_eq!(usize_from(7), 7);
        assert!((f64_from(3) - 3.0).abs() < f64::EPSILON);
    }
}
