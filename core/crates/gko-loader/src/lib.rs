//! Signed package verification and native package loading (phase 0 spike).
//!
//! * [`signature`]: ed25519 signatures over a sorted list of BLAKE3 file
//!   hashes, so any changed, added or removed file breaks the signature.
//! * [`native`]: copy a package's `.so` into app-private storage, load it with
//!   `libloading`, check the ABI handshake and call it.
//! * [`crash`]: remember which native package was running when the process
//!   died; two crashes in a row disable it.

pub mod crash;
pub mod native;
pub mod signature;

pub use crash::CrashGuard;
pub use native::{LoadError, NativePackage};
pub use signature::{sign_dir, verify_dir, SignatureError, SIGNATURE_FILE};
