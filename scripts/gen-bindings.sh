#!/usr/bin/env bash
# Regenerate both bindings after changing the bridge API.
set -euo pipefail
cd "$(dirname "$0")/.."
(cd app && flutter_rust_bridge_codegen generate)
cargo build -p gecko-bridge
cargo run -q -p uniffi-bindgen -- generate --library target/debug/libgecko_bridge.so \
  --language kotlin --out-dir app/android/app/src/main/kotlin --no-format
cargo fmt --all
