//! Any native package, for Flutter: call its methods, sync a library
//! source, and let the player open its `gko://` streams.
//!
//! Packages are loaded once per process and kept (unloading a mapped
//! library that may still run code is not safe).
//!
//! Settings: Dart owns each package's settings (and its secrets, from the
//! keystore) and registers them with [`package_register`]; every call made
//! from here, including the player's `resolve`, gets them as `settings`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use gecko_audio::{Stream, StreamKind};
use gecko_core::library::TrackInput;
use gecko_core::Core;
use gko_loader::NativePackage;

/// Loaded packages by folder.
static LOADED: Mutex<Option<HashMap<String, Arc<NativePackage>>>> = Mutex::new(None);

/// What Dart registered for each package id: its folder and settings.
struct Registered {
    dir: String,
    keys: String,
    settings: serde_json::Value,
}

static REGISTERED: RwLock<Option<HashMap<String, Registered>>> = RwLock::new(None);

/// Load (once) the native package unpacked in `dir`. `keys`: trusted
/// public keys, hex, comma separated.
pub(crate) fn load(dir: &str, keys: &str) -> anyhow::Result<Arc<NativePackage>> {
    let mut slot = LOADED.lock().unwrap();
    let map = slot.get_or_insert_with(HashMap::new);
    if let Some(p) = map.get(dir) {
        return Ok(p.clone());
    }
    let core = Core::get()?;
    let trusted = crate::api::store::trusted(keys)?;
    let pkg = Arc::new(NativePackage::load(
        Path::new(dir),
        &core.data_dir().join("packages/native"),
        &trusted,
        crate::spike::crash_guard(core.data_dir())?,
    )?);
    map.insert(dir.to_string(), pkg.clone());
    install_resolver();
    Ok(pkg)
}

fn settings_of(id: &str) -> serde_json::Value {
    REGISTERED
        .read()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(id))
        .map(|r| r.settings.clone())
        .unwrap_or(serde_json::Value::Object(Default::default()))
}

/// Merge `settings` into a call's input (unless the input has its own).
fn with_settings(id: &str, mut input: serde_json::Value) -> serde_json::Value {
    if let Some(o) = input.as_object_mut() {
        o.entry("settings").or_insert_with(|| settings_of(id));
    }
    input
}

/// Tell the core where package `id` lives and its current settings (JSON,
/// secrets included). Call again whenever they change.
pub fn package_register(
    id: String,
    dir: String,
    trusted_keys: String,
    settings_json: String,
) -> anyhow::Result<()> {
    let settings: serde_json::Value = if settings_json.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&settings_json)?
    };
    REGISTERED
        .write()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(
            id,
            Registered {
                dir,
                keys: trusted_keys,
                settings,
            },
        );
    install_resolver();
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
    let input: serde_json::Value = if input_json.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&input_json)?
    };
    let out = pkg.call(&method, &with_settings(&pkg.id, input))?;
    Ok(out.to_string())
}

/// Call a registered package by id.
pub(crate) fn call_registered(
    id: &str,
    method: &str,
    input: serde_json::Value,
) -> anyhow::Result<serde_json::Value> {
    let (dir, keys) = {
        let g = REGISTERED.read().unwrap();
        let r = g
            .as_ref()
            .and_then(|m| m.get(id))
            .ok_or_else(|| anyhow::anyhow!("package {id} is not installed"))?;
        (r.dir.clone(), r.keys.clone())
    };
    let pkg = load(&dir, &keys)?;
    Ok(pkg.call(method, &with_settings(id, input))?)
}

pub struct SyncSummary {
    pub added: u64,
    pub updated: u64,
    pub unchanged: u64,
    pub removed: u64,
    pub files: u64,
    pub errors: u64,
    pub tracks: u64,
}

/// Sync a `library.source` package into the library: `scan_start` with
/// `extra_json` (folders for file sources, say) plus `artwork_dir`, `known`
/// and the registered settings, then `scan_next` until done. Tracks land
/// batch by batch with a library-changed event after each; tracks the sync
/// didn't report are removed at the end.
pub fn source_sync(
    dir: String,
    trusted_keys: String,
    extra_json: String,
) -> anyhow::Result<SyncSummary> {
    let pkg = load(&dir, &trusted_keys)?;
    let mut start: serde_json::Value = if extra_json.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&extra_json)?
    };
    sync_package(
        &pkg,
        start
            .as_object_mut()
            .map(std::mem::take)
            .unwrap_or_default(),
    )
}

pub(crate) fn sync_package(
    pkg: &NativePackage,
    mut start: serde_json::Map<String, serde_json::Value>,
) -> anyhow::Result<SyncSummary> {
    let core = Core::get()?;
    let id = pkg.id.clone();
    let (gen, known) = {
        let lib = core.library();
        (lib.begin_scan(&id)?, lib.known_files(&id)?)
    };
    start.insert(
        "artwork_dir".into(),
        crate::api::library::library_artwork_dir()?.into(),
    );
    start.insert("known".into(), serde_json::to_value(known)?);
    let started = pkg.call(
        "scan_start",
        &with_settings(&id, serde_json::Value::Object(start)),
    )?;
    let session = started["session"].as_u64().unwrap_or(0);
    let mut sum = SyncSummary {
        added: 0,
        updated: 0,
        unchanged: 0,
        removed: 0,
        files: 0,
        errors: 0,
        tracks: 0,
    };
    loop {
        let b = match pkg.call(
            "scan_next",
            &serde_json::json!({ "session": session, "max": 250 }),
        ) {
            Ok(b) => b,
            Err(e) => {
                // Keep what the library had: a failed sync removes nothing.
                let _ = pkg.call("scan_cancel", &serde_json::json!({ "session": session }));
                return Err(e.into());
            }
        };
        let tracks: Vec<TrackInput> = serde_json::from_value(b["tracks"].clone())?;
        let unchanged: Vec<String> =
            serde_json::from_value(b["unchanged"].clone()).unwrap_or_default();
        {
            let mut lib = core.library();
            let s = lib.upsert_tracks(&id, gen, &tracks)?;
            lib.touch(&id, gen, &unchanged)?;
            sum.added += s.added;
            sum.updated += s.updated;
            sum.unchanged += s.unchanged + unchanged.len() as u64;
        }
        sum.files = b["files"].as_u64().unwrap_or(0);
        sum.errors = b["errors"].as_u64().unwrap_or(0);
        if !tracks.is_empty() {
            core.library_changed();
        }
        if b["done"].as_bool().unwrap_or(true) {
            break;
        }
    }
    sum.removed = core.library().finish_scan(&id, gen)?;
    sum.tracks = core.library().track_count()?;
    core.library_changed();
    Ok(sum)
}

/// The player's hook for `gko://<package>/<id>`: ask the package.
fn install_resolver() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| gecko_audio::set_resolver(resolve));
}

pub(crate) fn resolve(uri: &str) -> std::io::Result<Stream> {
    let rest = uri.strip_prefix("gko://").ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!("cannot open {uri}"),
        )
    })?;
    let (package, id) = rest.split_once('/').unwrap_or((rest, ""));
    let id = percent_decode(id);
    let out = call_registered(
        package,
        "resolve",
        serde_json::json!({ "uri": uri, "id": id }),
    )
    .map_err(|e| std::io::Error::other(e.to_string()))?;
    stream_from(&out)
}

/// A package's `resolve` answer as an engine stream.
pub(crate) fn stream_from(v: &serde_json::Value) -> std::io::Result<Stream> {
    let url = v["url"].as_str().filter(|u| !u.is_empty()).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the package gave no stream",
        )
    })?;
    let headers = match &v["headers"] {
        serde_json::Value::Array(a) => a
            .iter()
            .filter_map(|h| Some((h[0].as_str()?.to_string(), h[1].as_str()?.to_string())))
            .collect(),
        serde_json::Value::Object(o) => o
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect(),
        _ => Vec::new(),
    };
    Ok(Stream {
        url: url.to_string(),
        kind: StreamKind::parse(v["kind"].as_str().unwrap_or("auto")),
        headers,
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_answers_become_streams() {
        let s = stream_from(&serde_json::json!({"url": "https://cdn/x.mpd", "kind": "dash", "headers": [["Authorization", "Bearer t"]]})).unwrap();
        assert_eq!(s.kind, StreamKind::Dash);
        assert_eq!(
            s.headers,
            vec![("Authorization".to_string(), "Bearer t".to_string())]
        );
        let s = stream_from(&serde_json::json!({"url": "https://cdn/x", "headers": {"X-A": "1"}}))
            .unwrap();
        assert_eq!(s.kind, StreamKind::Auto);
        assert_eq!(s.headers.len(), 1);
        assert!(stream_from(&serde_json::json!({})).is_err());
        assert_eq!(percent_decode("a%2Fb%20c"), "a/b c");
    }

    #[test]
    fn unknown_packages_fail_cleanly() {
        assert!(resolve("gko://com.nobody/1").is_err());
        assert!(resolve("ftp://x").is_err());
    }
}
