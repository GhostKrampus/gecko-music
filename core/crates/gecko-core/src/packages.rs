//! The package host: which native packages are installed and their
//! settings, loading them, calling them, syncing library sources, and
//! resolving their `gko://` streams for the player.
//!
//! It lives in the core, not in a binding, so a headless start (Android
//! Auto resuming a Navidrome track) can play package tracks with no Flutter
//! engine. Registrations (folder, trusted keys, plain settings) are kept in
//! `packages/registered.json`; secrets never touch the disk here: the app
//! hands them over after each start ([`PackageHost::set_secrets`]).
//!
//! Loaded packages stay loaded for the life of the process: unloading a
//! mapped library that may still run code is not safe.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use ed25519_dalek::VerifyingKey;
use gko_loader::native::CallError;
use gko_loader::{AndroidCode, CrashGuard, LoadError, NativePackage, SignatureError};
use gko_sdk::source::{Batch, Started};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::library::LibraryError;
use crate::Core;

/// Folders under `data_dir/packages/`.
const NATIVE_DIR: &str = "native";
const ANDROID_DIR: &str = "android";
const CRASH_DIR: &str = "crash";
const STORE_DIR: &str = "store";
const REGISTRY_FILE: &str = "registered.json";

/// Tracks asked for per `scan_next`.
const SYNC_BATCH: u64 = 250;

#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error(transparent)]
    Load(#[from] LoadError),
    /// The package's own answer: keeps the loader's prefixes (`login
    /// needed: `, `rate limited: `…) that the app reads.
    #[error(transparent)]
    Call(#[from] CallError),
    #[error(transparent)]
    Keys(#[from] SignatureError),
    #[error("package error: {0} is signed by a key that is not trusted")]
    Untrusted(String),
    #[error("package error: {0} is not installed")]
    NotRegistered(String),
    #[error("package error: {package} gave an answer to {method} that isn't understood: {reason}")]
    BadAnswer {
        package: String,
        method: &'static str,
        reason: String,
    },
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Where a package lives and what it was set up with.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Registration {
    pub dir: PathBuf,
    /// Hex public keys, any of which may have signed it.
    pub trusted_keys: Vec<String>,
    /// Plain settings (never secrets).
    #[serde(default)]
    pub settings: Map<String, Value>,
}

/// What one library sync did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncSummary {
    pub added: u64,
    pub updated: u64,
    pub unchanged: u64,
    pub removed: u64,
    /// Items the package looked at, and how many failed.
    pub files: u64,
    pub errors: u64,
    /// Tracks in the whole library afterwards.
    pub tracks: u64,
}

pub struct PackageHost {
    root: PathBuf,
    loaded: Mutex<HashMap<PathBuf, Arc<NativePackage>>>,
    registry: RwLock<HashMap<String, Registration>>,
    secrets: RwLock<HashMap<String, Map<String, Value>>>,
    crash: OnceLock<Arc<CrashGuard>>,
}

impl PackageHost {
    /// The host for `data_dir`, with the registrations a previous run kept.
    pub(crate) fn open(data_dir: &Path) -> PackageHost {
        let root = data_dir.join("packages");
        let registry = std::fs::read_to_string(root.join(REGISTRY_FILE))
            .ok()
            .and_then(|t| {
                serde_json::from_str(&t)
                    .map_err(|e| log::warn!("ignoring an unreadable package registry: {e}"))
                    .ok()
            })
            .unwrap_or_default();
        PackageHost {
            root,
            loaded: Mutex::new(HashMap::new()),
            registry: RwLock::new(registry),
            secrets: RwLock::new(HashMap::new()),
            crash: OnceLock::new(),
        }
    }

    /// Where installed `.gko` packages are unpacked.
    #[must_use]
    pub fn store_dir(&self) -> PathBuf {
        self.root.join(STORE_DIR)
    }

    /// The crash guard every package call goes through.
    ///
    /// # Errors
    /// If its folder can't be created.
    pub fn crash_guard(&self) -> std::io::Result<Arc<CrashGuard>> {
        if let Some(g) = self.crash.get() {
            return Ok(g.clone());
        }
        let g = Arc::new(CrashGuard::open(&self.root.join(CRASH_DIR))?);
        // Two first callers may both open it; whichever is stored wins.
        Ok(self.crash.get_or_init(|| g).clone())
    }

    /// Remember where package `id` lives and its plain settings, and keep
    /// that across restarts. Secrets go to [`PackageHost::set_secrets`].
    ///
    /// # Errors
    /// If the registry can't be written.
    pub fn register(&self, id: &str, registration: Registration) -> std::io::Result<()> {
        let snapshot = {
            let mut reg = self.registry.write();
            reg.insert(id.to_string(), registration);
            serde_json::to_vec_pretty(&*reg)?
        };
        std::fs::create_dir_all(&self.root)?;
        let target = self.root.join(REGISTRY_FILE);
        let tmp = target.with_extension("json.tmp");
        std::fs::write(&tmp, snapshot)?;
        std::fs::rename(tmp, target)
    }

    /// Package `id`'s secrets (passwords, tokens) for this run only.
    pub fn set_secrets(&self, id: &str, secrets: Map<String, Value>) {
        self.secrets.write().insert(id.to_string(), secrets);
    }

    /// Ids of every registered package.
    #[must_use]
    pub fn registered(&self) -> Vec<String> {
        self.registry.read().keys().cloned().collect()
    }

    /// Load (once) the native package unpacked in `dir`. A package already
    /// loaded is only handed out if the key that signed it is in `trusted`:
    /// every caller's trust is checked, not just the first.
    ///
    /// # Errors
    /// [`PackageError::Untrusted`] for a loaded package signed by another
    /// key, or the loader's error.
    pub fn load(
        &self,
        dir: &Path,
        trusted: &[VerifyingKey],
    ) -> Result<Arc<NativePackage>, PackageError> {
        let mut loaded = self.loaded.lock();
        if let Some(p) = loaded.get(dir) {
            if !trusted.contains(&p.signer) {
                return Err(PackageError::Untrusted(p.id.clone()));
            }
            return Ok(p.clone());
        }
        let pkg = Arc::new(NativePackage::load(
            dir,
            &self.root.join(NATIVE_DIR),
            trusted,
            self.crash_guard()?,
        )?);
        loaded.insert(dir.to_path_buf(), pkg.clone());
        Ok(pkg)
    }

    /// Verify an unpacked package and install its Android code read-only.
    /// Refuses a package the crash guard has disabled.
    ///
    /// # Errors
    /// If the signature check or the copy fails, or the package is disabled.
    pub fn install_android(
        &self,
        dir: &Path,
        trusted: &[VerifyingKey],
    ) -> Result<AndroidCode, PackageError> {
        let code = gko_loader::install_android_code(dir, &self.root.join(ANDROID_DIR), trusted)?;
        if self.crash_guard()?.is_disabled(&code.id) {
            return Err(PackageError::Load(LoadError::Disabled(code.id)));
        }
        Ok(code)
    }

    /// Call `method` on `pkg`. Its registered settings and secrets are added
    /// to `input` as `settings`, unless `input` has its own.
    ///
    /// # Errors
    /// The package's error.
    pub fn call(
        &self,
        pkg: &NativePackage,
        method: &str,
        mut input: Value,
    ) -> Result<Value, PackageError> {
        if let Some(o) = input.as_object_mut() {
            o.entry("settings")
                .or_insert_with(|| Value::Object(self.settings_of(&pkg.id)));
        }
        Ok(pkg.call(method, &input)?)
    }

    /// Call registered package `id`.
    ///
    /// # Errors
    /// [`PackageError::NotRegistered`], a load failure, or the package's
    /// error.
    pub fn call_registered(
        &self,
        id: &str,
        method: &str,
        input: Value,
    ) -> Result<Value, PackageError> {
        let (dir, keys) = {
            let reg = self.registry.read();
            let r = reg
                .get(id)
                .ok_or_else(|| PackageError::NotRegistered(id.to_string()))?;
            (r.dir.clone(), r.trusted_keys.join(","))
        };
        let pkg = self.load(&dir, &gko_loader::parse_trusted_keys(&keys)?)?;
        self.call(&pkg, method, input)
    }

    fn settings_of(&self, id: &str) -> Map<String, Value> {
        let mut out = self
            .registry
            .read()
            .get(id)
            .map(|r| r.settings.clone())
            .unwrap_or_default();
        if let Some(s) = self.secrets.read().get(id) {
            out.extend(s.clone());
        }
        out
    }
}

/// Parse a package answer into `T`, or say which call gave what.
fn answer<T: serde::de::DeserializeOwned>(
    package: &str,
    method: &'static str,
    v: Value,
) -> Result<T, PackageError> {
    serde_json::from_value(v).map_err(|e| PackageError::BadAnswer {
        package: package.to_string(),
        method,
        reason: e.to_string(),
    })
}

impl Core {
    /// The package host.
    #[must_use]
    pub fn packages(&self) -> &PackageHost {
        &self.packages
    }

    /// Sync a `library.source` package into the library: `scan_start` with
    /// `extra` (folders for file sources, say) plus `artwork_dir`, `known`
    /// and its settings, then `scan_next` until done. Tracks land batch by
    /// batch with a library-changed event after each; tracks the sync didn't
    /// report are removed at the end. A failed sync removes nothing.
    ///
    /// # Errors
    /// If the package fails or answers something that isn't a valid batch,
    /// or the library can't be written.
    pub fn sync_source(
        &self,
        pkg: &NativePackage,
        mut extra: Map<String, Value>,
    ) -> Result<SyncSummary, PackageError> {
        let id = pkg.id.as_str();
        let (gen, known) = {
            let lib = self.library();
            (lib.begin_scan(id)?, lib.known_files(id)?)
        };
        extra.insert(
            "artwork_dir".into(),
            self.artwork_dir().to_string_lossy().into_owned().into(),
        );
        extra.insert(
            "known".into(),
            serde_json::to_value(known).map_err(std::io::Error::from)?,
        );
        let started: Started = answer(
            id,
            "scan_start",
            self.packages
                .call(pkg, "scan_start", Value::Object(extra))?,
        )?;
        let mut sum = SyncSummary::default();
        loop {
            let batch = self
                .packages
                .call(
                    pkg,
                    "scan_next",
                    serde_json::json!({ "session": started.session, "max": SYNC_BATCH }),
                )
                .and_then(|v| answer::<Batch>(id, "scan_next", v));
            let batch = match batch {
                Ok(b) => b,
                Err(e) => {
                    // Best effort: the sync has failed either way.
                    let _ = pkg.call(
                        "scan_cancel",
                        &serde_json::json!({ "session": started.session }),
                    );
                    return Err(e);
                }
            };
            {
                let mut lib = self.library();
                let s = lib.upsert_tracks(id, gen, &batch.tracks)?;
                lib.touch(id, gen, &batch.unchanged)?;
                sum.added += s.added;
                sum.updated += s.updated;
                sum.unchanged += s.unchanged + batch.unchanged.len() as u64;
            }
            sum.files = batch.files;
            sum.errors = batch.errors;
            if !batch.tracks.is_empty() {
                self.notify_library_changed();
            }
            if batch.done {
                break;
            }
        }
        sum.removed = self.library().finish_scan(id, gen)?;
        sum.tracks = self.library().track_count()?;
        self.notify_library_changed();
        Ok(sum)
    }
}

/// The engine's hook for `gko://<package>/<id>`: ask the package through
/// `host`. Holds the host weakly, so the engine never keeps it alive.
pub(crate) fn resolver(host: &Arc<PackageHost>) -> Arc<gecko_audio::Resolver> {
    let host = Arc::downgrade(host);
    Arc::new(move |uri: &str| {
        let host = host
            .upgrade()
            .ok_or_else(|| std::io::Error::other("the core has shut down"))?;
        resolve(&host, uri)
    })
}

fn resolve(host: &PackageHost, uri: &str) -> std::io::Result<gecko_audio::Stream> {
    let rest = uri.strip_prefix("gko://").ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!("cannot open {uri}"),
        )
    })?;
    let (package, id) = rest.split_once('/').unwrap_or((rest, ""));
    let id = gko_sdk::stream::url_decode(id);
    let out = host
        .call_registered(
            package,
            "resolve",
            serde_json::json!({ "uri": uri, "id": id }),
        )
        .map_err(std::io::Error::other)?;
    stream_from(&out)
}

/// A package's `resolve` answer as an engine stream. `headers` may be
/// `[[name, value]…]` or `{name: value}`.
pub(crate) fn stream_from(v: &Value) -> std::io::Result<gecko_audio::Stream> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Headers {
        Pairs(Vec<(String, String)>),
        Map(std::collections::BTreeMap<String, String>),
    }
    #[derive(Deserialize)]
    struct Resolved {
        url: String,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        headers: Option<Headers>,
    }
    let r: Resolved = serde_json::from_value(v.clone()).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("the package's stream answer isn't understood: {e}"),
        )
    })?;
    if r.url.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the package gave no stream",
        ));
    }
    let headers = match r.headers {
        Some(Headers::Pairs(p)) => p,
        Some(Headers::Map(m)) => m.into_iter().collect(),
        None => Vec::new(),
    };
    Ok(gecko_audio::Stream {
        url: r.url,
        kind: gecko_audio::StreamKind::parse(r.kind.as_deref().unwrap_or("auto")),
        headers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_host_resolves_its_own_package_uris() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(PackageHost::open(dir.path()));
        let resolve = resolver(&host);
        let err = resolve("gko://com.test.none/42").unwrap_err().to_string();
        assert!(err.contains("com.test.none is not installed"), "{err}");
        assert!(resolve("https://x/a.flac").is_err(), "only gko:// URIs");
        drop(host);
        let err = resolve("gko://com.test.none/42").unwrap_err().to_string();
        assert!(err.contains("shut down"), "{err}");
    }

    #[test]
    fn stream_answers() {
        let s = stream_from(&json!({"url": "https://x/a.m3u8", "kind": "hls",
            "headers": [["Authorization", "Bearer t"]]}))
        .unwrap();
        assert_eq!(s.kind, gecko_audio::StreamKind::Hls);
        assert_eq!(s.headers, [("Authorization".into(), "Bearer t".into())]);
        let s = stream_from(&json!({"url": "https://x/a", "headers": {"X-A": "1"}})).unwrap();
        assert_eq!(s.headers, [("X-A".into(), "1".into())]);
        assert!(stream_from(&json!({"url": ""})).is_err());
        assert!(stream_from(&json!({"kind": "hls"})).is_err());
    }

    #[test]
    fn registrations_survive_a_restart_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let host = PackageHost::open(dir.path());
        let mut settings = Map::new();
        settings.insert("server".into(), json!("https://music.example"));
        host.register(
            "com.example.music",
            Registration {
                dir: "/pkgs/music".into(),
                trusted_keys: vec!["ab".into()],
                settings,
            },
        )
        .unwrap();
        let mut secrets = Map::new();
        secrets.insert("password".into(), json!("hunter2"));
        host.set_secrets("com.example.music", secrets);
        assert_eq!(host.settings_of("com.example.music")["password"], "hunter2");

        let again = PackageHost::open(dir.path());
        assert_eq!(again.registered(), ["com.example.music"]);
        let s = again.settings_of("com.example.music");
        assert_eq!(s["server"], "https://music.example");
        assert!(s.get("password").is_none());
        let text = std::fs::read_to_string(dir.path().join("packages/registered.json")).unwrap();
        assert!(!text.contains("hunter2"));
    }
}
