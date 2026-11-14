#!/usr/bin/env bash
# E5.2 release build, runs INSIDE the dev image (invoked by `run.sh release`).
#
#   cargo build --release -p hermes-app   (binary: hermarchy, from [[bin]])
#   -> copy to /work/target/release-dist/hermarchy (repo target/, gitignored)
#   -> print size + sha256
#   -> ldd: every resolved library must live under /usr, /lib64 or /lib
#   -> QT_QPA_PLATFORM=offscreen <bin> --selftest must exit 0
#
# No strip, no LTO, no new profile knobs (E5.3 strips). Cargo output lives in
# the release cache volume (/cache/target), never in the dev cache volume.
set -euo pipefail
cd /work

cargo build --release -p hermes-app

cache_bin=/cache/target/release/hermarchy
out=/work/target/release-dist/hermarchy
install -D "$cache_bin" "$out"

echo "release binary: $out"
echo "cache copy:     $cache_bin"
ls -l "$out"
sha256sum "$out"

echo "--- ldd"
ldd "$out"

bad=$(ldd "$out" | awk '/=>/ && $3 != "" {print $3}' | grep -v -E '^(/usr/|/lib64/|/lib/)' || true)
if [ -n "$bad" ]; then
  echo "ldd: non-system library paths resolved:" >&2
  echo "$bad" >&2
  exit 1
fi

echo "--- offscreen selftest"
QT_QPA_PLATFORM=offscreen "$out" --selftest
echo "release selftest ok"
