//! `gko` CLI: keys, signing, packing, the store index, native calls and
//! new-package starters.
//!
//! ```text
//! gko keygen <secret-key-file>            write a new ed25519 key (hex), print the public key
//! gko pubkey <secret-key-file>            print the public key
//! gko sign <package-dir> <secret-key-file>
//! gko verify <package-dir> <public-key-hex>...
//! gko call <package-dir> <public-key-hex> <method> [json]
//! gko pack <package-dir> <out.gko>        zip a signed package folder
//! gko index <dir> <base-url>             write <dir>/index.json for the .gko files in <dir>
//! gko install <file.gko> <store-dir> <public-key-hex>...   verify and unpack
//! gko new widget <dir> <id> [name]       start a home-screen widget package
//! gko new source|service|lyrics|scrobbler <dir> <id> [name]
//!                                      start a native package (Rust, gko-sdk)
//! ```

use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use ed25519_dalek::{SigningKey, VerifyingKey};

fn read_secret(path: &Path) -> Result<SigningKey> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let bytes: [u8; 32] = hex::decode(text.trim())?
        .try_into()
        .map_err(|_| anyhow::anyhow!("secret key must be 32 bytes of hex"))?;
    Ok(SigningKey::from_bytes(&bytes))
}

fn parse_pub(hex_key: &str) -> Result<VerifyingKey> {
    let bytes: [u8; 32] = hex::decode(hex_key)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("public key must be 32 bytes of hex"))?;
    Ok(VerifyingKey::from_bytes(&bytes)?)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["keygen", out] => {
            let path = Path::new(out);
            if path.exists() {
                bail!("{out} already exists; refusing to overwrite a key");
            }
            let key = SigningKey::generate(&mut rand::rngs::OsRng);
            std::fs::write(path, hex::encode(key.to_bytes()))?;
            println!("{}", hex::encode(key.verifying_key().to_bytes()));
        }
        ["pubkey", secret] => {
            println!(
                "{}",
                hex::encode(read_secret(Path::new(secret))?.verifying_key().to_bytes())
            );
        }
        ["sign", dir, secret] => {
            gko_loader::sign_dir(Path::new(dir), &read_secret(Path::new(secret))?)?;
            println!("signed {dir}");
        }
        ["verify", dir, keys @ ..] if !keys.is_empty() => {
            let keys = keys
                .iter()
                .map(|k| parse_pub(k))
                .collect::<Result<Vec<_>>>()?;
            let signer = gko_loader::verify_dir(Path::new(dir), &keys)?;
            println!("ok: signed by {}", hex::encode(signer.to_bytes()));
        }
        ["pack", dir, out] => {
            let info = gko_loader::archive::pack(Path::new(dir), Path::new(out))?;
            println!("packed {} {} -> {out}", info.id, info.version);
        }
        ["index", dir, base] => {
            let n = write_index(Path::new(dir), base)?;
            println!("indexed {n} packages in {dir}/index.json");
        }
        ["install", file, store, keys @ ..] if !keys.is_empty() => {
            let keys = keys
                .iter()
                .map(|k| parse_pub(k))
                .collect::<Result<Vec<_>>>()?;
            let inst = gko_loader::archive::install(Path::new(file), Path::new(store), &keys)?;
            println!(
                "installed {} {} in {}",
                inst.info.id,
                inst.info.version,
                inst.dir.display()
            );
        }
        ["call", dir, key, method, rest @ ..] => {
            let input: serde_json::Value = match rest.first() {
                Some(j) => serde_json::from_str(j)?,
                None => serde_json::json!({}),
            };
            let tmp = std::env::temp_dir().join("gko-cli");
            let crash = Arc::new(gko_loader::CrashGuard::open(&tmp.join("crash"))?);
            let pkg = gko_loader::NativePackage::load(
                Path::new(dir),
                &tmp.join("native"),
                &[parse_pub(key)?],
                crash,
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&pkg.call(method, &input)?)?
            );
        }
        ["new", "widget", dir, id, rest @ ..] => {
            let name = if rest.is_empty() {
                "My Widget".to_string()
            } else {
                rest.join(" ")
            };
            new_widget(Path::new(dir), id, &name)?;
            println!("made {dir}: edit widget.json, then preview it with scripts/widget-preview.sh {dir}");
        }
        ["new", kind @ ("source" | "service" | "lyrics" | "scrobbler"), dir, id, rest @ ..] => {
            let name = if rest.is_empty() {
                "My Package".to_string()
            } else {
                rest.join(" ")
            };
            new_native(kind, Path::new(dir), id, &name)?;
            println!("made {dir}: cargo test there, then build for phones with cargo ndk -t arm64-v8a build --release (see docs/sdk.md)");
        }
        _ => {
            eprintln!("usage: gko keygen|pubkey|sign|verify|pack|index|install|call|new ... (see source header)");
            std::process::exit(2);
        }
    }
    Ok(())
}

/// The marketplace index: one entry per `.gko` in `dir`, newest version of
/// each id.
fn write_index(dir: &Path, base: &str) -> Result<usize> {
    let mut entries: Vec<serde_json::Value> = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "gko"))
        .collect();
    names.sort();
    for path in names {
        let tmp = tempfile::tempdir()?;
        gko_loader::archive::unpack(&path, tmp.path())?;
        let info = gko_loader::archive::PackageInfo::read(tmp.path())?;
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(tmp.path().join("gko.json"))?)?;
        let sig = std::fs::read_to_string(tmp.path().join(gko_loader::SIGNATURE_FILE))?;
        let signer = sig
            .lines()
            .find_map(|l| l.strip_prefix("key "))
            .unwrap_or_default()
            .to_string();
        let bytes = std::fs::read(&path)?;
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| anyhow::anyhow!("{} has no file name", path.display()))?;
        entries.push(serde_json::json!({
            "id": info.id,
            "name": info.name,
            "version": info.version,
            "description": info.description,
            "capabilities": info.capabilities,
            "author": raw.get("author").cloned().unwrap_or(serde_json::Value::Null),
            "file": file,
            "url": format!("{}/{}", base.trim_end_matches('/'), file),
            "size": bytes.len(),
            "blake3": blake3::hash(&bytes).to_hex().to_string(),
            "signer": signer,
        }));
    }
    let index = serde_json::json!({ "gko-index": 1, "packages": entries });
    std::fs::write(
        dir.join("index.json"),
        serde_json::to_string_pretty(&index)?,
    )?;
    Ok(entries.len())
}

/// Native starters in sdk/rust/templates, built in: (lib.rs, gko.json).
const NATIVE_TEMPLATES: [(&str, &str, &str); 4] = [
    (
        "source",
        include_str!("../../../sdk/rust/templates/source/src/lib.rs"),
        include_str!("../../../sdk/rust/templates/source/package/gko.json"),
    ),
    (
        "service",
        include_str!("../../../sdk/rust/templates/service/src/lib.rs"),
        include_str!("../../../sdk/rust/templates/service/package/gko.json"),
    ),
    (
        "lyrics",
        include_str!("../../../sdk/rust/templates/lyrics/src/lib.rs"),
        include_str!("../../../sdk/rust/templates/lyrics/package/gko.json"),
    ),
    (
        "scrobbler",
        include_str!("../../../sdk/rust/templates/scrobbler/src/lib.rs"),
        include_str!("../../../sdk/rust/templates/scrobbler/package/gko.json"),
    ),
];

fn check_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.contains('.')
        && id.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' || c == '_'
        });
    if !ok {
        bail!("the id must be lower case and dotted, like com.you.my-package");
    }
    Ok(())
}

/// A native package crate: Cargo.toml, src/lib.rs and package/gko.json.
fn new_native(kind: &str, dir: &Path, id: &str, name: &str) -> Result<()> {
    check_id(id)?;
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        bail!("{} is not empty", dir.display());
    }
    let (_, lib, manifest) = NATIVE_TEMPLATES
        .iter()
        .find(|t| t.0 == kind)
        .ok_or_else(|| anyhow::anyhow!("unknown package kind {kind}"))?;
    let example = format!("com.example.{kind}");
    let crate_name = id.rsplit('.').next().unwrap_or("package").replace('_', "-");
    let lib_name = crate_name.replace('-', "_");
    std::fs::create_dir_all(dir.join("src"))?;
    std::fs::create_dir_all(dir.join("package"))?;
    std::fs::write(dir.join("src/lib.rs"), lib.replace(&example, id))?;
    let mut m: serde_json::Value = serde_json::from_str(manifest)?;
    m["id"] = id.into();
    m["name"] = name.into();
    m["native"] = serde_json::json!({ "android-aarch64": format!("lib{lib_name}.so") });
    std::fs::write(
        dir.join("package/gko.json"),
        serde_json::to_string_pretty(&m)? + "\n",
    )?;
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
publish = false

[lib]
name = "{lib_name}"
crate-type = ["cdylib", "rlib"]

[dependencies]
gko-sdk = {{ git = "https://github.com/GhostKrampus/gecko-music" }}

[profile.release]
lto = "thin"
strip = "debuginfo"
"#
        ),
    )?;
    Ok(())
}

/// The starter widget in sdk/widgets/template, built in.
const WIDGET_TEMPLATE: &str = include_str!("../../../sdk/widgets/template/widget.json");
const WIDGET_README: &str = include_str!("../../../sdk/widgets/template/README.md");

fn new_widget(dir: &Path, id: &str, name: &str) -> Result<()> {
    check_id(id)?;
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        bail!("{} is not empty", dir.display());
    }
    std::fs::create_dir_all(dir)?;
    let manifest = serde_json::json!({
        "gko": 1,
        "id": id,
        "name": name,
        "version": "1.0.0",
        "api": "gko:host@0.1",
        "description": format!("{name}, a home-screen widget for Gecko."),
        "capabilities": ["ui.widget"],
        "widget": "widget.json",
        "author": "You",
    });
    std::fs::write(
        dir.join("gko.json"),
        serde_json::to_string_pretty(&manifest)? + "\n",
    )?;
    let mut widget: serde_json::Value = serde_json::from_str(WIDGET_TEMPLATE)?;
    widget["name"] = serde_json::Value::String(name.to_string());
    std::fs::write(
        dir.join("widget.json"),
        serde_json::to_string_pretty(&widget)? + "\n",
    )?;
    std::fs::write(
        dir.join("README.md"),
        WIDGET_README.replace("My Widget", name),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(store: &Path, key: &SigningKey, id: &str) -> std::path::PathBuf {
        let src = tempfile::tempdir().unwrap();
        std::fs::write(
            src.path().join("gko.json"),
            format!(
                r#"{{"gko":1,"id":"{id}","name":"Test","version":"1.0.0","capabilities":["ui.player"],"author":"Me"}}"#
            ),
        )
        .unwrap();
        std::fs::write(src.path().join("player.json"), "{}").unwrap();
        gko_loader::sign_dir(src.path(), key).unwrap();
        let out = store.join(format!("{id}.gko"));
        gko_loader::archive::pack(src.path(), &out).unwrap();
        out
    }

    #[test]
    fn index_lists_every_package_with_hash_and_signer() {
        let store = tempfile::tempdir().unwrap();
        let key = SigningKey::from_bytes(&[7; 32]);
        let a = packed(store.path(), &key, "com.test.a");
        packed(store.path(), &key, "com.test.b");
        std::fs::write(store.path().join("notes.txt"), "not a package").unwrap();

        assert_eq!(
            write_index(store.path(), "https://cdn.example/gko/").unwrap(),
            2
        );
        let index: serde_json::Value =
            serde_json::from_slice(&std::fs::read(store.path().join("index.json")).unwrap())
                .unwrap();
        let first = &index["packages"][0];
        assert_eq!(first["id"], "com.test.a");
        assert_eq!(first["url"], "https://cdn.example/gko/com.test.a.gko");
        assert_eq!(first["author"], "Me");
        assert_eq!(
            first["blake3"],
            blake3::hash(&std::fs::read(a).unwrap())
                .to_hex()
                .to_string()
        );
        assert_eq!(first["signer"], hex::encode(key.verifying_key().to_bytes()));
        assert_eq!(index["packages"][1]["id"], "com.test.b");
    }

    #[test]
    fn ids_must_be_lower_case_and_dotted() {
        for good in ["com.you.thing", "a.b-c", "x.y_z9"] {
            assert!(check_id(good).is_ok(), "{good}");
        }
        for bad in ["", "nodot", "Com.you", "com.you/../x", "com you.x"] {
            assert!(check_id(bad).is_err(), "{bad}");
        }
    }
}
