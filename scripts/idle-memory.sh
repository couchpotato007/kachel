#!/usr/bin/env bash
# Idle memory and CPU of the sample bar (ADR 0058 point 3, ADR 0037 amendment).
# usage: scripts/idle-memory.sh KACHEL_BINARY [RUNS] [wayland]
#   Without `wayland`: the bar runs headless with a fake niri (tests/golden/inspect/sample_bar), VmRSS after 5 s per
#   backend, RUNS runs (default 5) and their mean. Each bar is killed after its measurement.
#   Headless runs set VK_ICD_FILENAMES to $KACHEL_LAVAPIPE_ICD when it is set (lavapipe, ADR 0037).
#   With `wayland`: one bar on the current $WAYLAND_DISPLAY and $NIRI_SOCKET (no fake, no --headless), backend jit, on the
#   real GPU (VK_ICD_FILENAMES is unset): per run, VmRSS after 5 s and the CPU % over seconds 5-15 (from /proc/PID/stat).
set -euo pipefail
bin=$1
runs=${2:-5}
mode=${3:-headless}
repo=$(cd "$(dirname "$0")/.." && pwd)

if [ "$mode" = wayland ]; then
  unset VK_ICD_FILENAMES
  ticks=$(getconf CLK_TCK)
  for run in $(seq 1 "$runs"); do
    "$bin" run --no-reload --backend=jit "$repo/examples/bar" >/dev/null 2>&1 &
    pid=$!
    sleep 5
    rss=$(awk '/VmRSS/ {print $2}' "/proc/$pid/status")
    before=$(awk '{print $14 + $15}' "/proc/$pid/stat")
    sleep 10
    after=$(awk '{print $14 + $15}' "/proc/$pid/stat")
    kill "$pid"
    wait "$pid" 2>/dev/null || true
    cpu=$(awk -v d="$((after - before))" -v t="$ticks" 'BEGIN { printf "%.2f", d / t / 10 * 100 }')
    echo "wayland run$run vmrss_kB=$rss cpu_percent=$cpu"
  done
  exit 0
fi

cd "$repo/tests/golden/inspect/sample_bar"
unset NIRI_SOCKET WAYLAND_DISPLAY
if [ -n "${KACHEL_LAVAPIPE_ICD:-}" ]; then
  export VK_ICD_FILENAMES=$KACHEL_LAVAPIPE_ICD
fi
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
