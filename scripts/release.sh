#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Read-only planning and help do not need the build slot.
for arg in "$@"; do
  case "$arg" in
    --help|-h|--dry-run) exec python3 scripts/cut_release.py "$@" ;;
  esac
done
if command -v collie-build-safe >/dev/null && [[ -z "${COLLIE_GUARDED_BUILD:-}" ]]; then
  exec collie-build-safe python3 scripts/cut_release.py "$@"
fi
exec python3 scripts/cut_release.py "$@"
