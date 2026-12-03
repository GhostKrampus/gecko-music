#!/usr/bin/env bash
# Build the Rust side for Android (arm64) and stage it for the APK.
#
#   scripts/build-native.sh [release|debug]
#
# Needs: rustup target aarch64-linux-android, cargo-ndk, ANDROID_NDK_HOME.
# Outputs:
#   app/android/app/src/main/jniLibs/arm64-v8a/libgecko_bridge.so
#   app/assets/spike/hello-native/libgko_hello_native.so (unsigned; see sign-spike.sh)
#   app/assets/packages/local-library/libgko_local_library.so (unsigned)
set -euo pipefail
cd "$(dirname "$0")/.."
PROFILE="${1:-release}"
FLAG=""; [ "$PROFILE" = "release" ] && FLAG="--release"

cargo ndk -t arm64-v8a -P 26 -o app/android/app/src/main/jniLibs build $FLAG -p gecko-bridge
cargo ndk -t arm64-v8a -P 26 build $FLAG -p gko-hello-native
cp "target/aarch64-linux-android/$PROFILE/libgko_hello_native.so" app/assets/spike/hello-native/
cargo ndk -t arm64-v8a -P 26 build $FLAG -p gko-local-library
cp "target/aarch64-linux-android/$PROFILE/libgko_local_library.so" app/assets/packages/local-library/
echo "native libraries staged ($PROFILE)"
