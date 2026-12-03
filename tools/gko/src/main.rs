//! `gko` CLI, phase 0 subset.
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
//! ```
//!
//! `new`, `build`, `test`, `doctor`, `pack` and `run` arrive in phase 3.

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
        _ => {
            eprintln!("usage: gko keygen|pubkey|sign|verify|pack|index|install|call ... (see source header)");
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
        let file = path.file_name().unwrap().to_string_lossy().to_string();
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
