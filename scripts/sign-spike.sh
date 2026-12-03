#!/usr/bin/env bash
# Sign the bundled packages (spikes and official packages) with one
# throwaway dev key and print its public key.
# The app must be built with --dart-define=GKO_SPIKE_KEY=<that key>.
set -euo pipefail
cd "$(dirname "$0")/.."
KEY="${SPIKE_KEY_FILE:-$(mktemp -u)}"
cargo run -q -p gko-cli -- keygen "$KEY" > /dev/null
for dir in app/assets/spike/hello-native app/assets/spike/hello-dex app/assets/packages/*/; do
  if [ -d "$dir" ]; then
    cargo run -q -p gko-cli -- sign "${dir%/}" "$KEY" > /dev/null
  fi
done
cargo run -q -p gko-cli -- pubkey "$KEY"
rm -f "$KEY"
