#!/usr/bin/env bash
# Build the hello-dex test package's Android code.
#
# Needs: a JDK (javac) and Android build-tools (d8), found through
# ANDROID_HOME or ANDROID_SDK_ROOT. Output:
#   app/assets/spike/hello-dex/classes.dex (unsigned; see sign-spike.sh)
#
# The package compiles against the SDK interfaces in the app's sources, but
# they are not put in its dex: the app provides them at run time.
set -euo pipefail
cd "$(dirname "$0")/.."
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:?set ANDROID_HOME}}"
D8="$(ls -d "$SDK"/build-tools/*/ | sort -V | tail -1)d8"
OUT="$(mktemp -d)"
trap 'rm -rf "$OUT"' EXIT

javac --release 11 -d "$OUT/classes" \
  app/android/app/src/main/java/app/gecko/sdk/*.java \
  $(find packages/hello-dex/src -name '*.java')
mkdir -p "$OUT/dex"
"$D8" --release --min-api 26 --output "$OUT/dex" \
  $(find "$OUT/classes/app/gecko/pkg" -name '*.class')
mkdir -p app/assets/spike/hello-dex
cp packages/hello-dex/package/gko.json app/assets/spike/hello-dex/
cp "$OUT/dex/classes.dex" app/assets/spike/hello-dex/classes.dex
echo "hello-dex staged"
