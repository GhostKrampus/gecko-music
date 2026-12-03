//! Phase 0 native-package spike shared by both bindings.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use ed25519_dalek::VerifyingKey;
use gko_loader::{install_android_code, AndroidCode, CrashGuard, NativePackage};

static CRASH: OnceLock<Arc<CrashGuard>> = OnceLock::new();

pub(crate) fn crash_guard(data_dir: &Path) -> anyhow::Result<Arc<CrashGuard>> {
    if let Some(g) = CRASH.get() {
        return Ok(g.clone());
    }
    let g = Arc::new(CrashGuard::open(&data_dir.join("packages/crash"))?);
    Ok(CRASH.get_or_init(|| g).clone())
}

/// Verify, install and load an unpacked native package, then call `method`.
/// Returns the JSON result as a string.
pub fn load_and_call(
    package_dir: &str,
    official_key_hex: &str,
    method: &str,
    input_json: &str,
) -> anyhow::Result<String> {
    let core = gecko_core::Core::get()?;
    let key = parse_key(official_key_hex)?;
    let guard = crash_guard(core.data_dir())?;
    let pkg = NativePackage::load(
        Path::new(package_dir),
        &core.data_dir().join("packages/native"),
        &[key],
        guard,
    )?;
    let input: serde_json::Value = serde_json::from_str(if input_json.is_empty() {
        "{}"
    } else {
        input_json
    })?;
    let out = pkg.call(method, &input)?;
    Ok(serde_json::json!({
        "package": pkg.id,
        "version": pkg.version,
        "library": pkg.library_path,
        "device": gko_loader::native::device_key(),
        "result": out,
    })
    .to_string())
}

pub(crate) fn parse_key(hex_key: &str) -> anyhow::Result<VerifyingKey> {
    let key_bytes: [u8; 32] = hex::decode(hex_key)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("official key must be 32 bytes"))?;
    Ok(VerifyingKey::from_bytes(&key_bytes)?)
}

/// Verify an unpacked package and install its Android code read-only.
/// Refuses a package the crash guard has disabled.
pub fn install_android(package_dir: &str, official_key_hex: &str) -> anyhow::Result<AndroidCode> {
    let core = gecko_core::Core::get()?;
    let key = parse_key(official_key_hex)?;
    let code = install_android_code(
        Path::new(package_dir),
        &core.data_dir().join("packages/android"),
        &[key],
    )?;
    if crash_guard(core.data_dir())?.is_disabled(&code.id) {
        anyhow::bail!("package {} is disabled after repeated crashes", code.id);
    }
    Ok(code)
}

/// Kotlin is about to call into package `id`.
pub fn call_begin(id: &str) -> anyhow::Result<()> {
    let core = gecko_core::Core::get()?;
    Ok(crash_guard(core.data_dir())?.begin_call(id)?)
}

/// The Kotlin call returned (`ok`) or threw. Returns whether `id` is now disabled.
pub fn call_end(id: &str, ok: bool) -> anyhow::Result<bool> {
    let core = gecko_core::Core::get()?;
    Ok(crash_guard(core.data_dir())?.end_call(id, ok)?)
}

/// Turn a disabled package back on (safe mode).
pub fn reenable(id: &str) -> anyhow::Result<()> {
    let core = gecko_core::Core::get()?;
    Ok(crash_guard(core.data_dir())?.reenable(id)?)
}
