//! `libgecko_bridge.so`: the only native library in the APK.
//!
//! * [`api`] is the Dart-facing API, bound by flutter_rust_bridge 2.13.
//! * [`kotlin`] is the Kotlin-facing API, bound by UniFFI.
//!
//! Both sit on the same process-wide [`gecko_core::Core`], so whichever side
//! starts first (Flutter, or Kotlin for a headless Android Auto start) owns
//! the instance and the other attaches to it.

pub mod api;
mod frb_generated;
pub mod kotlin;
pub mod spike;

uniffi::setup_scaffolding!("gecko");
