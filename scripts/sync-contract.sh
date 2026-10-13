#!/usr/bin/env bash
# Refresh the vendored gateway contract snapshot from hermes-agent
# (desktop mirror of mobile's scripts/sync-gateway-contract.sh, #1374).
#
# Usage: scripts/sync-contract.sh [ref]      (default: the `ref:` recorded in
#        tests/fixtures/SOURCE, so a bare re-run is reproducible; pass `main`
#        to move the snapshot to newest)
#
# After refreshing, reruns the contract drift tests inside the container.
# Provenance is written to tests/fixtures/SOURCE.
set -euo pipefail

REPO="NousResearch/hermes-agent"
CONTRACT_PATH="apps/shared/src/gateway-contract.openrpc.json"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$ROOT/crates/hermes-proto/tests/fixtures"

ref_from_source() {
  awk '/^ref:/ {print $2; exit}' "$DEST/SOURCE" 2>/dev/null || true
}

REF="${1:-$(ref_from_source)}"
REF="${REF:-main}"

# One commit lookup + one raw fetch; gh when authenticated (mobile parity),
# anonymous GitHub REST otherwise. The gh probe is timeout-guarded: an
# interactive/keyring-stuck gh must not hang the script.
gh_ready() {
  command -v gh >/dev/null 2>&1 && timeout 10 gh auth status >/dev/null 2>&1
}

lookup() { # lookup <path-on-api> -> stdout
  if gh_ready; then
    gh api "$1"
  else
    curl -fsSL "https://api.github.com/$1"
  fi
}

fetch_raw() { # fetch_raw <contents-path-with-query> -> stdout
  if gh_ready; then
    gh api -H "Accept: application/vnd.github.raw" "$1"
  else
    curl -fsSL -H "Accept: application/vnd.github.raw" "https://api.github.com/$1"
  fi
}

command -v jq >/dev/null || { echo "jq is required (sanity check on the snapshot)." >&2; exit 1; }

SHA="$(lookup "repos/$REPO/commits/$REF" | jq -r .sha)"
DATE="$(lookup "repos/$REPO/commits/$SHA" | jq -r .commit.committer.date)"

TMP="$(mktemp)"
trap 'rm -f "$TMP"' EXIT
fetch_raw "repos/$REPO/contents/$CONTRACT_PATH?ref=$SHA" > "$TMP"
jq -e '.methods | length > 0' "$TMP" >/dev/null
echo "Fetched contract: $REPO@$SHA ($(jq -r '.methods | length' "$TMP") methods)."

mkdir -p "$DEST"
if cmp -s "$TMP" "$DEST/openrpc.json"; then
  echo "Snapshot unchanged."
else
  mv "$TMP" "$DEST/openrpc.json"
  trap - EXIT
  echo "Snapshot updated — review the diff before committing:"
  echo "  git -C \"$ROOT\" diff -- crates/hermes-proto/tests/fixtures/openrpc.json"
fi

printf 'repo: %s\nref: %s\nsha: %s\ndate: %s\npath: %s\n' \
  "$REPO" "$REF" "$SHA" "${DATE%%T*}" "$CONTRACT_PATH" > "$DEST/SOURCE"

echo "Running contract drift tests in the container…"
exec "$ROOT/container/run.sh" cargo test -p hermes-proto --test contract_drift