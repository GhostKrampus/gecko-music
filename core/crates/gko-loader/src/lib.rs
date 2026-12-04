//! Signed package verification and native package loading.
//!
//! * [`signature`]: ed25519 signatures over a sorted list of BLAKE3 file
//!   hashes, so any changed, added or removed file breaks the signature.
//! * [`archive`]: `.gko` files (a signed folder, zipped): pack, verify and
//!   install into a store folder.
//! * [`native`]: copy a package's `.so` into app-private storage, load it with
//!   `libloading`, check the ABI handshake and call it.
//! * [`android`]: verify a package's Android code (dex) and install it
//!   read-only for the Kotlin shell to load.
//! * [`crash`]: remember which native package was running when the process
//!   died; two crashes in a row disable it.

pub mod android;
pub mod archive;
pub mod crash;
pub mod native;
pub mod signature;

pub use android::{install_android_code, AndroidCode};
pub use crash::CrashGuard;
pub use native::{CallError, LoadError, NativePackage};
pub use signature::{parse_trusted_keys, sign_dir, verify_dir, SignatureError, SIGNATURE_FILE};
