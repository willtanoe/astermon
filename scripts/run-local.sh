#!/usr/bin/env bash
# Run Astermon on your own computer (macOS or Linux) without installing it as a
# system service. Everything lives in one folder (default ~/Astermon-local), the
# web desktop listens on this computer only, and Ctrl+C stops it.
#
#   scripts/run-local.sh                    # uses ./target/release/astermon-hub
#   ASTERMON_BIN=~/Downloads/astermon scripts/run-local.sh
#   ASTERMON_LOCAL_DIR=~/astermon-test ASTERMON_PORT=8730 scripts/run-local.sh
#
# The Docker app works when the `docker` command does (Docker Desktop or
# another engine). The Docker helper (`astermon worker`) then runs as you, with
# your Docker access, instead of as a separate privileged service.
#
# Written for bash 3.2 (the version macOS ships).
set -euo pipefail

script_dir=$(cd "$(dirname "$0")" && pwd)
astermon_bin=${ASTERMON_BIN:-"$script_dir/../target/release/astermon-hub"}
local_dir=${ASTERMON_LOCAL_DIR:-"$HOME/Astermon-local"}
port=${ASTERMON_PORT:-8720}

if [ ! -x "$astermon_bin" ]; then
  echo "Astermon binary not found at $astermon_bin" >&2
  echo "Build it first (cargo build --release) or set ASTERMON_BIN=/path/to/astermon-hub." >&2
  exit 1
fi
case "$port" in
  '' | *[!0-9]*)
    echo "ASTERMON_PORT must be a number, got '$port'" >&2
    exit 1
    ;;
esac

mkdir -p "$local_dir/data" "$local_dir/storage"
chmod 700 "$local_dir"

# Only Astermon's own settings: no config file, so nothing under /etc is read.
unset ASTERMON_CONFIG
export ASTERMON_DATA_DIR="$local_dir/data"
export ASTERMON_STORAGE_DIR="$local_dir/storage"
export ASTERMON_BIND="127.0.0.1:$port"
export ASTERMON_PUBLIC_URL="http://127.0.0.1:$port"
# Unix socket paths are limited to 104 bytes on macOS (108 on Linux).
socket_dir=""
socket="$local_dir/worker.sock"
if [ "${#socket}" -gt 100 ]; then
  socket_dir=$(mktemp -d "${TMPDIR:-/tmp}/astermon.XXXXXX")
  socket="$socket_dir/worker.sock"
fi
export ASTERMON_WORKER_SOCKET="$socket"

worker_pid=""
stop_worker() {
  if [ -n "$worker_pid" ]; then
    kill "$worker_pid" 2>/dev/null || true
    wait "$worker_pid" 2>/dev/null || true
    worker_pid=""
  fi
  if [ -n "$socket_dir" ]; then
    rm -rf "$socket_dir"
  fi
}
trap stop_worker EXIT
trap 'exit 130' INT TERM

if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
  export ASTERMON_DOCKER_ENABLED=true
  "$astermon_bin" worker >>"$local_dir/worker.log" 2>&1 &
  worker_pid=$!
  tries=0
  while [ ! -S "$socket" ] && kill -0 "$worker_pid" 2>/dev/null && [ "$tries" -lt 50 ]; do
    sleep 0.1
    tries=$((tries + 1))
  done
  if [ -S "$socket" ]; then
    echo "Docker helper started (log: $local_dir/worker.log)."
  else
    echo "The Docker helper did not start; the Docker app stays off. Its log ends with:" >&2
    tail -n 3 "$local_dir/worker.log" >&2 || true
    stop_worker
    export ASTERMON_DOCKER_ENABLED=false
  fi
else
  export ASTERMON_DOCKER_ENABLED=false
  echo "Docker is not running here, so the Docker app stays off."
  echo "Start Docker Desktop and run this script again to use it."
fi

if [ ! -e "$local_dir/data/astermon-hub.db" ]; then
  echo
  echo "First run: create the administrator account with this setup token."
  "$astermon_bin" setup-token
fi

echo "Astermon is starting on http://127.0.0.1:$port (data in $local_dir). Press Ctrl+C to stop."
# Run the server in the background and forward INT/TERM to it, so stopping
# works whether the signal reaches the whole terminal group (Ctrl+C) or only
# this script (kill, a process manager).
"$astermon_bin" serve &
serve_pid=$!
trap 'kill -TERM "$serve_pid" 2>/dev/null || true' INT TERM
status=0
while kill -0 "$serve_pid" 2>/dev/null; do
  wait "$serve_pid" || status=$?
done
exit "$status"
