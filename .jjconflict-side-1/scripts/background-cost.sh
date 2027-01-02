#!/usr/bin/env bash
# What a wallpaper costs in the example bar (M10, ADR 0091): memory, and CPU when idle and while it changes.
# usage: scripts/background-cost.sh KACHEL_BINARY PICTURE_A PICTURE_B [RUNS]
#   Runs `examples/bar` on the current $WAYLAND_DISPLAY and $NIRI_SOCKET, on the real GPU, once without a picture and once with
#   PICTURE_A, RUNS times (default 3). It covers your wallpaper while it runs, about 40 s per run. Your remembered choice is
#   not touched: the bar gets a state directory of its own. Other flags for `kachel run` (such as a fake niri) go into $FLAGS.
#   Prints per run: VmRSS and Pss after 5 s, the GPU memory that the driver reports (0 when it reports none), the CPU % over
#   10 s of rest, and the CPU % while the picture fades between A and B and the theme between light and dark (10 changes).
set -euo pipefail
bin=$(realpath "$1"); a=$(realpath "$2"); b=$(realpath "$3"); runs=${4:-3}
repo=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d); pid=
trap '[ -n "$pid" ] && kill "$pid" 2>/dev/null; rm -rf "$work"' EXIT
hz=$(getconf CLK_TCK)
ticks() { awk '{print $14 + $15}' "/proc/$pid/stat"; }
now() { date +%s%N; }
percent() { awk -v t="$1" -v ns="$2" -v hz="$hz" 'BEGIN { printf "%.1f", t / hz / (ns / 1e9) * 100 }'; }
gpu_mb() { # Each client of the driver once: several descriptors can show the same one.
  cat "/proc/$pid"/fdinfo/* 2>/dev/null | awk '
    /^drm-client-id:/ { id = $2 }
    /^drm-(resident|memory)-[a-z0-9]+:/ && $2 > 0 { size[id "/" $1] = $2 / ($3 == "MiB" ? 1 : 1024) }
    END { for (k in size) sum += size[k]; printf "%.1f", sum }'
}
ask() { "$bin" inspect --socket "$work/socket" "$@" >/dev/null; }
for mode in without with; do
  for run in $(seq "$runs"); do
    rm -rf "$work/state" "$work/socket"; mkdir -p "$work/state/kachel-bar"
    [ "$mode" = with ] && printf '{"path":"%s"}' "$a" > "$work/state/kachel-bar/wallpaper.json"
    # shellcheck disable=SC2086
    XDG_STATE_HOME=$work/state "$bin" run --no-reload --inspect-socket "$work/socket" ${FLAGS:-} "$repo/examples/bar" \
      >"$work/out" 2>&1 &
    pid=$!
    sleep 5
    rss=$(awk '/VmRSS/ {printf "%.1f", $2 / 1024}' "/proc/$pid/status")
    pss=$(awk '/^Pss:/ {printf "%.1f", $2 / 1024}' "/proc/$pid/smaps_rollup")
    gpu=$(gpu_mb)
    t=$(ticks); n=$(now); sleep 10; idle=$(percent $(($(ticks) - t)) $(($(now) - n)))
    change=-
    if [ "$mode" = with ]; then
      ask state.set path=wallpaper name=layers value="[{\"number\":1,\"path\":\"$a\"},{\"number\":2,\"path\":\"$b\"}]"
      ask wait timeout=10000
      t=$(ticks); n=$(now)
      for i in $(seq 5); do
        ask state.set path=wallpaper name=shown value=2; ask state.set path=theme name=dark value=false; sleep 0.6
        ask state.set path=wallpaper name=shown value=1; ask state.set path=theme name=dark value=true; sleep 0.6
      done
      change=$(percent $(($(ticks) - t)) $(($(now) - n)))
    fi
    kill "$pid"; wait "$pid" 2>/dev/null || true; pid=
    echo "$mode picture, run $run: rss_MB=$rss pss_MB=$pss gpu_MB=$gpu idle_cpu_percent=$idle change_cpu_percent=$change"
  done
done
