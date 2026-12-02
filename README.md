# Gecko

A music player for Android with a Flutter UI and a Rust core. The app ships as
a small kernel that opens to a plugin store; almost every feature is a signed
`.gko` extension.

Status: **phase 0 (foundations)**. See `docs/README.md` for the plan.

## Layout

| Path | What |
| --- | --- |
| `core/crates/gecko-core` | The Rust core: the only owner of playback, queue and library |
| `core/crates/gecko-bridge` | `libgecko_bridge.so`: flutter_rust_bridge API for Dart + UniFFI API for Kotlin over one shared core |
| `core/crates/gko-abi` | C-ABI tables between the host and native `.gko` packages |
| `core/crates/gko-loader` | Signature checks, native package loading, crash tracking |
| `app/` | Flutter app; `app/android` is the Kotlin shell (headless core start, later Media3, Android Auto, Cast) |
| `packages/` | Official `.gko` packages (phase 0: `hello-native` test package) |
| `tools/gko` | The `gko` CLI (phase 0: keygen, sign, verify, call) |
| `sdk/` | .gko SDK (phase 3) |
| `scripts/` | Build helpers |

## Build

Rust tests (any machine):

```bash
cargo test --workspace
```

Android APK: CI builds an arm64 APK on every push and pull request (artifact
`gecko-arm64-apk`). Tags `v*` publish a signed pre-release. Locally you need
the Android SDK + NDK, `cargo-ndk` and Flutter 3.50.1:

```bash
scripts/build-native.sh release
KEY=$(scripts/sign-spike.sh)
cd app && flutter build apk --release --target-platform android-arm64 --dart-define=GKO_SPIKE_KEY=$KEY
```

After changing `core/crates/gecko-bridge/src/api` or `src/kotlin.rs`, run
`scripts/gen-bindings.sh` (needs `flutter_rust_bridge_codegen` 2.13.0).

## Release signing secrets

`GECKO_KEYSTORE_B64`, `GECKO_KEYSTORE_PASSWORD`, `GECKO_KEY_ALIAS`,
`GECKO_KEY_PASSWORD`. Without them, tag builds fall back to debug signing.
