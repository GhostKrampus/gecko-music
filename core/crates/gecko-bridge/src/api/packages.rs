//! Native packages for Flutter: register their settings, call their
//! methods and sync library sources. The host itself (loading, settings,
//! syncing, `gko://` streams) is in [`gecko_core::packages`], so it works
//! the same from a headless Kotlin start.
//!
//! A failed package call's [`BridgeError`] kind tells the app to show a
//! login or back off.

use std::path::Path;

use gecko_core::packages::Registration;
use gecko_core::Core;
use gko_loader::NativePackage;

use crate::api::error::BridgeError;

fn json_object(text: &str) -> Result<serde_json::Map<String, serde_json::Value>, BridgeError> {
    if text.trim().is_empty() {
        return Ok(serde_json::Map::new());
    }
    match serde_json::from_str(text).map_err(BridgeError::bad_input)? {
        serde_json::Value::Object(o) => Ok(o),
        other => Err(BridgeError::bad_input(format!(
            "expected a JSON object, got {other}"
        ))),
    }
}

/// Load (once) the native package in `dir`, if a key the core trusts
/// signed it.
pub(crate) fn load(dir: &str) -> Result<std::sync::Arc<NativePackage>, BridgeError> {
    Ok(Core::get()?.packages().load(Path::new(dir))?)
}

/// Tell the core where package `id` lives, its plain settings and its
/// secrets (both JSON objects). Plain settings are kept across restarts;
/// secrets only for this run. Call again whenever they change.
pub fn package_register(
    id: String,
    dir: String,
    settings_json: String,
    secrets_json: String,
) -> Result<(), BridgeError> {
    let host_core = Core::get()?;
    let host = host_core.packages();
    host.register(&id, Registration::new(dir, json_object(&settings_json)?))?;
    host.set_secrets(&id, json_object(&secrets_json)?);
    Ok(())
}

/// Call `method` on the package in `dir` with JSON `input_json`; returns
/// the JSON answer. The package's registered settings are added as
/// `settings` unless the input has its own.
pub fn package_call(
    dir: String,
    method: String,
    input_json: String,
) -> Result<String, BridgeError> {
    let pkg = load(&dir)?;
    let input = serde_json::Value::Object(json_object(&input_json)?);
    Ok(Core::get()?
        .packages()
        .call(&pkg, &method, input)?
        .to_string())
}

/// What one library sync did.
#[non_exhaustive]
pub struct SyncSummary {
    pub added: u64,
    pub updated: u64,
    pub unchanged: u64,
    pub removed: u64,
    pub files: u64,
    pub errors: u64,
    pub tracks: u64,
}

impl From<gecko_core::packages::SyncSummary> for SyncSummary {
    fn from(s: gecko_core::packages::SyncSummary) -> Self {
        SyncSummary {
            added: s.added,
            updated: s.updated,
            unchanged: s.unchanged,
            removed: s.removed,
            files: s.files,
            errors: s.errors,
            tracks: s.tracks,
        }
    }
}

/// Sync a `library.source` package into the library (see
/// [`Core::sync_source`]). `extra_json`: more `scan_start` input, such as
/// `{"roots": [...]}` for file sources.
pub fn source_sync(dir: String, extra_json: String) -> Result<SyncSummary, BridgeError> {
    let pkg = load(&dir)?;
    let extra = json_object(&extra_json)?;
    Ok(Core::get()?.sync_source(&pkg, extra)?.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_objects() {
        assert!(json_object("").unwrap().is_empty());
        assert_eq!(json_object(r#"{"a": 1}"#).unwrap()["a"], 1);
        assert!(json_object("[1]").is_err());
        assert!(json_object("{").is_err());
    }
}
