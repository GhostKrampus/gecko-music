//! End-to-end spike on the host: build the hello-native package, sign it,
//! load it through the loader and call it. The same flow runs on phones in
//! the Android instrumentation test.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ed25519_dalek::SigningKey;
use gko_loader::{native::device_key, sign_dir, CrashGuard, LoadError, NativePackage};

fn workspace_target() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../../target"))
}

fn build_hello() -> PathBuf {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = Command::new(cargo)
        .args(["build", "-p", "gko-hello-native"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("run cargo");
    assert!(status.success());
    let name = format!(
        "{}gko_hello_native{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    workspace_target().join("debug").join(name)
}

fn package(dir: &Path, lib: &Path, key: &SigningKey) {
    let manifest = format!(
        r#"{{"gko":1,"id":"app.gecko.test.hello-native","version":"0.1.0","native":{{"{}":"code/lib/libhello.so"}}}}"#,
        device_key()
    );
    std::fs::write(dir.join("gko.json"), manifest).unwrap();
    std::fs::create_dir_all(dir.join("code/lib")).unwrap();
    std::fs::copy(lib, dir.join("code/lib/libhello.so")).unwrap();
    sign_dir(dir, key).unwrap();
}

#[test]
fn signed_native_package_loads_and_runs() {
    let lib = build_hello();
    let key = SigningKey::generate(&mut rand::rngs::OsRng);
    let pkg_dir = tempfile::tempdir().unwrap();
    package(pkg_dir.path(), &lib, &key);
    let state = tempfile::tempdir().unwrap();
    let crash = Arc::new(CrashGuard::open(&state.path().join("crash")).unwrap());

    let pkg = NativePackage::load(
        pkg_dir.path(),
        &state.path().join("native"),
        &[key.verifying_key()],
        crash,
    )
    .expect("load");
    assert_eq!(pkg.id, "app.gecko.test.hello-native");
    assert!(std::fs::metadata(&pkg.library_path)
        .unwrap()
        .permissions()
        .readonly());

    let out = pkg
        .call("hello", &serde_json::json!({"name": "Gecko"}))
        .unwrap();
    assert_eq!(out["greeting"], "Hello, Gecko, from native code");
    assert!(out["host_time_ms"].as_u64().unwrap() > 0);
    assert_eq!(
        pkg.call("add", &serde_json::json!({"a": 2, "b": 40}))
            .unwrap()["sum"],
        42
    );
    assert!(pkg.call("nope", &serde_json::json!({})).is_err());
    assert!(pkg.call("add", &serde_json::json!({"a": "x"})).is_err());
}

#[test]
fn unofficial_key_cannot_load_native_code() {
    let lib = build_hello();
    let key = SigningKey::generate(&mut rand::rngs::OsRng);
    let official = SigningKey::generate(&mut rand::rngs::OsRng);
    let pkg_dir = tempfile::tempdir().unwrap();
    package(pkg_dir.path(), &lib, &key);
    let state = tempfile::tempdir().unwrap();
    let crash = Arc::new(CrashGuard::open(&state.path().join("crash")).unwrap());
    let err = NativePackage::load(
        pkg_dir.path(),
        &state.path().join("native"),
        &[official.verifying_key()],
        crash,
    )
    .err()
    .expect("must refuse");
    assert!(matches!(err, LoadError::Signature(_)), "{err}");
}
