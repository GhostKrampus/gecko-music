# Gecko

A music player for Android with a Flutter UI and a Rust core. The app ships as
a small kernel that opens to a plugin store; almost every feature is a signed
`.gko` extension.

Status: in development. Playback (bit-perfect where the route allows,
hi-res, DSD, gapless, HTTP/HLS/DASH), the library, Android Auto and the
lockscreen run on the core; screens, players, looks, widgets, the Local
Library, Navidrome and lyrics ship as `.gko` packages. See `docs/README.md`.

## Layout

| Path | What |
| --- | --- |
| `core/crates/gecko-core` | The Rust core: the only owner of playback, queue, library and package hosting |
| `core/crates/gecko-audio` | Audio engine: decoding, DSD, HTTP/HLS/DASH sources, output routes |
| `core/crates/gecko-bridge` | `libgecko_bridge.so`: flutter_rust_bridge API for Dart + UniFFI API for Kotlin over one shared core |
| `core/crates/gko-abi` | C-ABI tables between the host and native `.gko` packages |
| `core/crates/gko-loader` | Signature checks, native package loading, crash tracking |
| `app/` | Flutter app; `app/android` is the Kotlin shell (headless core start, Media3 session, Android Auto, widgets) |
| `packages/` | Official `.gko` packages (players, screens, looks, widgets, Local Library, Navidrome, lyrics), published to the Store by CI; `hello-*` are test packages for the developer screen. See `docs/packages.md` |
| `sdk/` | Package SDKs: `sdk/rust/gko-sdk` and templates for native packages, `sdk/widgets` for widgets; see `docs/sdk.md` |
| `tools/gko` | The `gko` CLI: keys, sign, verify, pack, index, install, call, new |
| `tools/uniffi-bindgen` | Generates the Kotlin bindings for `gecko-bridge` |
| `docs/` | Guides: packages, SDK, players, screens, widgets, lyrics, system design |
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

## Signing secrets

`GKO_SIGNING_KEY`: signs the official `.gko` packages (see `docs/packages.md`).

APK release signing:

`GECKO_KEYSTORE_B64`, `GECKO_KEYSTORE_PASSWORD`, `GECKO_KEY_ALIAS`,
`GECKO_KEY_PASSWORD`. Without them, tag builds fall back to debug signing.
