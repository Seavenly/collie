#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if command -v collie-build-safe >/dev/null && [[ -z "${COLLIE_GUARDED_BUILD:-}" ]]; then
  exec collie-build-safe python3 scripts/cut_release.py "$@"
fi
exec python3 scripts/cut_release.py "$@"
