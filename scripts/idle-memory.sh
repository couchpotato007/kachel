#!/usr/bin/env bash
# Idle memory of the sample bar (ADR 0058, point 3): VmRSS after 5 s, per backend, over N runs.
# usage: scripts/idle-memory.sh KACHEL_BINARY [RUNS] -> one line per run and the mean per backend.
# The bar runs headless, with the real clock and a fake niri (tests/golden/inspect/sample_bar). Each bar is killed after
# its measurement.
set -euo pipefail
bin=$1
runs=${2:-5}
repo=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo/tests/golden/inspect/sample_bar"
unset NIRI_SOCKET WAYLAND_DISPLAY
for backend in interp jit; do
  total=0
  for run in $(seq 1 "$runs"); do
    "$bin" run --headless --no-reload --backend="$backend" --fake niri=niri.json ../../../../examples/bar >/dev/null 2>&1 &
    pid=$!
    sleep 5
    rss=$(awk '/VmRSS/ {print $2}' "/proc/$pid/status")
    kill "$pid"
    wait "$pid" 2>/dev/null || true
    echo "$backend run$run vmrss_kB=$rss"
    total=$((total + rss))
  done
  echo "$backend mean_kB=$((total / runs))"
done
