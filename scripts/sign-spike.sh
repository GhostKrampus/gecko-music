#!/usr/bin/env bash
# Sign the spike packages with one throwaway key and print its public key.
# The app must be built with --dart-define=GKO_SPIKE_KEY=<that key>.
set -euo pipefail
cd "$(dirname "$0")/.."
KEY="${SPIKE_KEY_FILE:-$(mktemp -u)}"
cargo run -q -p gko-cli -- keygen "$KEY" > /dev/null
for pkg in hello-native hello-dex; do
  if [ -d "app/assets/spike/$pkg" ]; then
    cargo run -q -p gko-cli -- sign "app/assets/spike/$pkg" "$KEY" > /dev/null
  fi
done
cargo run -q -p gko-cli -- pubkey "$KEY"
rm -f "$KEY"
