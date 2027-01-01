#!/usr/bin/env bash
# Build one committed native server release with matching setup and rollback tools.
set -euo pipefail
umask 077
if [[ $# -gt 1 || ! $(uname -s) =~ ^(Linux|Darwin)$ ]]; then
  echo "Usage on Linux or macOS: $0 [output-directory]" >&2
  exit 2
fi

out=${1:-"$HOME/.cache/collie-build/releases"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
commit=$(git rev-parse HEAD)
host=$(rustc -vV | sed -n 's/^host: //p')
name="collie-server-${commit:0:12}-$host"
tmp=$(mktemp -d "$out/.build.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/source" "$tmp/$name"

# Snapshot both sides of the launcher contract. Never copy a live install,
# untracked helper modules, credentials or workspace files into the archive.
workflow_skills=(workflow trail-review trail-feature trail-epic trail-research)
git archive "$commit" -- server workflows skills/collie "${workflow_skills[@]/#/skills/}" \
  skills/collie-retro/SKILL.md skills/collie-retro-consume/SKILL.md \
  scripts/collie_state.py scripts/journal-summary.py scripts/retro-notes.py \
  scripts/install-server.py scripts/client-update.py scripts/collie_service.py scripts/collie_rex.py \
  scripts/collie-server.service scripts/collie-command scripts/reference/host.py 'scripts/reference/hq_*.py' \
  scripts/test-install-server.py scripts/test-collie-rex.py | tar -xf - -C "$tmp/source"

export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$PWD/server/target"}
# The archive has no Git metadata. Record the packaged commit as its revision.
export COLLIE_RELEASE_REVISION=$commit
unset CARGO_BUILD_TARGET
binary=$(python3 -B - "$tmp/source/scripts" <<'PYTHON'
import runpy
import sys
from pathlib import Path

sys.path.insert(0, sys.argv[1])
installer = runpy.run_path(str(Path(sys.argv[1]) / "install-server.py"))
print(installer["build"]())
PYTHON
)
install -m 700 "$binary" "$tmp/$name/collie-server"
mv "$tmp/source/scripts" "$tmp/source/skills" "$tmp/$name/"
"$tmp/$name/collie-server" skill | cmp - "$tmp/$name/skills/collie/SKILL.md"
"$tmp/$name/collie-server" retro skill | cmp - "$tmp/$name/skills/collie-retro/SKILL.md"
"$tmp/$name/collie-server" retro skill --consume | cmp - "$tmp/$name/skills/collie-retro-consume/SKILL.md"
for skill in "${workflow_skills[@]}"; do
  command=$skill
  if [[ $skill == workflow ]]; then command=skill; fi
  "$tmp/$name/collie-server" workflow "$command" | cmp - "$tmp/$name/skills/$skill/SKILL.md"
done
mkdir -p "$tmp/$name/server/src"
cp "$tmp/source/server/src/schema.sql" "$tmp/$name/server/src/"
printf '%s\n' "$commit" > "$tmp/$name/REVISION"

# Exercise the exact payload, including disposable upgrade and rollback.
(
  cd "$tmp/$name"
  env -i HOME="$HOME" PATH="$PATH" python3 -B scripts/test-install-server.py ./collie-server >&2
  env -i HOME="$HOME" PATH="$PATH" python3 -B scripts/test-collie-rex.py >&2
)
# The legacy service, schema and installer tests are build fixtures only.
# Ship the same installer files exercised above and keep rollback on the host.
tar -czf "$tmp/$name.tar.gz" -C "$tmp" "$name/REVISION" "$name/collie-server" \
  "$name/skills/collie" "$name/scripts/install-server.py" "$name/scripts/client-update.py" "$name/scripts/collie_service.py" \
  "$name/scripts/collie_rex.py" \
  "$name/scripts/collie-server.service" "$name/scripts/collie-command"
mv "$tmp/$name.tar.gz" "$out/"
shasum -a 256 "$out/$name.tar.gz"
