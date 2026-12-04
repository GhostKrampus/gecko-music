//! `.gko` files: a signed package folder in a zip archive.
//!
//! [`pack`] zips a signed folder. [`install`] unpacks a `.gko` into a
//! staging folder (refusing absolute paths, `..`, links and oversized
//! contents), checks the signature against the trusted keys and only then
//! moves it into `<store>/<id>`, replacing an older version in one step.

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

use crate::signature::{verify_dir, SignatureError, SIGNATURE_FILE};

/// Archive limits: big enough for a native package with pictures, small
/// enough that a broken download can't fill the phone.
pub const MAX_FILES: usize = 4000;
pub const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ArchiveError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a .gko archive: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("unsafe path in archive: {0}")]
    UnsafePath(String),
    #[error("archive is too large ({0})")]
    TooLarge(&'static str),
    #[error("signature: {0}")]
    Signature(#[from] SignatureError),
    #[error("gko.json: {0}")]
    Manifest(String),
    #[error("{0} is not signed; run `gko sign` first")]
    Unsigned(PathBuf),
}

/// The parts of `gko.json` the store needs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[non_exhaustive]
pub struct PackageInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

impl PackageInfo {
    /// Read the package's `gko.json`.
    ///
    /// # Errors
    /// [`ArchiveError::Manifest`] if `gko.json` is missing or invalid.
    pub fn read(dir: &Path) -> Result<PackageInfo, ArchiveError> {
        let text = std::fs::read_to_string(dir.join("gko.json"))
            .map_err(|e| ArchiveError::Manifest(format!("missing or unreadable: {e}")))?;
        let info: PackageInfo =
            serde_json::from_str(&text).map_err(|e| ArchiveError::Manifest(e.to_string()))?;
        if !valid_id(&info.id) {
            return Err(ArchiveError::Manifest(format!("bad id {:?}", info.id)));
        }
        Ok(info)
    }
}

/// `com.you.thing`: lower case, dotted, at least two parts.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    parts.len() >= 2
        && id.len() <= 128
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

/// Zip the signed folder `dir` into `out`.
///
/// # Errors
/// [`ArchiveError::Unsigned`] for an unsigned directory, or IO and zip errors.
pub fn pack(dir: &Path, out: &Path) -> Result<PackageInfo, ArchiveError> {
    if !dir.join(SIGNATURE_FILE).is_file() {
        return Err(ArchiveError::Unsigned(dir.to_path_buf()));
    }
    let info = PackageInfo::read(dir)?;
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    files.sort();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(out)?);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    for rel in files {
        zip.start_file(rel.as_str(), opts)?;
        let mut f = std::fs::File::open(dir.join(&rel))?;
        std::io::copy(&mut f, &mut zip)?;
    }
    zip.finish()?.flush()?;
    Ok(info)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_dir() {
            walk(root, &entry.path(), out)?;
        } else if ft.is_file() {
            let rel = entry
                .path()
                .strip_prefix(root)
                .expect("under root")
                .to_path_buf();
            if let Some(s) = rel.to_str() {
                out.push(s.replace('\\', "/"));
            }
        }
    }
    Ok(())
}

/// A relative, normal path from an archive entry name, or an error.
fn safe_path(name: &str) -> Result<PathBuf, ArchiveError> {
    let p = Path::new(name);
    if name.is_empty() || name.contains('\\') || name.contains('\0') {
        return Err(ArchiveError::UnsafePath(name.into()));
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return Err(ArchiveError::UnsafePath(name.into())),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(ArchiveError::UnsafePath(name.into()));
    }
    Ok(out)
}

/// Unpack `archive` into the empty folder `dest` (no signature check).
///
/// # Errors
/// [`ArchiveError::UnsafePath`] or [`ArchiveError::TooLarge`] for hostile archives, or IO and zip errors.
pub fn unpack(archive: &Path, dest: &Path) -> Result<(), ArchiveError> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    if zip.len() > MAX_FILES {
        return Err(ArchiveError::TooLarge("too many files"));
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name().to_string();
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() {
            return Err(ArchiveError::UnsafePath(name));
        }
        let rel = safe_path(&name)?;
        if entry.size() > MAX_FILE_BYTES {
            return Err(ArchiveError::TooLarge("a file is too large"));
        }
        let target = dest.join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = std::fs::File::create(&target)?;
        // Count real bytes, not the header's claim.
        let mut buf = [0u8; 64 * 1024];
        let mut written = 0u64;
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            written += n as u64;
            total += n as u64;
            if written > MAX_FILE_BYTES {
                return Err(ArchiveError::TooLarge("a file is too large"));
            }
            if total > MAX_TOTAL_BYTES {
                return Err(ArchiveError::TooLarge("contents are too large"));
            }
            out.write_all(&buf[..n])?;
        }
    }
    Ok(())
}

/// An installed package.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Installed {
    pub info: PackageInfo,
    pub dir: PathBuf,
    pub signer: VerifyingKey,
}

/// Verify and install `archive` into `store/<id>`. A package already there
/// is replaced only after the new one checks out.
///
/// # Errors
/// If the archive won't unpack, isn't signed by a trusted key, or its manifest is invalid.
pub fn install(
    archive: &Path,
    store: &Path,
    trusted: &[VerifyingKey],
) -> Result<Installed, ArchiveError> {
    std::fs::create_dir_all(store)?;
    let staging = store.join(format!(".staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let result = (|| {
        unpack(archive, &staging)?;
        let signer = verify_dir(&staging, trusted)?;
        let info = PackageInfo::read(&staging)?;
        let dest = store.join(&info.id);
        let old = store.join(format!(".old-{}", info.id));
        let _ = std::fs::remove_dir_all(&old);
        if dest.exists() {
            std::fs::rename(&dest, &old)?;
        }
        if let Err(e) = std::fs::rename(&staging, &dest) {
            if old.exists() {
                let _ = std::fs::rename(&old, &dest);
            }
            return Err(e.into());
        }
        let _ = std::fs::remove_dir_all(&old);
        Ok(Installed {
            info,
            dir: dest,
            signer,
        })
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// Installed packages whose signature still checks out. Broken ones are
/// left out (a later install replaces them).
#[must_use]
pub fn list(store: &Path, trusted: &[VerifyingKey]) -> Vec<Installed> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(store) else {
        return out;
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with('.') || !entry.path().is_dir() {
            continue;
        }
        let dir = entry.path();
        if let (Ok(signer), Ok(info)) = (verify_dir(&dir, trusted), PackageInfo::read(&dir)) {
            if info.id == name {
                out.push(Installed { info, dir, signer });
            }
        }
    }
    out.sort_by(|a, b| a.info.id.cmp(&b.info.id));
    out
}

/// Remove `store/<id>`.
///
/// # Errors
/// If the package directory can't be deleted.
pub fn remove(store: &Path, id: &str) -> Result<(), ArchiveError> {
    if !valid_id(id) {
        return Err(ArchiveError::Manifest(format!("bad id {id:?}")));
    }
    let dir = store.join(id);
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::sign_dir;
    use ed25519_dalek::SigningKey;

    fn package(dir: &Path, id: &str, version: &str) {
        std::fs::create_dir_all(dir.join("images")).unwrap();
        std::fs::write(
            dir.join("gko.json"),
            format!(r#"{{"gko":1,"id":"{id}","name":"Test","version":"{version}","capabilities":["ui.player"]}}"#),
        )
        .unwrap();
        std::fs::write(dir.join("player.json"), "{}").unwrap();
        std::fs::write(dir.join("images/a.png"), [1u8, 2, 3]).unwrap();
    }

    #[test]
    fn pack_install_update_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        let src = tmp.path().join("src");
        package(&src, "com.test.player", "1.0.0");
        assert!(matches!(
            pack(&src, &tmp.path().join("x.gko")),
            Err(ArchiveError::Unsigned(_))
        ));
        sign_dir(&src, &key).unwrap();
        let gko = tmp.path().join("p.gko");
        let info = pack(&src, &gko).unwrap();
        assert_eq!(info.id, "com.test.player");

        let store = tmp.path().join("store");
        let trusted = [key.verifying_key()];
        let inst = install(&gko, &store, &trusted).unwrap();
        assert_eq!(inst.info.version, "1.0.0");
        assert!(store.join("com.test.player/images/a.png").is_file());

        // Update in place.
        package(&src, "com.test.player", "1.1.0");
        sign_dir(&src, &key).unwrap();
        pack(&src, &gko).unwrap();
        install(&gko, &store, &trusted).unwrap();
        let all = list(&store, &trusted);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].info.version, "1.1.0");

        remove(&store, "com.test.player").unwrap();
        assert!(list(&store, &trusted).is_empty());
    }

    #[test]
    fn untrusted_or_tampered_is_refused_and_keeps_the_old_one() {
        let tmp = tempfile::tempdir().unwrap();
        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        let other = SigningKey::generate(&mut rand::rngs::OsRng);
        let src = tmp.path().join("src");
        package(&src, "com.test.player", "1.0.0");
        sign_dir(&src, &key).unwrap();
        let good = tmp.path().join("good.gko");
        pack(&src, &good).unwrap();
        let store = tmp.path().join("store");
        install(&good, &store, &[key.verifying_key()]).unwrap();

        // Signed by someone else.
        assert!(install(&good, &store, &[other.verifying_key()]).is_err());
        // Changed after signing.
        std::fs::write(src.join("player.json"), "{\"evil\":1}").unwrap();
        let bad = tmp.path().join("bad.gko");
        pack(&src, &bad).unwrap();
        assert!(matches!(
            install(&bad, &store, &[key.verifying_key()]),
            Err(ArchiveError::Signature(_))
        ));
        assert_eq!(list(&store, &[key.verifying_key()]).len(), 1);
        assert_eq!(
            std::fs::read_to_string(store.join("com.test.player/player.json")).unwrap(),
            "{}"
        );
    }

    #[test]
    fn unsafe_paths_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let gko = tmp.path().join("evil.gko");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&gko).unwrap());
        zip.start_file("../escape.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"x").unwrap();
        zip.finish().unwrap();
        let dest = tmp.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        assert!(matches!(
            unpack(&gko, &dest),
            Err(ArchiveError::UnsafePath(_))
        ));
        assert!(!tmp.path().join("escape.txt").exists());
        assert!(safe_path("/abs").is_err());
        assert!(safe_path("a/./b").is_ok());
        assert!(valid_id("app.gecko.player-signal"));
        assert!(!valid_id("Bad.ID"));
    }
}
