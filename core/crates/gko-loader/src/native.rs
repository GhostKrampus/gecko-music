//! Loading a native package library.
//!
//! Flow: verify the signature with the official key -> read `gko.json` ->
//! pick the library for this device -> copy it into app-private storage and
//! make it read-only -> `dlopen` -> `gko_entry` handshake.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed25519_dalek::VerifyingKey;
use gko_abi::{
    level, status, GkoBuf, GkoEntryFn, GkoHostTable, GkoPackageTable, GkoStr, ENTRY_SYMBOL,
    GKO_ABI_VERSION,
};
use serde::Deserialize;

use crate::crash::CrashGuard;
use crate::signature::{verify_dir, SignatureError};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LoadError {
    #[error(transparent)]
    Signature(#[from] SignatureError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("gko.json: {0}")]
    Manifest(String),
    #[error("package has no native library for {0}")]
    NoLibraryForDevice(String),
    #[error("package {0} is disabled after repeated crashes")]
    Disabled(String),
    #[error("could not load library: {0}")]
    Dlopen(#[from] libloading::Error),
    #[error("gko_entry refused ABI v{host} (package returned null)")]
    Refused { host: u32 },
    #[error("package speaks ABI v{package}, host speaks v{host}")]
    AbiMismatch { host: u32, package: u32 },
    #[error("package id in gko.json ({manifest}) differs from the library ({library})")]
    IdMismatch { manifest: String, library: String },
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CallError {
    #[error("unknown method {0}")]
    UnknownMethod(String),
    #[error("bad input: {0}")]
    BadInput(String),
    #[error("package error: {0}")]
    Failed(String),
    /// The package needs the person to log in (again).
    #[error("login needed: {0}")]
    AuthRequired(String),
    #[error("rate limited: {0}")]
    RateLimited(String),
    #[error("package returned status {0}")]
    Status(i32),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Deserialize)]
struct Manifest {
    id: String,
    version: String,
    /// Device key (see [`device_key`]) -> library path inside the package.
    #[serde(default)]
    native: std::collections::BTreeMap<String, String>,
}

/// The key used in `gko.json`'s `native` map for this device, for example
/// `android-aarch64` or `linux-x86_64`.
#[must_use]
pub fn device_key() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

#[non_exhaustive]
pub struct NativePackage {
    pub id: String,
    pub version: String,
    pub library_path: PathBuf,
    /// The key whose signature was verified when the package was loaded.
    pub signer: VerifyingKey,
    table: *const GkoPackageTable,
    host: Box<GkoHostTable>,
    crash: Arc<CrashGuard>,
    // Must be dropped last: the table points into the library.
    _lib: libloading::Library,
}

// SAFETY: the table is never written after the entry point returns it,
// and the ABI requires a package's `call` to be safe from any thread. The
// host table is owned here and only read by the package.
unsafe impl Send for NativePackage {}
// SAFETY: as above; shared access only reads the table and calls `call`.
unsafe impl Sync for NativePackage {}

extern "C" fn host_log(_ctx: *mut std::ffi::c_void, lvl: u32, msg: GkoStr) {
    // SAFETY: the ABI gives log messages as a pointer and length that stay
    // valid for the duration of this call.
    let text = unsafe { msg.as_str() }.unwrap_or("<invalid utf-8>");
    match lvl {
        level::ERROR => log::error!(target: "gko-native", "{text}"),
        level::WARN => log::warn!(target: "gko-native", "{text}"),
        level::INFO => log::info!(target: "gko-native", "{text}"),
        _ => log::debug!(target: "gko-native", "{text}"),
    }
}

extern "C" fn host_now_ms(_ctx: *mut std::ffi::c_void) -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Copy `src` to `dest` and make the copy read-only. Android refuses to load
/// writable code files (dex since Android 14), and read-only copies cannot be
/// swapped behind the loader's back.
pub(crate) fn install_readonly(src: &Path, dest: &Path) -> std::io::Result<()> {
    if dest.exists() {
        // Replace a stale copy (it is read-only, so relax it first).
        let mut perms = std::fs::metadata(dest)?.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(dest, perms)?;
    }
    std::fs::copy(src, dest)?;
    let mut perms = std::fs::metadata(dest)?.permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(dest, perms)
}

/// Reject package-relative paths that could point outside the package.
pub(crate) fn safe_relative(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && rel
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Where a package's code is installed: `install_root/<id>/<version>`.
/// Both must be single safe path parts, so a manifest can't aim outside
/// `install_root`.
pub(crate) fn install_dir(
    install_root: &Path,
    id: &str,
    version: &str,
) -> Result<PathBuf, LoadError> {
    let one_part = |s: &str| safe_relative(s) && !s.contains('/');
    if !one_part(id) {
        return Err(LoadError::Manifest(format!("bad id: {id}")));
    }
    if !one_part(version) {
        return Err(LoadError::Manifest(format!("bad version: {version}")));
    }
    Ok(install_root.join(id).join(version))
}

impl NativePackage {
    /// Verify, install and load the package found in `package_dir` (an
    /// unpacked .gko). The library is copied to `install_root/<id>/<version>/`.
    ///
    /// # Errors
    /// [`LoadError`] if the signature check fails, there is no library for this device, the package is disabled after crashes, or it refuses the ABI.
    pub fn load(
        package_dir: &Path,
        install_root: &Path,
        official_keys: &[VerifyingKey],
        crash: Arc<CrashGuard>,
    ) -> Result<Self, LoadError> {
        // Native code: official key only.
        let signer = verify_dir(package_dir, official_keys)?;

        let manifest: Manifest =
            serde_json::from_slice(&std::fs::read(package_dir.join("gko.json"))?)
                .map_err(|e| LoadError::Manifest(e.to_string()))?;
        if crash.is_disabled(&manifest.id) {
            return Err(LoadError::Disabled(manifest.id));
        }
        let key = device_key();
        let rel = manifest
            .native
            .get(&key)
            .ok_or_else(|| LoadError::NoLibraryForDevice(key.clone()))?;
        if !safe_relative(rel) {
            return Err(LoadError::Manifest(format!(
                "library path escapes the package: {rel}"
            )));
        }

        let dest_dir = install_dir(install_root, &manifest.id, &manifest.version)?;
        std::fs::create_dir_all(&dest_dir)?;
        let file_name = Path::new(rel)
            .file_name()
            .ok_or_else(|| LoadError::Manifest(format!("bad library path {rel}")))?;
        let dest = dest_dir.join(file_name);
        install_readonly(&package_dir.join(rel), &dest)?;

        Self::open(&dest, &manifest.id, &manifest.version, signer, crash)
    }

    fn open(
        path: &Path,
        id: &str,
        version: &str,
        signer: VerifyingKey,
        crash: Arc<CrashGuard>,
    ) -> Result<Self, LoadError> {
        // SAFETY: loading runs the library's initializers. Only libraries
        // whose signature checked out against a trusted key get here.
        let lib = unsafe { libloading::Library::new(path)? };
        // SAFETY: every package exports the entry point with the
        // `GkoEntryFn` signature (checked again through the ABI version).
        let entry: libloading::Symbol<GkoEntryFn> = unsafe { lib.get(ENTRY_SYMBOL)? };
        let host = Box::new(GkoHostTable {
            abi_version: GKO_ABI_VERSION,
            ctx: std::ptr::null_mut(),
            log: host_log,
            now_ms: host_now_ms,
        });
        let table = {
            let _call = crash.enter(id)?;
            // SAFETY: `host` is boxed and outlives the package (it is
            // dropped after `shutdown`).
            unsafe { entry(&raw const *host, GKO_ABI_VERSION) }
        };
        if table.is_null() {
            return Err(LoadError::Refused {
                host: GKO_ABI_VERSION,
            });
        }
        // SAFETY: non-null, and the ABI says the table lives as long as the
        // library, which `NativePackage` keeps loaded.
        let t = unsafe { &*table };
        if t.abi_version != GKO_ABI_VERSION {
            return Err(LoadError::AbiMismatch {
                host: GKO_ABI_VERSION,
                package: t.abi_version,
            });
        }
        // SAFETY: `id` points into the table, valid while the library is.
        let lib_id = unsafe { t.id.as_str() }.unwrap_or_default().to_string();
        if lib_id != id {
            return Err(LoadError::IdMismatch {
                manifest: id.into(),
                library: lib_id,
            });
        }
        crash.record_success(id)?;
        Ok(NativePackage {
            id: id.to_string(),
            version: version.to_string(),
            library_path: path.to_path_buf(),
            signer,
            table,
            host,
            crash,
            _lib: lib,
        })
    }

    fn table(&self) -> &GkoPackageTable {
        // SAFETY: checked non-null in `open`; the table lives as long as the
        // library, which this struct keeps loaded until after it is dropped.
        unsafe { &*self.table }
    }

    /// Call a method with JSON input; returns the JSON output.
    ///
    /// # Errors
    /// [`CallError`] for the package's own error statuses, bad JSON, or a crash marker that can't be written.
    pub fn call(
        &self,
        method: &str,
        input: &serde_json::Value,
    ) -> Result<serde_json::Value, CallError> {
        let input = input.to_string();
        let t = self.table();
        let mut out = GkoBuf::EMPTY;
        let code = {
            let _call = self.crash.enter(&self.id)?;
            (t.call)(GkoStr::new(method), GkoStr::new(&input), &raw mut out)
        };
        let bytes = if out.ptr.is_null() {
            Vec::new()
        } else {
            // SAFETY: `call` just returned this buffer and it is freed
            // only after the copy.
            let v = unsafe { out.as_bytes() }.to_vec();
            (t.free_buf)(out);
            v
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        match code {
            status::OK => {
                self.crash.record_success(&self.id)?;
                if text.is_empty() {
                    Ok(serde_json::Value::Null)
                } else {
                    serde_json::from_str(&text).map_err(|e| CallError::Failed(e.to_string()))
                }
            }
            status::UNKNOWN_METHOD => Err(CallError::UnknownMethod(method.into())),
            status::BAD_INPUT => Err(CallError::BadInput(text)),
            status::FAILED => Err(CallError::Failed(text)),
            status::AUTH_REQUIRED => Err(CallError::AuthRequired(text)),
            status::RATE_LIMITED => Err(CallError::RateLimited(text)),
            other => Err(CallError::Status(other)),
        }
    }
}

impl Drop for NativePackage {
    fn drop(&mut self) {
        (self.table().shutdown)();
        let _ = &self.host; // kept alive until after shutdown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_dir_stays_inside_the_root() {
        let root = Path::new("/data/pkgs");
        assert_eq!(
            install_dir(root, "app.gecko.lyrics", "1.2.0").unwrap(),
            root.join("app.gecko.lyrics").join("1.2.0")
        );
        for (id, version) in [
            ("..", "1"),
            ("a/b", "1"),
            ("x", "../1"),
            ("x", "1/2"),
            ("", "1"),
            ("x", "/abs"),
        ] {
            assert!(install_dir(root, id, version).is_err(), "{id} {version}");
        }
    }
}
