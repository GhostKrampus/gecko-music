//! Installed `.gko` packages: install a downloaded file, list, remove.
//! Dart downloads; Rust checks the signature before anything is unpacked
//! into the store.

use std::path::PathBuf;

use gecko_core::Core;
use gko_loader::archive;

/// One installed package.
pub struct StorePackage {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub capabilities: Vec<String>,
    /// Folder the package was unpacked into.
    pub dir: String,
    /// Hex key that signed it.
    pub signer: String,
}

fn store_path() -> anyhow::Result<PathBuf> {
    Ok(Core::get()?.data_dir().join("packages/store"))
}

/// `keys`: trusted public keys, hex, separated by commas.
pub(crate) fn trusted(keys: &str) -> anyhow::Result<Vec<ed25519_dalek::VerifyingKey>> {
    keys.split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(crate::spike::parse_key)
        .collect()
}

impl From<archive::Installed> for StorePackage {
    fn from(i: archive::Installed) -> Self {
        StorePackage {
            id: i.info.id,
            name: i.info.name,
            version: i.info.version,
            description: i.info.description,
            capabilities: i.info.capabilities,
            dir: i.dir.to_string_lossy().into_owned(),
            signer: hex::encode(i.signer.to_bytes()),
        }
    }
}

/// Verify the `.gko` at `file` and install it (replacing an older version).
pub fn store_install(file: String, trusted_keys: String) -> anyhow::Result<StorePackage> {
    let keys = trusted(&trusted_keys)?;
    let inst = archive::install(std::path::Path::new(&file), &store_path()?, &keys)?;
    Ok(inst.into())
}

/// Installed packages whose signature still checks out.
pub fn store_installed(trusted_keys: String) -> anyhow::Result<Vec<StorePackage>> {
    let keys = trusted(&trusted_keys)?;
    Ok(archive::list(&store_path()?, &keys)
        .into_iter()
        .map(Into::into)
        .collect())
}

pub fn store_remove(id: String) -> anyhow::Result<()> {
    Ok(archive::remove(&store_path()?, &id)?)
}
