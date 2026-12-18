#!/bin/sh
# verify-pulsewise web harness: start, inspect, stop the browser host
# (./bin/pulsewise -web 127.0.0.1:0) for one verification run.
#
#   web.sh launch <run-dir>    build, start, wait until /api/state answers
#   web.sh doctor <run-dir>    read-only: pid alive, port owned by it, API/pages answer
#   web.sh url <run-dir>       print the base URL of this run
#   web.sh cleanup <run-dir>   stop only the process this run started, remove scratch
#
# <run-dir> is a scratch directory owned by one run. Evidence never goes there.
set -eu

skill_dir=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
repo=$(git -C "$skill_dir" rev-parse --show-toplevel)
cmd=${1:-}
run=${2:-}
[ -n "$cmd" ] && [ -n "$run" ] || { sed -n '2,10p' "$0" >&2; exit 2; }

listeners() {
  if command -v lsof >/dev/null 2>&1; then
    lsof -nP -iTCP:"$1" -sTCP:LISTEN -t 2>/dev/null | sort -u
  else
    ss -ltnpH "sport = :$1" 2>/dev/null | sed -n 's/.*pid=\([0-9]*\).*/\1/p' | sort -u
  fi
}

case "$cmd" in
launch)
  if [ -f "$run/pid" ] && kill -0 "$(cat "$run/pid")" 2>/dev/null; then
    echo "run $run already has a live instance (pid $(cat "$run/pid")); clean it up first" >&2
    exit 1
  fi
  if [ "$(uname -s)" != Darwin ]; then
    echo "launch: $(uname -s) is not macOS. Pulsewise's samplers and updater are Darwin-only, so a build here reads no real values." >&2
    exit 3
  fi
  mkdir -p "$run/scratch" "$repo/bin"
  (cd "$repo" && cargo build --locked --release && cp target/release/pulsewise bin/pulsewise) || { echo "launch: build failed" >&2; exit 1; }
  git -C "$repo" rev-parse HEAD > "$run/commit"
  # Keep the browser host away from the user's real config directory.
  HOME="$run/scratch/home" XDG_CONFIG_HOME="$run/scratch/home/.config" \
    "$repo/bin/pulsewise" -web 127.0.0.1:0 > "$run/server.log" 2>&1 &
  echo $! > "$run/pid"
  pid=$(cat "$run/pid")
  i=0
  url=""
  while [ $i -lt 100 ]; do
    url=$(sed -n 's/.*serving the panel at \(http:\/\/[^ ]*\).*/\1/p' "$run/server.log" | head -n 1)
    [ -n "$url" ] && break
    kill -0 "$pid" 2>/dev/null || { echo "launch: browser host exited:" >&2; cat "$run/server.log" >&2; exit 1; }
    i=$((i + 1)); sleep 0.1
  done
  [ -n "$url" ] || { echo "launch: no 'serving the panel at' log line within 10s" >&2; exit 1; }
  echo "$url" > "$run/url"
  # Ready means a sample exists, not just that the port is open.
  i=0
  while [ $i -lt 50 ]; do
    if curl -fsS "$url/api/state" 2>/dev/null | python3 -c 'import json,sys; s=json.load(sys.stdin); sys.exit(0 if s["at"] > 0 and s["memory"]["total"] > 0 else 1)'; then
      echo "ready $url pid=$pid commit=$(cat "$run/commit")"
      exit 0
    fi
    i=$((i + 1)); sleep 0.1
  done
  echo "launch: /api/state never returned a sample" >&2
  exit 1
  ;;
doctor)
  fail=0
  say() { echo "doctor: $*"; }
  [ -f "$run/pid" ] || { say "no pid file in $run; this run did not launch anything"; exit 1; }
  pid=$(cat "$run/pid"); url=$(cat "$run/url"); port=${url##*:}
  if kill -0 "$pid" 2>/dev/null; then say "pid $pid alive"; else say "pid $pid is gone"; fail=1; fi
  case "$(ps -o command= -p "$pid" 2>/dev/null)" in
    *pulsewise*-web*) say "pid $pid is this run's browser host" ;;
    *) say "pid $pid is not a pulsewise -web process"; fail=1 ;;
  esac
  owners=$(listeners "$port" | tr '\n' ' ')
  case " $owners " in
    *" $pid "*) say "port $port owned by pid $pid" ;;
    *) say "port $port listeners: ${owners:-none} (expected $pid)"; fail=1 ;;
  esac
  if [ "$(git -C "$repo" rev-parse HEAD)" = "$(cat "$run/commit")" ]; then
    say "HEAD matches build commit $(cut -c1-12 "$run/commit")"
  else
    say "HEAD moved since launch (built $(cut -c1-12 "$run/commit")); relaunch to verify current code"
    fail=1
  fi
  for path in /api/state /api/memory /api/disk "/api/disk/activity?window=5m" /api/update / /memory /disk; do
    code=$(curl -s -o /dev/null -w '%{http_code}' "$url$path" || true)
    if [ "$code" = 200 ]; then say "GET $path 200"; else say "GET $path $code"; fail=1; fi
  done
  upd=$(curl -fsS "$url/api/update" 2>/dev/null || echo '{}')
  say "update state: $upd (browser host has no updater, expect \"off\")"
  [ $fail -eq 0 ] && say "OK $url" || say "NOT OK"
  exit $fail
  ;;
url)
  cat "$run/url"
  ;;
cleanup)
  if [ -f "$run/pid" ]; then
    pid=$(cat "$run/pid")
    if kill -0 "$pid" 2>/dev/null; then
      kill "$pid" 2>/dev/null || true
      i=0
      while kill -0 "$pid" 2>/dev/null && [ $i -lt 30 ]; do i=$((i + 1)); sleep 0.1; done
      kill -0 "$pid" 2>/dev/null && kill -9 "$pid" 2>/dev/null || true
      echo "cleanup: stopped pid $pid"
    else
      echo "cleanup: pid $pid already stopped"
    fi
  fi
  rm -rf "$run"
  echo "cleanup: removed scratch $run"
  ;;
*)
  sed -n '2,10p' "$0" >&2; exit 2 ;;
esac
