#!/usr/bin/env bash
# Deny-warnings clippy gate (AGENTS.md: cargo clippy --workspace -D warnings
# clean before a card completes). Run inside the container via
# `container/run.sh clippy`, which dispatches to the same command.
set -euo pipefail
exec cargo clippy --workspace --all-targets -- -D warnings