#!/usr/bin/env bash
# Run on the Mac: the window and terminal renderer execute locally.
set -euo pipefail
# Collie was called Rune Rex: honour settings under the old names.
for old in $(compgen -e); do
  case $old in
    RUNE_REX_*) new=COLLIE_${old#RUNE_REX_} ;;
    RUNE_HQ_*) new=COLLIE_HQ_${old#RUNE_HQ_} ;;
    *) continue ;;
  esac
  [[ -n ${!new+set} ]] || export "$new=${!old}"
done
cd "$(dirname "$0")/.."
usage() {
  echo "Usage: $0 --collie-ssh SETUP_FILE [--hq-token FILE] [--hq-port PORT] [-- Collie options]"
  echo "       $0 --ssh HOST [--remote-socket PATH] [--hq-port PORT] [-- Collie options]"
  echo "       $0 --local SOCKET [-- Collie options]"
  echo "       $0 --demo [-- Collie options]"
}
host='' pinned='' token='' local_socket='' demo='' hq_port='' remote_socket=''
while (($#)); do
  case "$1" in
    --collie-ssh) pinned=${2:?Missing public Collie setup file}; shift 2 ;;
    --hq-token) token=${2:?Missing token path}; shift 2 ;;
    --ssh) host=${2:?Missing SSH host}; shift 2 ;;
    --remote-socket) remote_socket=${2:?Missing remote socket path}; shift 2 ;;
    --hq-port) hq_port=${2:?Missing HQ port}; shift 2 ;;
    --local) local_socket=${2:?Missing local socket path}; shift 2 ;;
    --demo) demo=1; shift ;;
    --) shift; break ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 1 ;;
  esac
done
count=0
[[ -z "$pinned" ]] || count=$((count+1))
[[ -z "$host" ]] || count=$((count+1))
[[ -z "$local_socket" ]] || count=$((count+1))
[[ -z "$demo" ]] || count=$((count+1))
[[ "$count" == 1 ]] || { usage >&2; exit 1; }
unset COLLIE_SOURCE_SSH COLLIE_SOURCE_HQ_PORT
if [[ -n "$pinned" ]]; then
  [[ -z "$remote_socket" && -f "$pinned" && -r "$pinned" ]] ||
    { echo "Use a readable public setup file without --remote-socket." >&2; exit 1; }
  [[ -z "$token" ]] || hq_port=${hq_port:-8765}
elif [[ -n "$token" ]]; then
  usage >&2; exit 1
fi
if [[ -n "$hq_port" ]]; then
  [[ -n "$host$pinned" && "$hq_port" =~ ^[1-9][0-9]{0,4}$ && "$hq_port" -le 65535 ]] ||
    { echo "Use --hq-port with SSH and a port between 1 and 65535." >&2; exit 1; }
  token=${token:-${COLLIE_HQ_TOKEN_FILE:-}}
  # Embedded SSH can start Rex while a missing token file is restored.
  [[ -n "$token" && ( -n "$pinned" || ( -f "$token" && -r "$token" ) ) ]] || { echo "Set COLLIE_HQ_TOKEN_FILE to the Mac's Collie Server token file." >&2; exit 1; }
fi
./scripts/bootstrap.sh
export ZIG="${ZIG:-$PWD/.deps/zig-0.17.0/zig}"
# Build before opening a tunnel so the first compile doesn't hold an idle SSH connection.
rustup run 1.99.1 cargo build --locked --bin collie
binary="${CARGO_TARGET_DIR:-target}/debug/collie"
if [[ -n "$pinned" ]]; then
  # A pinned launch owns both destinations, even in a shell previously
  # configured with a local socket, a demo, or an OpenSSH forward.
  unset COLLIE_DEMO RUNE_REX_DEMO COLLIE_SOCKET RUNE_REX_SOCKET COLLIE_HQ_URL RUNE_REX_HQ_URL RUNE_HQ_URL
  export COLLIE_SOURCE_SSH="$pinned"
  if [[ -n "$hq_port" ]]; then
    [[ "$token" == /* ]] || token="$PWD/$token"
    export COLLIE_SOURCE_HQ_PORT="$hq_port" COLLIE_HQ_TOKEN_FILE="$token"
  fi
  exec "$binary" "$@"
fi
remote_socket=${remote_socket:-/run/user/1000/rex/server.sock}
tunnel_pid='' tunnel_dir=''
cleanup() {
  if [[ -n "$tunnel_pid" ]]; then kill "$tunnel_pid" 2>/dev/null || true; wait "$tunnel_pid" 2>/dev/null || true; fi
  if [[ -n "$tunnel_dir" ]]; then rm -rf "$tunnel_dir"; fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
if [[ -n "$demo" ]]; then
  export COLLIE_DEMO=1
elif [[ -n "$local_socket" ]]; then
  export COLLIE_SOCKET="$local_socket"
  unset COLLIE_DEMO || true
else
  [[ "$host" != -* ]] || { echo "SSH host cannot start with a hyphen." >&2; exit 1; }
  [[ "$remote_socket" == /* && "$remote_socket" != *:* ]] || { echo "Remote socket must be an absolute Unix path without a colon." >&2; exit 1; }
  # A short, private path avoids macOS's Unix socket length limit.
  tunnel_dir=$(mktemp -d /tmp/collie.XXXXXX)
  chmod 700 "$tunnel_dir"
  export COLLIE_SOCKET="$tunnel_dir/rex.sock"
  unset COLLIE_DEMO || true
  ssh_flags=(-N -T -o ExitOnForwardFailure=yes -o ServerAliveInterval=15 -o ServerAliveCountMax=3
    -L "$COLLIE_SOCKET:$remote_socket")
  if [[ -n "$hq_port" ]]; then
    ssh_flags+=(-L "127.0.0.1:$hq_port:127.0.0.1:$hq_port")
    export COLLIE_HQ_URL="http://127.0.0.1:$hq_port"
  fi
  # The destination and forward specifications are local arguments.
  # shellcheck disable=SC2029
  ssh "${ssh_flags[@]}" "$host" &
  tunnel_pid=$!
  for ((attempt=0;attempt<150;attempt++)); do
    [[ ! -S "$COLLIE_SOCKET" ]] || break
    kill -0 "$tunnel_pid" 2>/dev/null || { echo "SSH tunnel failed. Check your SSH host and credentials." >&2; exit 1; }
    sleep 0.2
  done
  [[ -S "$COLLIE_SOCKET" ]] || { echo "SSH tunnel did not become ready." >&2; exit 1; }
fi
"$binary" "$@"
