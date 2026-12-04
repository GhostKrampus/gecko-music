#!/usr/bin/env bash
# Build the Rust side for Android (arm64) and stage it for the APK.
#
#   scripts/build-native.sh [release|debug]
#
# Needs: rustup target aarch64-linux-android, cargo-ndk, ANDROID_NDK_HOME.
# Outputs:
#   app/android/app/src/main/jniLibs/arm64-v8a/libgecko_bridge.so
#   app/assets/spike/hello-native/libgko_hello_native.so (unsigned; see sign-spike.sh)
#   target/aarch64-linux-android/<profile>/libgko_*.so for every native package
#   in packages/ (packed by build-packages.sh)
set -euo pipefail
cd "$(dirname "$0")/.."
PROFILE="${1:-release}"
FLAG=""; [ "$PROFILE" = "release" ] && FLAG="--release"

cargo ndk -t arm64-v8a -P 26 -o app/android/app/src/main/jniLibs build $FLAG -p gecko-bridge
cargo ndk -t arm64-v8a -P 26 build $FLAG -p gko-hello-native
mkdir -p app/assets/spike/hello-native
cp packages/hello-native/package/gko.json app/assets/spike/hello-native/
cp "target/aarch64-linux-android/$PROFILE/libgko_hello_native.so" app/assets/spike/hello-native/
# Every native package: a crate in packages/<name>/ with a package/ folder.
for dir in packages/*/; do
  [ -f "$dir/Cargo.toml" ] && [ -f "$dir/package/gko.json" ] || continue
  crate=$(sed -n 's/^name = "\(.*\)"/\1/p' "$dir/Cargo.toml" | head -1)
  cargo ndk -t arm64-v8a -P 26 build $FLAG -p "$crate"
done
echo "native libraries staged ($PROFILE)"
