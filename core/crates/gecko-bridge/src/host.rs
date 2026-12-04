//! Package host state shared by both bindings: trusted keys, the crash
//! guard, and installing a package's Android code.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use ed25519_dalek::VerifyingKey;
use gko_loader::{install_android_code, AndroidCode, CrashGuard};

/// Trusted public keys from hex strings separated by commas (one key is
/// fine). Both bindings pass keys this way.
pub(crate) fn trusted_keys(csv: &str) -> anyhow::Result<Vec<VerifyingKey>> {
    csv.split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(parse_key)
        .collect()
}

fn parse_key(hex_key: &str) -> anyhow::Result<VerifyingKey> {
    let key_bytes: [u8; 32] = hex::decode(hex_key)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("a trusted key must be 32 bytes"))?;
    Ok(VerifyingKey::from_bytes(&key_bytes)?)
}

/// The process-wide crash guard, kept under the running core's data folder.
/// There is one core per process, so the first folder is the only one.
pub(crate) fn crash_guard() -> anyhow::Result<Arc<CrashGuard>> {
    static CRASH: OnceLock<Arc<CrashGuard>> = OnceLock::new();
    if let Some(g) = CRASH.get() {
        return Ok(g.clone());
    }
    let dir = gecko_core::Core::get()?.data_dir().join("packages/crash");
    let g = Arc::new(CrashGuard::open(&dir)?);
    // Two first callers may both open it; they agree on the folder, and
    // whichever is stored wins.
    Ok(CRASH.get_or_init(|| g).clone())
}

/// Verify an unpacked package and install its Android code read-only.
/// Refuses a package the crash guard has disabled.
pub(crate) fn install_android(package_dir: &str, keys: &str) -> anyhow::Result<AndroidCode> {
    let core = gecko_core::Core::get()?;
    let code = install_android_code(
        Path::new(package_dir),
        &core.data_dir().join("packages/android"),
        &trusted_keys(keys)?,
    )?;
    if crash_guard()?.is_disabled(&code.id) {
        anyhow::bail!("package {} is disabled after repeated crashes", code.id);
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_lists() {
        let k = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        assert_eq!(trusted_keys(k).unwrap().len(), 1);
        assert_eq!(trusted_keys(&format!("{k}, {k},")).unwrap().len(), 2);
        assert!(trusted_keys("").unwrap().is_empty());
        assert!(trusted_keys("abcd").is_err());
    }
}
