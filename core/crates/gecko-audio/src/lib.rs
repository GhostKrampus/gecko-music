//! Gecko's audio engine.
//!
//! * [`decode`]: Symphonia decoding with gapless trimming and accurate seeks.
//! * [`source`]: local files and ranged HTTP streams.
//! * [`render`]: the lock-free ring buffer and the real-time render function.
//! * [`output`]: output backends (AAudio on Android, a null output for tests).
//! * [`engine`]: the thread that ties them together and reports what is
//!   audible, frame-accurately, for the player's clock.
//! * [`testalbum`]: a generated gapless test album.

pub mod decode;
pub mod engine;
pub mod output;
pub mod render;
pub mod source;
pub mod testalbum;

pub use decode::{DecodeError, Decoder, SampleKind, StreamSpec};
pub use engine::{AudioEngine, EngineEvent, OutputStatus};
pub use output::{
    platform_output, NullOutput, Output, OutputInfo, RouteDecision, RoutePolicy, SampleFormat,
};
