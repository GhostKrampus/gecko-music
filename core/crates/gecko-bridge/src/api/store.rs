//! Installed `.gko` packages: install a downloaded file, list, remove.
//! Dart downloads; Rust checks the signature before anything is unpacked
//! into the store.

use crate::api::error::BridgeError;
use std::path::PathBuf;

use gecko_core::Core;
use gko_loader::archive;

/// One installed package.
#[non_exhaustive]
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

fn store_path() -> Result<PathBuf, BridgeError> {
    Ok(Core::get()?.packages().store_dir())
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

/// Verify the `.gko` at `file` against the core's trusted keys and install
/// it (replacing an older version).
pub fn store_install(file: String) -> Result<StorePackage, BridgeError> {
    let inst = Core::get()?
        .packages()
        .install(std::path::Path::new(&file))?;
    Ok(inst.into())
}

/// Installed packages whose signature still checks out.
pub fn store_installed() -> Result<Vec<StorePackage>, BridgeError> {
    Ok(Core::get()?
        .packages()
        .installed()
        .into_iter()
        .map(Into::into)
        .collect())
}

pub fn store_remove(id: String) -> Result<(), BridgeError> {
    Ok(archive::remove(&store_path()?, &id)?)
}
