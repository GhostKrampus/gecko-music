//! `libgecko_bridge.so`: the only native library in the APK.
//!
//! * [`api`] is the Dart-facing API, bound by `flutter_rust_bridge` 2.13.
//! * [`kotlin`] is the Kotlin-facing API, bound by `UniFFI`.
//!
//! Both sit on the same process-wide [`gecko_core::Core`], so whichever side
//! starts first (Flutter, or Kotlin for a headless Android Auto start) owns
//! the instance and the other attaches to it.

pub mod api;
mod frb_generated;
pub mod kotlin;

/// The process-wide core, shared by every test in this crate.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// Held while starting: two threads opening the database together race
    /// on the file.
    pub(crate) static START: Mutex<()> = Mutex::new(());

    pub(crate) fn data_dir() -> PathBuf {
        std::env::temp_dir().join(format!("gecko-bridge-test-{}", std::process::id()))
    }

    /// Start the core as Kotlin would, or attach to the running one.
    pub(crate) fn start_core() -> crate::kotlin::ShellStatus {
        let _g = START
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::kotlin::shell_start_core(
            data_dir().to_string_lossy().into(),
            "kotlin-headless".into(),
        )
        .unwrap()
    }
}

uniffi::setup_scaffolding!("gecko");
