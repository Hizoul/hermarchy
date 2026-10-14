#!/usr/bin/env bash
# Color-literal guard (AGENTS.md): color literals live only in theme code —
# for this crate that is the crates/hermes-app/src/theme/ module (card T10
# split it from the single theme.rs file; the omarchy adapter's fixture hexes
# pin upstream values and are literals-in-theme-code too). Greps the app's
# Rust sources + QML for hex colors (6/8 digit forms Qt accepts) and the
# Qt.rgba(/Qt.color( constructors; 3-digit references like mobile issue
# "#622" in comments don't match. Any hit outside the theme module fails.
# Exemptions (both assert/pin values, never style): the theme module itself
# (the ONLY legal literal site) and Selftest.qml — the offscreen replay's
# expected-value strings pin what the adapter/default must produce; it owns
# no real styling of its own.
set -euo pipefail
cd "$(dirname "$0")/.."

violations=$(
  grep -rnE '#[0-9a-fA-F]{6}\b|#[0-9a-fA-F]{8}\b|Qt\.rgba\(|Qt\.color\(' \
    crates/hermes-app/src crates/hermes-app/qml \
    | sed -E '/crates\/hermes-app\/src\/theme(\.rs|\/)/d' \
    | sed -E '/crates\/hermes-app\/qml\/Selftest\.qml:/d' \
    || true)

if [ -n "$violations" ]; then
    echo "color literals found outside src/theme/:" >&2
    echo "$violations" >&2
    exit 1
fi
echo "color-literal guard ok (src/theme/ is the only literal site)"