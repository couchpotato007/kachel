#!/usr/bin/env bash
# Frame time and CPU of the calendar panel's slide (#126, ADR 0075). Runs examples/bar, opens and closes the calendar
# again and again with the pointer on it, and reads the frame log of the run (KACHEL_FRAME_LOG, #126).
# usage: scripts/panel-motion.sh KACHEL_BINARY [headless|wayland] [CYCLES] [-- RUN_ARGS...]
#   headless (default): the bar runs with the fakes of tests/golden/inspect/sample_bar and lavapipe when KACHEL_LAVAPIPE_ICD
#   is set; the clock is moved with `clock.advance`, 100 ms per step.
#   wayland: the bar runs on the current $WAYLAND_DISPLAY (and $NIRI_SOCKET), with a real clock; the steps are sleeps.
#   VK_ICD_FILENAMES is unset; KACHEL_LAVAPIPE_ICD is used only when /dev/dri does not exist.
#   CYCLES (default 40): one cycle is open (click the clock), at 100 ms the pointer over a day, at 200 ms over another day,
#   at 300 ms close (click the clock), then 250 ms for the slide out.
#   RUN_ARGS go to `kachel run`, before the path of the bar.
# Output: one line per group (slide = the frames whose surfaces name a panel; all = every frame of the loop): count, median,
# p95 and max of cpu_us and wall_us, median and p95 of present_us (the CPU time of the presents, #128) and of build_us
# (cpu_us - present_us, the rest of the frame), and the panel layouts that were full and reused. A line counts how
# often the panels were drawn as a texture (none, drawn, moved; M7-05). The slide line also counts
# the bar entries that were presented and skipped (#128). Wayland adds the loop's frames per second and cpu_percent of the
# shell process; when the script chose lavapipe, that is an upper bound, as lavapipe draws on the CPU. Then the thresholds of
# ADR 0075 (2000 us per frame) and ADR 0078 (7 % CPU) with `over` or `under`.
set -euo pipefail

usage() {
  echo "usage: scripts/panel-motion.sh KACHEL_BINARY [headless|wayland] [CYCLES] [-- RUN_ARGS...]" >&2
  exit 2
}

[ $# -ge 1 ] || usage
bin=$1
shift
mode=headless
lavapipe=0
cycles=40
if [ $# -gt 0 ] && [ "$1" != -- ]; then
  mode=$1
  shift
fi
if [ $# -gt 0 ] && [ "$1" != -- ]; then
  cycles=$1
  shift
fi
run_args=()
if [ $# -gt 0 ]; then
  [ "$1" = -- ] || usage
  shift
  run_args=("$@")
fi
case "$mode" in headless | wayland) ;; *) usage ;; esac
case "$cycles" in '' | *[!0-9]*) usage ;; esac
[ "$cycles" -ge 1 ] || usage
[ -x "$bin" ] || { echo "panel-motion: not an executable: $bin" >&2; exit 2; }

repo=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
sock="$work/inspect.sock"
log="$work/frames.jsonl"
marks="$work/marks"
pid=""

cleanup() {
  if [ -n "$pid" ]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT INT TERM

die() {
  echo "panel-motion: $*" >&2
  exit 1
}

# One inspector request on the shell's socket; its output goes to stdout, a failure stops the script.
ask() {
  local out
  if ! out=$("$bin" inspect --socket "$sock" "$@" 2>&1); then
    die "inspect $* failed: $out"
  fi
  printf '%s\n' "$out"
}

# The first node with the id $1: sets surf and path (the first match of the reply, read again before each use).
# It waits up to 10 s for the node: the bar's first frame may not be there yet.
locate() {
  local out tries
  for tries in $(seq 1 100); do
    out=$(ask --json find "id=$1")
    surf=$(printf '%s\n' "$out" | grep -o '"surface":"[^"]*"' | head -1 | cut -d'"' -f4 || true)
    path=$(printf '%s\n' "$out" | grep -o '"path":"[^"]*"' | head -1 | cut -d'"' -f4 || true)
    [ -z "$surf" ] || [ -z "$path" ] || return 0
    sleep 0.1
  done
  die "no node with id $1 (the bar did not show it)"
}

# Moves the clock on by $1 ms (headless) or waits $1 ms (wayland).
advance() {
  if [ "$mode" = headless ]; then
    ask clock.advance "by=$1" >/dev/null
  else
    sleep "$(awk -v ms="$1" 'BEGIN { printf "%.3f", ms / 1000 }')"
  fi
}

# utime + stime of the shell process in clock ticks.
ticks_of() {
  sed 's/^.*) //' "/proc/$pid/stat" | awk '{ print $12 + $13 }'
}

if [ "$mode" = headless ]; then
  cd "$repo/tests/golden/inspect/sample_bar"
  unset NIRI_SOCKET WAYLAND_DISPLAY
  if [ -n "${KACHEL_LAVAPIPE_ICD:-}" ]; then
    export VK_ICD_FILENAMES=$KACHEL_LAVAPIPE_ICD
    lavapipe=1
  fi
  KACHEL_FRAME_LOG="$log" "$bin" run --headless --no-reload --backend=jit --inspect-socket "$sock" \
    --fake time=clock.json --fake niri=niri.json "${run_args[@]}" "$repo/examples/bar" \
    >"$work/shell.out" 2>"$work/shell.err" &
  pid=$!
else
  [ -n "${WAYLAND_DISPLAY:-}" ] || die "wayland mode needs \$WAYLAND_DISPLAY"
  unset VK_ICD_FILENAMES
  if [ -n "${KACHEL_LAVAPIPE_ICD:-}" ] && [ ! -e /dev/dri ]; then
    export VK_ICD_FILENAMES=$KACHEL_LAVAPIPE_ICD
    lavapipe=1
  fi
  KACHEL_FRAME_LOG="$log" "$bin" run --no-reload --backend=jit --inspect-socket "$sock" \
    "${run_args[@]}" "$repo/examples/bar" >"$work/shell.out" 2>"$work/shell.err" &
  pid=$!
fi

# The socket opens within 10 s, or the shell's stderr says why not.
for _ in $(seq 1 100); do
  [ -S "$sock" ] && break
  if ! kill -0 "$pid" 2>/dev/null; then
    cat "$work/shell.err" >&2
    die "the shell exited before it opened its socket"
  fi
  sleep 0.1
done
if [ ! -S "$sock" ]; then
  cat "$work/shell.err" >&2
  die "the shell did not open its socket within 10 s"
fi

lines_now() {
  if [ -f "$log" ]; then wc -l <"$log" | tr -d ' '; else echo 0; fi
}

# The line count of the log before each cycle, and after the last one: the cycles of the frames are read from it.
: >"$marks"
start_ticks=0
start_time=0
if [ "$mode" = wayland ]; then
  start_ticks=$(ticks_of)
  start_time=$(date +%s.%N)
fi
lines_now >>"$marks"

for cycle in $(seq 1 "$cycles"); do
  # Open: click the clock.
  locate clock
  ask click "surface=$surf" "node=$path" >/dev/null
  advance 100

  # 100 ms: the pointer over one day, 200 ms: over another (the day numbers change by cycle; both exist in every month).
  day_a=$((1 + cycle % 28))
  day_b=$((1 + (cycle + 14) % 28))
  locate "day-$day_a"
  ask pointer "surface=$surf" "node=$path" action=move >/dev/null
  advance 100
  locate "day-$day_b"
  ask pointer "surface=$surf" "node=$path" action=move >/dev/null
  advance 100

  # 300 ms: close (the press on the clock is outside the panel), then 250 ms for the slide out.
  locate clock
  ask click "surface=$surf" "node=$path" >/dev/null
  advance 250
  lines_now >>"$marks"
done

if [ "$mode" = wayland ]; then
  end_ticks=$(ticks_of)
  end_time=$(date +%s.%N)
fi

[ -s "$log" ] || die "the frame log is empty: the bar presented no frame"

ticks=$(getconf CLK_TCK)
awk -v marks="$marks" -v out="$work" '
BEGIN { while ((getline x < marks) > 0) m[++k] = x }
{
  c = 0
  for (i = 1; i < k; i++) if (NR > m[i] && NR <= m[i + 1]) { c = i; break }
  if (c == 0) next
  wall = $0; sub(/.*"wall_us":/, "", wall); sub(/,.*/, "", wall)
  cpu = $0; sub(/.*"cpu_us":/, "", cpu); sub(/,.*/, "", cpu)
  pres = $0; sub(/.*"present_us":/, "", pres); sub(/,.*/, "", pres)
  build = cpu - pres
  frames_all++
  print wall > (out "/all.wall")
  print cpu > (out "/all.cpu")
  print pres > (out "/all.present")
  print build > (out "/all.build")
  s = $0
  while (match(s, /"name":"panel-[0-9]*","layout":"(full|reused)"/)) {
    t = substr(s, RSTART, RLENGTH)
    if (t ~ /"layout":"full"/) { full_all++ } else { reused_all++ }
    s = substr(s, RSTART + RLENGTH)
  }
  s = $0
  while (match(s, /"name":"panel-[0-9]*"[^}]*"texture":"(none|drawn|moved)"/)) {
    t = substr(s, RSTART, RLENGTH)
    if (t ~ /"texture":"drawn"$/) { tex_drawn++ } else if (t ~ /"texture":"moved"$/) { tex_moved++ } else { tex_none++ }
    s = substr(s, RSTART + RLENGTH)
  }
  if (index($0, "\"name\":\"panel-") > 0) {
    slide_cycle[c]++
    print wall > (out "/slide.wall")
    print cpu > (out "/slide.cpu")
    print pres > (out "/slide.present")
    print build > (out "/slide.build")
    s = $0
    while (match(s, /"name":"bar-[^"]*","layout":"[a-z]*","presented":(true|false)/)) {
      t = substr(s, RSTART, RLENGTH)
      if (t ~ /"presented":true$/) { bar_presented++ } else { bar_skipped++ }
      s = substr(s, RSTART + RLENGTH)
    }
    s = $0
    while (match(s, /"name":"panel-[0-9]*","layout":"(full|reused)"/)) {
      t = substr(s, RSTART, RLENGTH)
      if (t ~ /"layout":"full"/) { full_slide++ } else { reused_slide++ }
      s = substr(s, RSTART + RLENGTH)
    }
  }
}
END {
  for (i = 1; i < k; i++) print i, slide_cycle[i] + 0 > (out "/cycles")
  print frames_all + 0, full_all + 0, reused_all + 0, full_slide + 0, reused_slide + 0, bar_presented + 0, \
    bar_skipped + 0, tex_none + 0, tex_drawn + 0, tex_moved + 0 > (out "/counts")
}' "$log"

# Each cycle must show a slide: fewer than 5 slide frames in a cycle means the slide did not happen.
short=$(awk '$2 < 5 { print $1 ": " $2 }' "$work/cycles" | head -3 || true)
if [ -n "$short" ]; then
  die "fewer than 5 slide frames in a cycle (cycle: frames): $short"
fi

# count median p95 max of the values on stdin
stats() {
  sort -g | awk '
    { v[NR] = $1 }
    END {
      if (NR == 0) { print 0, "-", "-", "-"; exit }
      r = int(0.95 * NR); if (r < 0.95 * NR) r++
      if (r < 1) r = 1
      med = (NR % 2) ? v[(NR + 1) / 2] : (v[NR / 2] + v[NR / 2 + 1]) / 2
      printf "%d %.1f %.1f %.1f\n", NR, med, v[r], v[NR]
    }'
}

read -r frames_all full_all reused_all full_slide reused_slide bar_presented bar_skipped tex_none tex_drawn tex_moved \
  <"$work/counts"
read -r n_slide slide_cpu_med slide_cpu_p95 slide_cpu_max < <(stats <"$work/slide.cpu" 2>/dev/null || echo "0 - - -")
read -r _ slide_wall_med slide_wall_p95 slide_wall_max < <(stats <"$work/slide.wall" 2>/dev/null || echo "0 - - -")
read -r _ slide_pres_med slide_pres_p95 _ < <(stats <"$work/slide.present" 2>/dev/null || echo "0 - - -")
read -r _ slide_build_med slide_build_p95 _ < <(stats <"$work/slide.build" 2>/dev/null || echo "0 - - -")
read -r n_all all_cpu_med all_cpu_p95 all_cpu_max < <(stats <"$work/all.cpu")
read -r _ all_wall_med all_wall_p95 all_wall_max < <(stats <"$work/all.wall")
read -r _ all_pres_med all_pres_p95 _ < <(stats <"$work/all.present" 2>/dev/null || echo "0 - - -")
read -r _ all_build_med all_build_p95 _ < <(stats <"$work/all.build" 2>/dev/null || echo "0 - - -")

echo "slide frames=$n_slide cpu_us median=$slide_cpu_med p95=$slide_cpu_p95 max=$slide_cpu_max wall_us median=$slide_wall_med p95=$slide_wall_p95 max=$slide_wall_max present_us median=$slide_pres_med p95=$slide_pres_p95 build_us median=$slide_build_med p95=$slide_build_p95 bar_entries presented=$bar_presented skipped=$bar_skipped panel_layouts full=$full_slide reused=$reused_slide"
if grep -q '"texture"' "$log"; then
  echo "panel textures (all frames): none=$tex_none drawn=$tex_drawn moved=$tex_moved"
else
  echo "panel textures: not in this binary's frame log (no texture field)"
fi
echo "all frames=$n_all cpu_us median=$all_cpu_med p95=$all_cpu_p95 max=$all_cpu_max wall_us median=$all_wall_med p95=$all_wall_p95 max=$all_wall_max present_us median=$all_pres_med p95=$all_pres_p95 build_us median=$all_build_med p95=$all_build_p95 panel_layouts full=$full_all reused=$reused_all"

cpu_percent=""
if [ "$mode" = wayland ]; then
  cpu_percent=$(awk -v d="$((end_ticks - start_ticks))" -v t="$ticks" -v s="$start_time" -v e="$end_time" \
    'BEGIN { el = e - s; printf "%.2f", (d / t) / el * 100 }')
  fps=$(awk -v n="$frames_all" -v s="$start_time" -v e="$end_time" 'BEGIN { printf "%.1f", n / (e - s) }')
  note=""
  if [ "$lavapipe" = 1 ]; then note=" (lavapipe draws on the CPU: an upper bound)"; fi
  echo "wayland loop: frames_per_second=$fps cpu_percent=$cpu_percent$note"
fi

verdict() { awk -v v="$1" -v limit="$2" 'BEGIN { print (v + 0 > limit) ? "over" : "under" }'; }
line="thresholds (ADR 0075: 2000 us per frame, ADR 0078: 7 % CPU): slide median cpu_us=$slide_cpu_med $(verdict "$slide_cpu_med" 2000)"
if [ "$mode" = wayland ]; then
  line="$line; cpu_percent=$cpu_percent $(verdict "$cpu_percent" 7)"
fi
echo "$line"
