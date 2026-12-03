//! The Dart-facing API, bound by flutter_rust_bridge.
//!
//! # Errors
//! Fallible calls return `anyhow::Result`; Dart receives the message as an
//! `AnyhowException`. Calls that need the core fail when it hasn't been
//! started with [`core::start_core`]. Package calls prefix their message with
//! the loader's kind (`login needed: `, `rate limited: `, `bad input: `,
//! `package error: `), which the app's `PackageError.from` reads.
#![allow(
    clippy::missing_errors_doc,
    reason = "one error convention for every export, documented above"
)]

pub mod core;
pub mod library;
pub mod packages;
pub mod store;
