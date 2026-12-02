#!/usr/bin/env bash
# Sign the spike package with a throwaway key and print its public key.
# The app must be built with --dart-define=GKO_SPIKE_KEY=<that key>.
set -euo pipefail
cd "$(dirname "$0")/.."
KEY="${SPIKE_KEY_FILE:-$(mktemp -u)}"
cargo run -q -p gko-cli -- keygen "$KEY" > /dev/null
cargo run -q -p gko-cli -- sign app/assets/spike/hello-native "$KEY" > /dev/null
cargo run -q -p gko-cli -- pubkey "$KEY"
rm -f "$KEY"
