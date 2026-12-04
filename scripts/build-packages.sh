#!/usr/bin/env bash
# Build, sign and pack every official .gko package, and write the
# marketplace index.
#
#   scripts/build-packages.sh <out-dir> <secret-key-file> [base-url]
#
# Packages:
#   packages/players/<name>/          data-only players (copied as they are)
#   packages/widgets/<name>/          home-screen widgets (data only)
#   packages/screens/                 the main screens (data only)
#   packages/looks/<name>/            looks for the screens (data only)
#   packages/hello-*/                 test packages for the developer screen
#                                     (not published; see sign-spike.sh)
#   packages/<native>/package/        native packages (local-library, navidrome,
#                                     lyrics…): gko.json + the arm64 library
#                                     from scripts/build-native.sh (release)
#
# Output: <out-dir>/<id>-<version>.gko for each package and
# <out-dir>/index.json listing them with download URLs under base-url.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="$1"
KEY="$2"
BASE="${3:-https://raw.githubusercontent.com/GhostKrampus/gecko-music/store/packages}"
GKO="cargo run -q -p gko-cli --"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$OUT"
rm -f "$OUT"/*.gko "$OUT"/index.json

pack() {
  local dir="$1"
  local id version
  id=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "$dir/gko.json")
  version=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$dir/gko.json")
  rm -f "$dir/SIGNATURE"
  $GKO sign "$dir" "$KEY" > /dev/null
  $GKO pack "$dir" "$OUT/$id-$version.gko"
}

for src in packages/players/*/; do
  name=$(basename "$src")
  cp -r "$src" "$STAGE/$name"
  pack "$STAGE/$name"
done

for src in packages/widgets/*/; do
  name="widget-$(basename "$src")"
  cp -r "$src" "$STAGE/$name"
  pack "$STAGE/$name"
done

cp -r packages/screens "$STAGE/screens"
pack "$STAGE/screens"

for src in packages/looks/*/; do
  name="look-$(basename "$src")"
  cp -r "$src" "$STAGE/$name"
  pack "$STAGE/$name"
done

for dir in packages/*/; do
  [ -f "$dir/Cargo.toml" ] && [ -f "$dir/package/gko.json" ] || continue
  name=$(basename "$dir")
  # The hello-* test packages ship inside the app (sign-spike.sh), not the store.
  case "$name" in hello-*) continue ;; esac
  lib=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["native"]["android-aarch64"])' "$dir/package/gko.json")
  LIB="target/aarch64-linux-android/release/$lib"
  if [ -f "$LIB" ]; then
    cp -r "$dir/package" "$STAGE/$name"
    cp "$LIB" "$STAGE/$name/"
    pack "$STAGE/$name"
  else
    echo "skipping $name: $LIB not built (run scripts/build-native.sh release)" >&2
  fi
done

$GKO index "$OUT" "$BASE"
