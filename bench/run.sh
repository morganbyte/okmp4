#!/usr/bin/env bash
# Compares okmp4 with curl and aria2c against a local server.
# Results and how to read them: docs/BENCHMARKS.md
#
# Usage: bench/run.sh   (set ARIA2C to use a specific binary)
set -euo pipefail
cd "$(dirname "$0")/.."

ARIA2C=${ARIA2C:-aria2c}
RUNS=${RUNS:-3}
for tool in curl "$ARIA2C"; do
  command -v "$tool" >/dev/null || { echo "missing: $tool" >&2; exit 1; }
done
cargo build -q --release -p okmp4
cargo build -q --release -p okmp4-core --example bench_server
okmp4=$PWD/target/release/okmp4
work=$(mktemp -d "$PWD/target/bench.XXXXXX")
server=
cleanup() {
  [ -z "$server" ] || kill "$server" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

fetch() { # tool url directory
  case $1 in
    curl) curl -sS -o "$3/v.mp4" "$2" ;;
    aria2c) "$ARIA2C" -q --no-conf -d "$3" -o v.mp4 "$2" ;;
    aria2c-x16) "$ARIA2C" -q --no-conf -x16 -s16 -k1M -d "$3" -o v.mp4 "$2" ;;
    okmp4) "$okmp4" -q -o "$3/v.mp4" --src "$2" >/dev/null ;;
  esac
}

measure() { # tool url size -> median seconds
  local i start dir times=()
  for ((i = 0; i < RUNS; i++)); do
    dir=$(mktemp -d "$work/$1.XXXXXX")
    start=$EPOCHREALTIME
    fetch "$1" "$2" "$dir"
    times+=("$(awk "BEGIN { print $EPOCHREALTIME - $start }")")
    [ "$(stat -c %s "$dir/v.mp4")" = "$3" ] || { echo "$1: wrong size" >&2; exit 1; }
    rm -rf "$dir"
  done
  printf '%s\n' "${times[@]}" | sort -n | awk '{ a[NR] = $1 } END { printf "%.2f", a[int((NR + 1) / 2)] }'
}

scenario() { # port size_mb rate latency title
  local url="http://127.0.0.1:$1/video.mp4" tool overlap=
  target/release/examples/bench_server "$1" "$2" "$3" "$4" >"$work/server.log" &
  server=$!
  until [ -s "$work/server.log" ]; do sleep 0.05; done
  echo "## $5"
  for tool in curl aria2c aria2c-x16 okmp4; do
    # curl and aria2c are idle most of the time when each connection is limited,
    # so they can overlap without affecting each other.
    if [ "$3" -gt 0 ] && [ "$tool" = curl ]; then
      measure "$tool" "$url" $(($2 * 1048576)) >"$work/$tool.txt" &
      overlap=$!
    else
      measure "$tool" "$url" $(($2 * 1048576)) >"$work/$tool.txt"
      if [ -n "$overlap" ]; then wait "$overlap"; overlap=; fi
    fi
  done
  for tool in curl aria2c aria2c-x16 okmp4; do printf '%-11s %7s s\n' "$tool" "$(cat "$work/$tool.txt")"; done
  kill "$server"; wait "$server" 2>/dev/null || true; server=
  rm -f "$work/server.log"
}

scenario 18081 100 10 50 "100 MB, 10 MB/s per connection, 50 ms latency"
scenario 18082 1024 0 0 "1 GB, no limits (local disk and CPU)"
scenario 18083 5 10 100 "5 MB, 10 MB/s per connection, 100 ms latency"
