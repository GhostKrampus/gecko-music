//! The Dart-facing API, bound by `flutter_rust_bridge`.
//!
//! # Errors
//! Every fallible call fails with an [`error::BridgeError`]: a kind the app
//! can act on (core not started, not found, bad input, login needed…) and a
//! readable message. Calls that need the core fail with
//! [`error::ErrorKind::NotStarted`] until [`core::start_core`].
#![allow(
    clippy::missing_errors_doc,
    reason = "one error convention for every export, documented above"
)]

pub mod core;
pub mod error;
pub mod library;
pub mod packages;
pub mod store;
