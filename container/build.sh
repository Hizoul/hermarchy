#!/usr/bin/env bash
# Build the Fedora-based dev/test image (see Containerfile).
#
#   container/build.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
exec podman build -t localhost/hermes-desktop-dev:latest -f "$here/Containerfile" "$here"