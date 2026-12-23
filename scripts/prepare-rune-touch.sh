#!/usr/bin/env bash
# The pinned Android page forwards density-adjusted window points directly
# to the view. Retire this backport when upgrading to a Rune revision that
# maps Android touches through the window's pointer map.
set -euo pipefail
cd "$(dirname "$0")/.."
scripts/bootstrap.sh --check-rune
patch="$PWD/scripts/patches/rune-android-window-touch.patch"
if git apply --reverse --check --directory=.deps/rune "$patch" 2>/dev/null; then
  exit 0
fi
if [[ -e .deps/rune/.git || -L .deps/rune ]]; then
  echo "Apply $patch to the custom Rune checkout before building for Android." >&2
  exit 1
fi
git apply --directory=.deps/rune "$patch"
