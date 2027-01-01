#!/usr/bin/env bash
# Run on the Mac: the window and terminal renderer execute locally.
set -euo pipefail
# Collie was called Rune Rex: honour settings under the old names.
for old in $(compgen -e); do
  case $old in
    COLLIE_HQ_*|RUNE_REX_HQ_*) new=COLLIE_SERVER_${old#*HQ_} ;;
    RUNE_REX_*) new=COLLIE_${old#RUNE_REX_} ;;
    RUNE_HQ_*) new=COLLIE_SERVER_${old#RUNE_HQ_} ;;
    *) continue ;;
  esac
  [[ -n ${!new+set} ]] || export "$new=${!old}"
done
cd "$(dirname "$0")/.."
usage() {
  echo "Usage: $0 --collie-ssh SETUP_FILE [--server-token FILE] [--server-port PORT] [-- Collie options]"
  echo "       $0 --local SOCKET [-- Collie options]"
  echo "       $0 --demo [-- Collie options]"
}
pinned='' token='' local_socket='' demo='' server_port=''
while (($#)); do
  case "$1" in
    --collie-ssh) pinned=${2:?Missing public Collie setup file}; shift 2 ;;
    --server-token) token=${2:?Missing token path}; shift 2 ;;
    --server-port) server_port=${2:?Missing server port}; shift 2 ;;
    --local) local_socket=${2:?Missing local socket path}; shift 2 ;;
    --demo) demo=1; shift ;;
    --) shift; break ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 1 ;;
  esac
done
count=0
[[ -z "$pinned" ]] || count=$((count+1))
[[ -z "$local_socket" ]] || count=$((count+1))
[[ -z "$demo" ]] || count=$((count+1))
[[ "$count" == 1 ]] || { usage >&2; exit 1; }
unset COLLIE_SOURCE_SSH COLLIE_SOURCE_SERVER_PORT
if [[ -n "$pinned" ]]; then
  [[ -f "$pinned" && -r "$pinned" ]] ||
    { echo "Use a readable public setup file." >&2; exit 1; }
  [[ -z "$token" ]] || server_port=${server_port:-8765}
elif [[ -n "$token" ]]; then
  usage >&2; exit 1
fi
if [[ -n "$server_port" ]]; then
  [[ -n "$pinned" && "$server_port" =~ ^[1-9][0-9]{0,4}$ && "$server_port" -le 65535 ]] ||
    { echo "Use --server-port with SSH and a port between 1 and 65535." >&2; exit 1; }
  token=${token:-${COLLIE_SERVER_TOKEN_FILE:-}}
  # Embedded SSH can start Rex while a missing token file is restored.
  [[ -n "$token" ]] || { echo "Set COLLIE_SERVER_TOKEN_FILE to the Mac's Collie Server token file." >&2; exit 1; }
fi
./scripts/bootstrap.sh
export ZIG="${ZIG:-$PWD/.deps/zig-0.17.0/zig}"
rustup run 1.99.1 cargo build --locked --bin collie-desktop
binary="${CARGO_TARGET_DIR:-target}/debug/collie-desktop"
if [[ -n "$pinned" ]]; then
  # A pinned launch owns both destinations, even in a shell previously
  # configured with a local socket or demo.
  unset COLLIE_DEMO RUNE_REX_DEMO COLLIE_SOCKET RUNE_REX_SOCKET COLLIE_SERVER_URL COLLIE_HQ_URL RUNE_REX_HQ_URL RUNE_HQ_URL
  export COLLIE_SOURCE_SSH="$pinned"
  if [[ -n "$server_port" ]]; then
    [[ "$token" == /* ]] || token="$PWD/$token"
    export COLLIE_SOURCE_SERVER_PORT="$server_port" COLLIE_SERVER_TOKEN_FILE="$token"
  fi
  exec "$binary" "$@"
fi
if [[ -n "$demo" ]]; then
  export COLLIE_DEMO=1
else
  export COLLIE_SOCKET="$local_socket"
  unset COLLIE_DEMO RUNE_REX_DEMO
fi
exec "$binary" "$@"
