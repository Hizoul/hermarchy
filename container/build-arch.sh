#!/usr/bin/env bash
# Build the Arch build image (see Containerfile.arch).
#
#   container/build-arch.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
exec podman build -t localhost/rusty-hermes-arch:latest -f "$here/Containerfile.arch" "$here"
