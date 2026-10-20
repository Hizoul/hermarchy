#!/usr/bin/env bash
# Card Q0: render every screen x {light, dark} to target/screens/<screen>-<theme>.png
# with `hermes-app --screenshot` (offscreen, in-memory fixtures, temp HOME).
#
#   container/run.sh bash scripts/screenshots.sh
#
# Exit 0 only when all 16 PNGs were written.
set -euo pipefail
cd "$(dirname "$0")/.."

out="target/screens"
mkdir -p "$out"
cargo build -q -p hermes-app
bin="${CARGO_TARGET_DIR:-target}/debug/hermes-app"

screens=(chat sessions connect logs cron kanban settings analytics)
themes=(light dark)

failed=0
for screen in "${screens[@]}"; do
  for theme in "${themes[@]}"; do
    png="$out/$screen-$theme.png"
    rm -f "$png"
    if "$bin" --screenshot "$screen" "$png" --theme-fixture "$theme" --size 1280x800; then
      echo "ok    $png"
    else
      echo "FAIL  $screen-$theme" >&2
      failed=$((failed + 1))
    fi
  done
done

written=$(find "$out" -maxdepth 1 -name '*-*.png' | wc -l)
echo "screenshots: $written written, $failed failed (expected ${#screens[@]} x ${#themes[@]} = $((${#screens[@]} * ${#themes[@]})))"
[ "$failed" -eq 0 ]
