//! Phase 0 native-package spike shared by both bindings.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use ed25519_dalek::VerifyingKey;
use gko_loader::{CrashGuard, NativePackage};

static CRASH: OnceLock<Arc<CrashGuard>> = OnceLock::new();

fn crash_guard(data_dir: &Path) -> anyhow::Result<Arc<CrashGuard>> {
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
    let key_bytes: [u8; 32] = hex::decode(official_key_hex)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("official key must be 32 bytes"))?;
    let key = VerifyingKey::from_bytes(&key_bytes)?;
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
