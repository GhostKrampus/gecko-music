//! `gko` CLI, phase 0 subset.
//!
//! ```text
//! gko keygen <secret-key-file>            write a new ed25519 key (hex), print the public key
//! gko pubkey <secret-key-file>            print the public key
//! gko sign <package-dir> <secret-key-file>
//! gko verify <package-dir> <public-key-hex>...
//! gko call <package-dir> <public-key-hex> <method> [json]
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
            eprintln!("usage: gko keygen|pubkey|sign|verify|call ... (see source header)");
            std::process::exit(2);
        }
    }
    Ok(())
}
