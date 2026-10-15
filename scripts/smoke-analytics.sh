#!/usr/bin/env bash
# E4.3/E4.4 analytics screen smoke: the offscreen pipeline run (in-memory
# canned usage + /models fixture, real AnalyticsScreen page, per-model table
# sort and keys included) inside the podman dev image.
# Exit code is the verdict. QT_FORCE_STDERR_LOGGING=1 surfaces Qt warnings.
set -euo pipefail
cd "$(dirname "$0")/.."
export QT_FORCE_STDERR_LOGGING=1
exec container/run.sh analyticssmoke
