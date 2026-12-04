//! Native packages for Flutter: register their settings, call their
//! methods and sync library sources. The host itself (loading, settings,
//! syncing, `gko://` streams) is in [`gecko_core::packages`], so it works
//! the same from a headless Kotlin start.
//!
//! Calls into a package fail with a [`PackageCallError`], whose kind tells
//! the app to show a login or back off.

use std::path::Path;

use gecko_core::packages::Registration;
use gecko_core::Core;
use gko_loader::NativePackage;

/// What kind of failure a package call had, so the app can react (show a
/// login, back off) without reading the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageErrorKind {
    /// The person has to log in (again).
    LoginNeeded,
    /// The service is limiting requests; try again later.
    RateLimited,
    /// The app sent input the package couldn't use.
    BadInput,
    Failed,
}

/// A failed package call: its kind and a readable message.
#[derive(Debug)]
pub struct PackageCallError {
    pub kind: PackageErrorKind,
    pub message: String,
}

impl PackageCallError {
    fn failed(e: impl std::fmt::Display) -> Self {
        PackageCallError {
            kind: PackageErrorKind::Failed,
            message: e.to_string(),
        }
    }
}

impl std::fmt::Display for PackageCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<gecko_core::packages::PackageError> for PackageCallError {
    fn from(e: gecko_core::packages::PackageError) -> Self {
        use gecko_core::packages::PackageError as P;
        use gko_loader::CallError as C;
        let (kind, message) = match e {
            P::Call(C::AuthRequired(m)) => (PackageErrorKind::LoginNeeded, m),
            P::Call(C::RateLimited(m)) => (PackageErrorKind::RateLimited, m),
            P::Call(C::BadInput(m)) => (PackageErrorKind::BadInput, m),
            P::Call(C::Failed(m)) => (PackageErrorKind::Failed, m),
            other => (PackageErrorKind::Failed, other.to_string()),
        };
        PackageCallError { kind, message }
    }
}

impl From<gecko_core::CoreError> for PackageCallError {
    fn from(e: gecko_core::CoreError) -> Self {
        PackageCallError::failed(e)
    }
}

impl From<anyhow::Error> for PackageCallError {
    fn from(e: anyhow::Error) -> Self {
        PackageCallError::failed(format!("{e:#}"))
    }
}

fn json_object(text: &str) -> anyhow::Result<serde_json::Map<String, serde_json::Value>> {
    if text.trim().is_empty() {
        return Ok(serde_json::Map::new());
    }
    match serde_json::from_str(text)? {
        serde_json::Value::Object(o) => Ok(o),
        other => anyhow::bail!("bad input: expected a JSON object, got {other}"),
    }
}

fn bad_input(e: anyhow::Error) -> PackageCallError {
    PackageCallError {
        kind: PackageErrorKind::BadInput,
        message: format!("{e:#}"),
    }
}

/// Load (once) the native package in `dir`, if one of `trusted_keys` (hex,
/// comma separated) signed it.
pub(crate) fn load(
    dir: &str,
    trusted_keys: &str,
) -> Result<std::sync::Arc<NativePackage>, PackageCallError> {
    let keys = gko_loader::parse_trusted_keys(trusted_keys).map_err(PackageCallError::failed)?;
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
) -> Result<String, PackageCallError> {
    let pkg = load(&dir, &trusted_keys)?;
    let input = serde_json::Value::Object(json_object(&input_json).map_err(bad_input)?);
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
) -> Result<SyncSummary, PackageCallError> {
    let pkg = load(&dir, &trusted_keys)?;
    let extra = json_object(&extra_json).map_err(bad_input)?;
    Ok(Core::get()?.sync_source(&pkg, extra)?.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_errors_keep_their_kind() {
        use gecko_core::packages::PackageError as P;
        use gko_loader::CallError as C;
        let e: PackageCallError = P::Call(C::AuthRequired("Wrong password".into())).into();
        assert_eq!(
            (e.kind, e.message.as_str()),
            (PackageErrorKind::LoginNeeded, "Wrong password")
        );
        let e: PackageCallError = P::Call(C::RateLimited("slow down".into())).into();
        assert_eq!(e.kind, PackageErrorKind::RateLimited);
        let e: PackageCallError = P::NotRegistered("x.y".into()).into();
        assert_eq!(e.kind, PackageErrorKind::Failed);
        assert!(e.message.contains("x.y"));
    }

    #[test]
    fn input_objects() {
        assert!(json_object("").unwrap().is_empty());
        assert_eq!(json_object(r#"{"a": 1}"#).unwrap()["a"], 1);
        assert!(json_object("[1]").is_err());
        assert!(json_object("{").is_err());
    }
}
