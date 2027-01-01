#!/usr/bin/env bash
# Assemble a signed, versioned app from the local native build.
set -euo pipefail
source_dir=$(cd "$(dirname "$0")/.." && pwd)
usage() {
  cat <<USAGE
Usage: $0 --socket PATH [--server-token FILE --rex-cli PATH] [--server-port PORT]
          [--binary PATH] [--output PATH.app]
       $0 --collie-ssh SETUP_FILE [--server-token FILE] [--server-port PORT]
          [--binary PATH] [--output PATH.app]
       $0 --demo [--binary PATH] [--output PATH.app]
       $0 --from-app OLD.app [--binary PATH] [--output PATH.app]

Use a local Rex socket or embedded SSH.
For embedded SSH use the public setup code from collie-setup.py without --include-server.
Use --from-app to keep an existing bundle's connection settings in a new version.
USAGE
}
socket='' pinned='' token='' client='' output='' binary='' demo='' previous='' port=8765 custom_port=''
while (($#)); do
  case "$1" in
    --socket) socket=${2:?Missing Unix socket path}; shift 2 ;;
    --collie-ssh) pinned=${2:?Missing public Collie setup file}; shift 2 ;;
    --server-token) token=${2:?Missing server token file}; shift 2 ;;
    --rex-cli) client=${2:?Missing Rex CLI path}; shift 2 ;;
    --server-port) port=${2:?Missing server port}; custom_port=1; shift 2 ;;
    --binary) binary=${2:?Missing native binary path}; shift 2 ;;
    --output) output=${2:?Missing app destination}; shift 2 ;;
    --demo) demo=1; shift ;;
    --from-app) previous=${2:?Missing prior app path}; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 64 ;;
  esac
done
[[ "$(uname -s)" == Darwin ]] || { echo "Build the app bundle on your Mac." >&2; exit 69; }
if [[ -n "$previous" ]]; then
  [[ -z "$socket$pinned$token$client$demo$custom_port" ]] ||
    { echo "Use --from-app by itself for connection settings." >&2; exit 64; }
  exec python3 - "$source_dir/scripts/package-mac.sh" "$previous" "$binary" "$output" <<'PYTHON'
import json
import os
from pathlib import Path
import subprocess
import sys

script, previous, binary, output = sys.argv[1:]
bundle = Path(previous)
settings = bundle / "Contents" / "Resources" / "collie.json"

def invalid():
    sys.exit("Could not read connection settings from the existing Collie app.")

try:
    try:
        settings.lstat()
    except FileNotFoundError:
        # Only a genuinely absent entry identifies an older Rune Rex bundle.
        settings = settings.with_name("rune-rex.json")
    with settings.open("rb") as stream:
        contents = stream.read(65537)
    if len(contents) > 65536 or bundle.suffix != ".app":
        invalid()
    data = json.loads(contents)
except (OSError, ValueError, UnicodeError, RecursionError):
    invalid()
if not isinstance(data, dict):
    invalid()

args = [script]

def include(flag, value, optional=False):
    if optional and value is None:
        return
    if not isinstance(value, str) or not value or "\0" in value:
        invalid()
    args.extend((flag, value))

if "ssh" in data:
    sys.exit("Repackage this app with --collie-ssh or --socket.")
demo, local, server = (data.get(key) for key in ("demo", "socket", "hq"))
pinned = data.get("collie_ssh")
if (demo is not None and not isinstance(demo, bool)
        or sum((demo is True, local is not None, pinned is not None)) != 1):
    invalid()
if demo:
    if server is not None:
        invalid()
    args.append("--demo")
elif local is not None:
    include("--socket", local)
elif pinned is not None:
    if not isinstance(pinned, str):
        invalid()
    include("--collie-ssh", "-")
if server is not None:
    if not isinstance(server, dict):
        invalid()
    token = server.get("token")
    if token == str(Path.home() / ".local/state/collie-hq/token"):
        migrated = Path.home() / ".local/state/collie/server/token"
        if migrated.is_file() and not Path(token).exists():
            token = str(migrated)
    include("--server-token", token)
    include("--rex-cli", server.get("client"), optional=True)
    if "port" in server:
        if type(server["port"]) is not int:
            invalid()
        args.extend(("--server-port", str(server["port"])))
if binary:
    include("--binary", binary)
if output:
    include("--output", output)
if pinned is not None:
    # Keep the old setup code off the command line, including on validation errors.
    sys.exit(subprocess.run(args, input=pinned.encode()).returncode)
os.execv(script, args)
PYTHON
fi
if [[ -n "$demo" ]]; then
  [[ -z "$socket$pinned$token$client" ]] || { usage >&2; exit 64; }
elif [[ -n "$pinned" ]]; then
  [[ -z "$socket$client" ]] || { usage >&2; exit 64; }
  [[ -z "$token" || ( "$token" == /* && -r "$token" ) ]] ||
    { echo "Use a readable, absolute Mac token path." >&2; exit 64; }
else
  [[ "$socket" == /* ]] || { echo "Use an absolute Unix socket path." >&2; exit 64; }
  if [[ -n "$token" || -n "$client" ]]; then
    [[ "$token" == /* && -r "$token" && "$client" == /* && -x "$client" ]] ||
      { echo "Use readable, absolute paths for the Mac server token file and executable Rex CLI." >&2; exit 64; }
  fi
fi
[[ "$port" =~ ^[1-9][0-9]{0,4}$ && "$port" -le 65535 ]] || { echo "Invalid Collie Server port." >&2; exit 64; }
version=$(awk -F '"' '/^version = "/ { print $2; exit }' "$source_dir/Cargo.toml")
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid app version." >&2; exit 65; }
output=${output:-"$HOME/Applications/Collie $version.app"}
[[ "$output" == /* && "$output" == *.app ]] || { echo "Output must be an absolute .app path." >&2; exit 64; }
[[ ! -e "$output" ]] || { echo "An app already exists at $output" >&2; exit 73; }
if [[ -z "$binary" ]]; then
  (
    cd "$source_dir"
    ./scripts/bootstrap.sh
    export ZIG="${ZIG:-$PWD/.deps/zig-0.17.0/zig}"
    rustup run 1.99.1 cargo build --locked --bin collie-desktop
  )
  target_dir=${CARGO_TARGET_DIR:-"$source_dir/target"}
  [[ "$target_dir" == /* ]] || target_dir="$source_dir/$target_dir"
  binary="$target_dir/debug/collie-desktop"
fi
[[ -x "$binary" ]] || { echo "The Collie binary is missing or not executable." >&2; exit 66; }
python3 - "$binary" "$version" <<'PYTHON'
import os
import subprocess
import sys

binary, version = sys.argv[1:]
try:
    output = subprocess.check_output([os.path.abspath(binary), "--version"], encoding="utf-8",
                                     stderr=subprocess.DEVNULL, timeout=4).strip()
except (OSError, subprocess.SubprocessError, UnicodeError):
    sys.exit("Cannot read the version of this Collie binary. Build the native binary from this source.")
if output != f"collie {version}":
    sys.exit(f"The Collie binary version does not match source version {version}.")
PYTHON
parent=$(dirname "$output")
mkdir -p "$parent"
stage=$(mktemp -d "$parent/.collie-stage.XXXXXX")
trap 'rm -rf "$stage"' EXIT
bundle="$stage/Collie.app"
contents="$bundle/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources/scripts"
install -m 755 "$source_dir/scripts/collie-command" "$contents/Resources/collie"
install -m 755 "$binary" "$contents/MacOS/collie-desktop"
install -m 755 "$source_dir/scripts/run-with-rex.sh" "$contents/Resources/scripts/run-with-rex.sh"
# Built from assets/icon.png by scripts/make-icon.sh.
install -m 644 "$source_dir/assets/Collie.icns" "$contents/Resources/Collie.icns"
python3 - "$contents" "$version" "$socket" "$token" "$client" "$port" "$demo" "$pinned" 3<&0 <<'PY'
import json
import os
import subprocess
from pathlib import Path
import plistlib
import sys

contents, version, socket, token, client, port, demo, pinned = sys.argv[1:]
contents = Path(contents)
info = {
    "CFBundleDevelopmentRegion": "en",
    "CFBundleDisplayName": "Collie",
    "CFBundleExecutable": "collie-desktop",
    "CFBundleIconFile": "Collie",
    "CFBundleIdentifier": "local.collie.desktop",
    "CFBundleInfoDictionaryVersion": "6.0",
    "CFBundleName": "Collie",
    "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": version,
    "CFBundleVersion": version,
    "CFBundleURLTypes": [{
        "CFBundleTypeRole": "Viewer",
        "CFBundleURLName": "local.collie.report",
        "CFBundleURLSchemes": ["collie", "rune-rex"],
    }],
    "NSHighResolutionCapable": True,
    # The meeting recorder Collie starts records as Collie, and macOS refuses an app
    # without these descriptions instead of asking: the microphone gives silence, and
    # the call's audio is never recorded.
    "NSMicrophoneUsageDescription": "Collie records your meetings with the dotfiles recorder when you start it.",
    "NSAudioCaptureUsageDescription": "Collie records what your call apps play, so a meeting's transcript includes everyone on the call.",
}
settings = {"demo": bool(demo)}
if socket:
    settings["socket"] = socket
if pinned:
    # The app shares setup validation with Android. Only its public
    # projection may enter the bundle, never the supplied text itself.
    try:
        with (os.fdopen(3, "rb") if pinned == "-" else open(pinned, "rb")) as file:
            raw = file.read(4097)
        public = subprocess.check_output([contents / "MacOS/collie-desktop", "--public-setup"],
                                         input=raw, stderr=subprocess.DEVNULL, timeout=5)
        if not public.startswith(b"collie-v1:"):
            raise ValueError
        settings["collie_ssh"] = public.decode().strip()
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Use a public collie-v1 setup code from collie-setup.py without --include-server.")
if token:
    settings["hq"] = {"token": token, "port": int(port)}
    if client:
        settings["hq"]["client"] = client
with (contents / "Info.plist").open("wb") as file:
    plistlib.dump(info, file)
with (contents / "Resources" / "collie.json").open("w", encoding="utf-8") as file:
    json.dump(settings, file)
PY
# A stable identity keeps macOS's grants, such as microphone access, across builds.
identity=${COLLIE_SIGN_IDENTITY:-Collie Local Signing}
if security find-identity -p codesigning 2>/dev/null | grep -Fq "\"$identity\""; then
  codesign --force --sign "$identity" "$bundle"
elif [[ "${COLLIE_REQUIRE_SIGN_IDENTITY:-}" == 1 ]]; then
  echo "Missing signing identity $identity. Check your login Keychain before updating." >&2
  exit 1
else
  echo "No \"$identity\" signing identity, so signing ad hoc: macOS forgets Collie's" \
    "microphone access with each build. Run scripts/signing-identity-mac.sh once." >&2
  codesign --force --sign - "$bundle"
fi
codesign --verify --strict "$bundle"
python3 - "$bundle" "$output" <<'PY'
import os
import sys

source, output = sys.argv[1:]
if os.path.lexists(output):
    sys.exit(f"An app already exists at {output}")
os.rename(source, output)
PY
printf '%s\n' "$output"
