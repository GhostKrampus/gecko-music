//! `SIGNATURE` file format (v1):
//!
//! ```text
//! gko-signature 1
//! key <hex ed25519 public key>
//! sig <hex ed25519 signature over the manifest bytes>
//! ```
//!
//! The signed manifest is one line per file, sorted by path, `/`-separated:
//! `<blake3 hex>  <relative path>\n`. `SIGNATURE` itself is excluded.

use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

pub const SIGNATURE_FILE: &str = "SIGNATURE";

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SignatureError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("package has no SIGNATURE file")]
    Missing,
    #[error("SIGNATURE file is malformed: {0}")]
    Malformed(&'static str),
    #[error("signed by a key that is not trusted")]
    UntrustedKey,
    #[error("signature does not match the package contents")]
    Mismatch,
    #[error("path is not valid UTF-8: {0}")]
    BadPath(PathBuf),
}

/// Trusted public keys from hex strings separated by commas (one key is
/// fine; blanks are skipped).
///
/// # Errors
/// [`SignatureError::Malformed`] if a key isn't 32 bytes of hex or isn't a
/// valid ed25519 point.
pub fn parse_trusted_keys(csv: &str) -> Result<Vec<VerifyingKey>, SignatureError> {
    csv.split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| {
            let bytes: [u8; 32] = hex::decode(k).ok().and_then(|b| b.try_into().ok()).ok_or(
                SignatureError::Malformed("a trusted key must be 32 bytes of hex"),
            )?;
            VerifyingKey::from_bytes(&bytes)
                .map_err(|_| SignatureError::Malformed("a trusted key is not a valid ed25519 key"))
        })
        .collect()
}

/// Hash every file under `dir` (except `SIGNATURE`) into the manifest text.
///
/// # Errors
/// If a file can't be read or a path isn't UTF-8.
pub fn manifest(dir: &Path) -> Result<String, SignatureError> {
    let mut out = String::new();
    for rel in relative_files(dir)? {
        if rel == SIGNATURE_FILE {
            continue;
        }
        let hash = blake3::hash(&std::fs::read(dir.join(&rel))?).to_hex();
        out.push_str(&hash);
        out.push_str("  ");
        out.push_str(&rel);
        out.push('\n');
    }
    Ok(out)
}

/// Every file under `root`, as sorted `/`-separated paths relative to it.
///
/// # Errors
/// If a folder can't be read or a path isn't UTF-8.
pub(crate) fn relative_files(root: &Path) -> Result<Vec<String>, SignatureError> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                dirs.push(path);
            } else if ft.is_file() {
                // Every path read here starts with `root`.
                let rel = path.strip_prefix(root).unwrap_or(&path);
                let rel = rel
                    .to_str()
                    .ok_or_else(|| SignatureError::BadPath(rel.to_path_buf()))?;
                out.push(rel.replace('\\', "/"));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Sign `dir` in place, writing `dir/SIGNATURE`.
///
/// # Errors
/// If the manifest can't be built or `SIGNATURE` can't be written.
pub fn sign_dir(dir: &Path, key: &SigningKey) -> Result<(), SignatureError> {
    let manifest = manifest(dir)?;
    let sig = key.sign(manifest.as_bytes());
    let text = format!(
        "gko-signature 1\nkey {}\nsig {}\n",
        hex::encode(key.verifying_key().to_bytes()),
        hex::encode(sig.to_bytes())
    );
    std::fs::write(dir.join(SIGNATURE_FILE), text)?;
    Ok(())
}

/// Verify `dir/SIGNATURE` against the contents and a set of trusted keys.
/// Returns the key that signed it.
///
/// # Errors
/// [`SignatureError`] if the signature is missing, malformed, untrusted or doesn't match.
pub fn verify_dir(dir: &Path, trusted: &[VerifyingKey]) -> Result<VerifyingKey, SignatureError> {
    let text = match std::fs::read_to_string(dir.join(SIGNATURE_FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(SignatureError::Missing),
        Err(e) => return Err(e.into()),
    };
    let mut lines = text.lines();
    if lines.next() != Some("gko-signature 1") {
        return Err(SignatureError::Malformed("header"));
    }
    let key_hex = lines
        .next()
        .and_then(|l| l.strip_prefix("key "))
        .ok_or(SignatureError::Malformed("key line"))?;
    let sig_hex = lines
        .next()
        .and_then(|l| l.strip_prefix("sig "))
        .ok_or(SignatureError::Malformed("sig line"))?;
    let key_bytes: [u8; 32] = hex::decode(key_hex)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(SignatureError::Malformed("key hex"))?;
    let sig_bytes: [u8; 64] = hex::decode(sig_hex)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(SignatureError::Malformed("sig hex"))?;
    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| SignatureError::Malformed("key"))?;
    if !trusted.iter().any(|t| t.as_bytes() == key.as_bytes()) {
        return Err(SignatureError::UntrustedKey);
    }
    let sig = Signature::from_bytes(&sig_bytes);
    let manifest = manifest(dir)?;
    key.verify(manifest.as_bytes(), &sig)
        .map_err(|_| SignatureError::Mismatch)?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SigningKey {
        SigningKey::generate(&mut rand::rngs::OsRng)
    }

    fn package() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("gko.json"), r#"{"id":"test"}"#).unwrap();
        std::fs::create_dir(dir.path().join("code")).unwrap();
        std::fs::write(dir.path().join("code/libpkg.so"), b"\x7fELF fake").unwrap();
        dir
    }

    #[test]
    fn sign_then_verify() {
        let (dir, k) = (package(), key());
        sign_dir(dir.path(), &k).unwrap();
        let signer = verify_dir(dir.path(), &[k.verifying_key()]).unwrap();
        assert_eq!(signer, k.verifying_key());
    }

    #[test]
    fn tampered_file_fails() {
        let (dir, k) = (package(), key());
        sign_dir(dir.path(), &k).unwrap();
        std::fs::write(dir.path().join("code/libpkg.so"), b"evil").unwrap();
        assert!(matches!(
            verify_dir(dir.path(), &[k.verifying_key()]),
            Err(SignatureError::Mismatch)
        ));
    }

    #[test]
    fn added_file_fails() {
        let (dir, k) = (package(), key());
        sign_dir(dir.path(), &k).unwrap();
        std::fs::write(dir.path().join("extra.txt"), b"x").unwrap();
        assert!(matches!(
            verify_dir(dir.path(), &[k.verifying_key()]),
            Err(SignatureError::Mismatch)
        ));
    }

    #[test]
    fn untrusted_key_fails() {
        let (dir, k) = (package(), key());
        sign_dir(dir.path(), &k).unwrap();
        assert!(matches!(
            verify_dir(dir.path(), &[key().verifying_key()]),
            Err(SignatureError::UntrustedKey)
        ));
    }

    #[test]
    fn missing_signature() {
        let dir = package();
        assert!(matches!(
            verify_dir(dir.path(), &[]),
            Err(SignatureError::Missing)
        ));
    }
}
