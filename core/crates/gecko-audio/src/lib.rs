//! Gecko's audio engine.
//!
//! * [`decode`]: Symphonia decoding with gapless trimming and accurate seeks.
//! * [`dsd`]: DSF/DFF playback as `DoP` or converted to PCM.
//! * [`source`]: local files, ranged HTTP/HTTPS, HLS ([`hls`]) and DASH
//!   ([`dash`]) through [`segments`], and package-resolved streams.
//! * [`render`]: the lock-free ring buffer and the real-time render function.
//! * [`output`]: output backends (`AAudio` on Android, a null output for tests).
//! * [`engine`]: the thread that ties them together and reports what is
//!   audible, frame-accurately, for the player's clock.
//! * [`testalbum`]: a generated gapless test album.

pub mod dash;
pub mod decode;
pub mod dsd;
pub mod engine;
pub mod hls;
pub mod output;
pub mod render;
pub mod segments;
pub mod source;
pub mod testalbum;
pub mod ts;

pub use decode::{DecodeError, Decoder, DsdOutput, SampleKind, StreamSpec};
pub use engine::{dsd_name, AudioEngine, DsdMode, EngineEvent, OutputStatus, UnknownDsdMode};
pub use output::{
    platform_output, NullOutput, Output, OutputInfo, RouteDecision, RoutePolicy, SampleFormat,
};
pub use render::{LevelSnapshot, Levels};
pub use source::{set_resolver, Stream, StreamKind};
