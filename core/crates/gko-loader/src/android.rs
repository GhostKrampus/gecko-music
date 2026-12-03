//! Installing a package's Android code (dex) for the Kotlin shell.
//!
//! Rust does the trust work, Kotlin does the class loading:
//!
//! 1. verify the package signature against the official keys (Android code is
//!    official-only, like native code);
//! 2. read the `android` section of `gko.json`;
//! 3. copy each dex file into app-private storage and make it read-only
//!    (Android 14+ refuses writable dex files);
//! 4. hand the paths and the entry class to Kotlin, which loads them in an
//!    isolated class loader (see `PackageClassLoader.kt`).
//!
//! ```json
//! "android": {
//!   "dex": ["android/classes.dex"],
//!   "entry": "app.gecko.pkg.hello.HelloDex"
//! }
//! ```

use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

use crate::native::{install_readonly, safe_relative, LoadError};
use crate::signature::verify_dir;

#[derive(Debug, Deserialize)]
struct Manifest {
    id: String,
    version: String,
    android: Option<AndroidSection>,
}

#[derive(Debug, Deserialize)]
struct AndroidSection {
    dex: Vec<String>,
    entry: String,
}

/// Android code that passed verification and sits read-only on disk.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AndroidCode {
    pub id: String,
    pub version: String,
    /// Read-only dex copies, in load order.
    pub dex_paths: Vec<PathBuf>,
    /// Fully qualified class implementing `app.gecko.sdk.GkoAndroidPackage`.
    pub entry: String,
}

/// Verify the package in `package_dir` and install its dex files under
/// `install_root/<id>/<version>/`.
///
/// # Errors
/// If the package's code files can't be copied or made read-only.
pub fn install_android_code(
    package_dir: &Path,
    install_root: &Path,
    official_keys: &[VerifyingKey],
) -> Result<AndroidCode, LoadError> {
    verify_dir(package_dir, official_keys)?;

    let manifest: Manifest = serde_json::from_slice(&std::fs::read(package_dir.join("gko.json"))?)
        .map_err(|e| LoadError::Manifest(e.to_string()))?;
    let section = manifest
        .android
        .ok_or_else(|| LoadError::Manifest("no \"android\" section".into()))?;
    if section.dex.is_empty() {
        return Err(LoadError::Manifest("\"android.dex\" is empty".into()));
    }
    if !is_class_name(&section.entry) {
        return Err(LoadError::Manifest(format!(
            "bad entry class name: {}",
            section.entry
        )));
    }
    if !safe_relative(&manifest.id) || manifest.id.contains('/') {
        return Err(LoadError::Manifest(format!("bad id: {}", manifest.id)));
    }
    if !safe_relative(&manifest.version) || manifest.version.contains('/') {
        return Err(LoadError::Manifest(format!(
            "bad version: {}",
            manifest.version
        )));
    }

    let dest_dir = install_root.join(&manifest.id).join(&manifest.version);
    std::fs::create_dir_all(&dest_dir)?;
    let mut dex_paths = Vec::with_capacity(section.dex.len());
    for (i, rel) in section.dex.iter().enumerate() {
        if !safe_relative(rel) || !rel.ends_with(".dex") {
            return Err(LoadError::Manifest(format!("bad dex path: {rel}")));
        }
        // Numbered names keep two `classes.dex` from different folders apart.
        let dest = dest_dir.join(format!("{i:02}-classes.dex"));
        install_readonly(&package_dir.join(rel), &dest)?;
        dex_paths.push(dest);
    }

    Ok(AndroidCode {
        id: manifest.id,
        version: manifest.version,
        dex_paths,
        entry: section.entry,
    })
}

fn is_class_name(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|part| {
            let mut chars = part.chars();
            matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::{sign_dir, SignatureError};
    use ed25519_dalek::SigningKey;

    fn key() -> SigningKey {
        SigningKey::generate(&mut rand::rngs::OsRng)
    }

    fn package(manifest: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("gko.json"), manifest).unwrap();
        std::fs::create_dir(dir.path().join("android")).unwrap();
        std::fs::write(dir.path().join("android/classes.dex"), b"dex\n035\0fake").unwrap();
        dir
    }

    const GOOD: &str = r#"{"id":"hello-dex","version":"0.1.0",
        "android":{"dex":["android/classes.dex"],"entry":"app.gecko.pkg.hello.HelloDex"}}"#;

    #[test]
    fn installs_read_only_copy() {
        let (pkg, k) = (package(GOOD), key());
        sign_dir(pkg.path(), &k).unwrap();
        let root = tempfile::tempdir().unwrap();
        let code = install_android_code(pkg.path(), root.path(), &[k.verifying_key()]).unwrap();
        assert_eq!(code.id, "hello-dex");
        assert_eq!(code.entry, "app.gecko.pkg.hello.HelloDex");
        assert_eq!(code.dex_paths.len(), 1);
        let p = &code.dex_paths[0];
        assert!(p.starts_with(root.path().join("hello-dex/0.1.0")));
        assert!(std::fs::metadata(p).unwrap().permissions().readonly());
        assert_eq!(std::fs::read(p).unwrap(), b"dex\n035\0fake");

        // Installing again replaces the read-only copy without error.
        install_android_code(pkg.path(), root.path(), &[k.verifying_key()]).unwrap();
    }

    #[test]
    fn tampered_dex_is_refused() {
        let (pkg, k) = (package(GOOD), key());
        sign_dir(pkg.path(), &k).unwrap();
        std::fs::write(pkg.path().join("android/classes.dex"), b"evil").unwrap();
        let root = tempfile::tempdir().unwrap();
        let err = install_android_code(pkg.path(), root.path(), &[k.verifying_key()]).unwrap_err();
        assert!(matches!(
            err,
            LoadError::Signature(SignatureError::Mismatch)
        ));
    }

    #[test]
    fn unofficial_key_is_refused() {
        let (pkg, k) = (package(GOOD), key());
        sign_dir(pkg.path(), &k).unwrap();
        let root = tempfile::tempdir().unwrap();
        let err =
            install_android_code(pkg.path(), root.path(), &[key().verifying_key()]).unwrap_err();
        assert!(matches!(
            err,
            LoadError::Signature(SignatureError::UntrustedKey)
        ));
    }

    #[test]
    fn escaping_paths_are_refused() {
        for bad in [
            r#"{"id":"x","version":"1","android":{"dex":["../evil.dex"],"entry":"a.B"}}"#,
            r#"{"id":"x","version":"1","android":{"dex":["/data/evil.dex"],"entry":"a.B"}}"#,
            r#"{"id":"x","version":"1","android":{"dex":["android/classes.jar"],"entry":"a.B"}}"#,
            r#"{"id":"../x","version":"1","android":{"dex":["android/classes.dex"],"entry":"a.B"}}"#,
            r#"{"id":"x","version":"1","android":{"dex":["android/classes.dex"],"entry":"a..B"}}"#,
            r#"{"id":"x","version":"1","android":{"dex":[],"entry":"a.B"}}"#,
            r#"{"id":"x","version":"1"}"#,
        ] {
            let (pkg, k) = (package(bad), key());
            sign_dir(pkg.path(), &k).unwrap();
            let root = tempfile::tempdir().unwrap();
            let err =
                install_android_code(pkg.path(), root.path(), &[k.verifying_key()]).unwrap_err();
            assert!(matches!(err, LoadError::Manifest(_)), "{bad}: {err}");
        }
    }

    #[test]
    fn class_names() {
        assert!(is_class_name("app.gecko.pkg.hello.HelloDex"));
        assert!(is_class_name("a.B$Inner"));
        assert!(!is_class_name(""));
        assert!(!is_class_name("a..B"));
        assert!(!is_class_name("1a.B"));
        assert!(!is_class_name("a/B"));
    }
}
