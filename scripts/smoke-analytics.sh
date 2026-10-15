#!/usr/bin/env bash
# E4.3 analytics screen smoke: the offscreen pipeline run (in-memory canned
# usage fixture, real AnalyticsScreen page) inside the podman dev image.
# Exit code is the verdict. QT_FORCE_STDERR_LOGGING=1 surfaces Qt warnings.
set -euo pipefail
cd "$(dirname "$0")/.."
export QT_FORCE_STDERR_LOGGING=1
exec container/run.sh analyticssmoke
