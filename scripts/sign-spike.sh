#!/usr/bin/env bash
# Sign the bundled spike packages and print the signing public key.
# SPIKE_KEY_FILE: an existing secret key file to use (CI passes the package
# signing key); without it a throwaway key is made and deleted.
# The app must be built with --dart-define=GKO_SPIKE_KEY=<that key>.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ -n "${SPIKE_KEY_FILE:-}" ] && [ -f "$SPIKE_KEY_FILE" ]; then
  KEY="$SPIKE_KEY_FILE"; KEEP=1
else
  KEY="$(mktemp -u)"; KEEP=0
  cargo run -q -p gko-cli -- keygen "$KEY" > /dev/null
fi
for dir in app/assets/spike/hello-native app/assets/spike/hello-dex; do
  if [ -d "$dir" ]; then
    cargo run -q -p gko-cli -- sign "${dir%/}" "$KEY" > /dev/null
  fi
done
cargo run -q -p gko-cli -- pubkey "$KEY"
[ "$KEEP" = 1 ] || rm -f "$KEY"
