//! Native packages for Flutter: register their settings, call their
//! methods and sync library sources. The host itself (loading, settings,
//! syncing, `gko://` streams) is in [`gecko_core::packages`], so it works
//! the same from a headless Kotlin start.

use std::path::Path;

use gecko_core::packages::Registration;
use gecko_core::Core;
use gko_loader::NativePackage;

fn json_object(text: &str) -> anyhow::Result<serde_json::Map<String, serde_json::Value>> {
    if text.trim().is_empty() {
        return Ok(serde_json::Map::new());
    }
    match serde_json::from_str(text)? {
        serde_json::Value::Object(o) => Ok(o),
        other => anyhow::bail!("bad input: expected a JSON object, got {other}"),
    }
}

/// Load (once) the native package in `dir`, if one of `trusted_keys` (hex,
/// comma separated) signed it.
pub(crate) fn load(dir: &str, trusted_keys: &str) -> anyhow::Result<std::sync::Arc<NativePackage>> {
    let keys = gko_loader::parse_trusted_keys(trusted_keys)?;
    Ok(Core::get()?.packages().load(Path::new(dir), &keys)?)
}

/// Tell the core where package `id` lives, its plain settings and its
/// secrets (both JSON objects). Plain settings are kept across restarts;
/// secrets only for this run. Call again whenever they change.
pub fn package_register(
    id: String,
    dir: String,
    trusted_keys: String,
    settings_json: String,
    secrets_json: String,
) -> anyhow::Result<()> {
    let host_core = Core::get()?;
    let host = host_core.packages();
    host.register(
        &id,
        Registration {
            dir: dir.into(),
            trusted_keys: trusted_keys
                .split(',')
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(str::to_string)
                .collect(),
            settings: json_object(&settings_json)?,
        },
    )?;
    host.set_secrets(&id, json_object(&secrets_json)?);
    Ok(())
}

/// Call `method` on the package in `dir` with JSON `input_json`; returns
/// the JSON answer. The package's registered settings are added as
/// `settings` unless the input has its own.
pub fn package_call(
    dir: String,
    trusted_keys: String,
    method: String,
    input_json: String,
) -> anyhow::Result<String> {
    let pkg = load(&dir, &trusted_keys)?;
    let input = serde_json::Value::Object(json_object(&input_json)?);
    Ok(Core::get()?
        .packages()
        .call(&pkg, &method, input)?
        .to_string())
}

/// What one library sync did.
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
pub fn source_sync(
    dir: String,
    trusted_keys: String,
    extra_json: String,
) -> anyhow::Result<SyncSummary> {
    let pkg = load(&dir, &trusted_keys)?;
    Ok(Core::get()?
        .sync_source(&pkg, json_object(&extra_json)?)?
        .into())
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
