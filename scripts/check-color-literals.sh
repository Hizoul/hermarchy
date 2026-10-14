#!/usr/bin/env bash
# Color-literal guard (AGENTS.md): color literals live only in theme code —
# for this crate that is crates/hermes-app/src/theme.rs. Greps the app's Rust
# sources + QML for hex colors (6/8 digit forms Qt accepts) and the
# Qt.rgba(/Qt.color( constructors; 3-digit references like mobile issue
# "#622" in comments don't match. Any hit outside theme.rs fails the run.
set -euo pipefail
cd "$(dirname "$0")/.."

violations=$(
  grep -rnE '#[0-9a-fA-F]{6}\b|#[0-9a-fA-F]{8}\b|Qt\.rgba\(|Qt\.color\(' \
    crates/hermes-app/src crates/hermes-app/qml \
    | grep -v 'crates/hermes-app/src/theme.rs' \
    || true)

if [ -n "$violations" ]; then
    echo "color literals found outside src/theme.rs:" >&2
    echo "$violations" >&2
    exit 1
fi
echo "color-literal guard ok (src/theme.rs is the only literal site)"