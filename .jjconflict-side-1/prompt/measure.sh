#!/usr/bin/env bash
# Measures the CPU and the memory of the shell: a window at rest, a window while a panel moves, and a window at rest
# again. Without an argument it starts a headless shell of its own with the fakes and ends it. With `--session [PID]` it
# measures the running shell of the user's session: it only reads /proc, and it opens and closes the calendar.
#
# Times in seconds: MEASURE_SETTLE (5), MEASURE_REST (20), MEASURE_MOVE (20), MEASURE_AFTER (10). MEASURE_PERIOD is the
# time in ms between two toggles of the calendar (500). MEASURE_PROC is the process table (/proc); MEASURE_SOCKET is the
# inspector socket of a session shell that is not at its default place.
#
# CPU is utime + stime of all threads of the shell, in per cent of one core. PSS and RSS come from smaps_rollup, in MiB.
set -u

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FAKES="$ROOT/fakes"
PROC="${MEASURE_PROC:-/proc}"
SETTLE="${MEASURE_SETTLE:-5}"
REST="${MEASURE_REST:-20}"
MOVE="${MEASURE_MOVE:-20}"
AFTER="${MEASURE_AFTER:-10}"
PERIOD="${MEASURE_PERIOD:-500}"
TICKS="$(getconf CLK_TCK)"
MODE=headless
PID=""
SOCK=""
TMP=""
OWN=0
FRAMES=0

die() { echo "measure: $*" >&2; exit 1; }

# cleanup: ends the shell that this run started, and its folder.
cleanup() {
  if [ "$OWN" = 1 ] && [ -n "$PID" ]; then
    kill -TERM "$PID" 2>/dev/null
    wait "$PID" 2>/dev/null
  fi
  if [ -n "$TMP" ]; then rm -rf "$TMP"; fi
}
trap cleanup EXIT

now_ms() { echo $(( $(date +%s%N) / 1000000 )); }

# kachel_run PID: true when the process is a kachel run (argv[0] is kachel, and `run` is one of its arguments).
kachel_run() {
  local -a argv
  mapfile -d '' -t argv < "$PROC/$1/cmdline" 2>/dev/null || return 1
  # A process that has ended has an empty command line until it is waited for.
  [ "${#argv[@]}" -gt 0 ] && [ "${argv[0]##*/}" = kachel ] || return 1
  local a
  for a in "${argv[@]:1}"; do [ "$a" = run ] && return 0; done
  return 1
}

# prompt_run PID: true when the process is a `kachel run` of a folder named prompt, or of its copy in the Nix store
# (`/nix/store/HASH-prompt`), which the service of Home Manager runs. A headless run is a test, not the session.
prompt_run() {
  local -a argv
  mapfile -d '' -t argv < "$PROC/$1/cmdline" 2>/dev/null || return 1
  kachel_run "$1" || return 1
  local a b
  for a in "${argv[@]:1}"; do [ "$a" = --headless ] && return 1; done
  for a in "${argv[@]:1}"; do
    b="${a%/}"
    case "$b" in /nix/store/*-prompt) return 0 ;; esac
    [ "${b##*/}" = prompt ] && return 0
  done
  return 1
}

# own PID: true when the process belongs to the user that runs this script.
own() { [ "$(stat -c %u "$PROC/$1" 2>/dev/null)" = "$(id -u)" ]; }

# find_session: the one kachel run of a prompt folder of this user; with none or several it says so and ends.
find_session() {
  local d pid
  local -a found=()
  for d in "$PROC"/[0-9]*; do
    [ -d "$d" ] || continue
    pid="${d##*/}"
    if own "$pid" && prompt_run "$pid"; then found+=("$pid"); fi
  done
  case "${#found[@]}" in
    0) die "no kachel run of a prompt folder of this user: give the PID" ;;
    1) PID="${found[0]}" ;;
    *) die "${#found[@]} kachel runs of prompt folders match (PIDs ${found[*]}): give the PID" ;;
  esac
}

# check_pid: the PID that was given is a kachel run of this user.
check_pid() {
  [ -d "$PROC/$PID" ] || die "no process $PID"
  own "$PID" || die "process $PID is not of this user"
  kachel_run "$PID" || die "process $PID is not a kachel run"
}

# start_headless: a headless shell of the prompt with the fakes, in a folder of its own.
start_headless() {
  TMP="$(mktemp -d "${TMPDIR:-/tmp}/measure.XXXXXX")" || die "no temporary folder"
  export XDG_CONFIG_HOME="$TMP/config"
  mkdir -p "$XDG_CONFIG_HOME/kachel"
  SOCK="$TMP/shell.sock"
  # The shell of this run is headless: it must not reach the niri or the display of the session.
  unset NIRI_SOCKET WAYLAND_DISPLAY
  kachel run --headless --inspect-socket "$SOCK" \
    --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
    --fake audio="$FAKES/sound-one.json" --fake dbus="$FAKES/network.json" \
    "$ROOT" >"$TMP/run.log" 2>&1 &
  PID=$!
  OWN=1
  local i
  for i in $(seq 1 200); do
    if [ -S "$SOCK" ] && kachel inspect --socket "$SOCK" tree >/dev/null 2>&1; then break; fi
    kill -0 "$PID" 2>/dev/null || break
    sleep 0.05
  done
  kachel inspect --socket "$SOCK" tree >/dev/null 2>&1 || die "the shell did not start: $(head -c 400 "$TMP/run.log")"
}

# ticks: utime + stime of all threads of the shell, in clock ticks. The name of the process may hold blanks, so the
# fields are counted after its closing parenthesis.
ticks() {
  awk '{ sub(/.*\) /, ""); print $12 + $13 }' "$PROC/$PID/stat" 2>/dev/null | grep -E '^[0-9]+$' || die "the shell $PID is gone"
}

# mem: "PSS RSS" of the shell in MiB.
mem() {
  local out
  out=$(awk '$1 == "Pss:" { p += $2 } $1 == "Rss:" { r += $2 } END { printf "%.1f %.1f", p / 1024, r / 1024 }' \
    "$PROC/$PID/smaps_rollup" 2>/dev/null)
  [ -n "$out" ] || die "the shell $PID is gone"
  echo "$out"
}

# frames_total: the frames that the surfaces of the headless shell have presented, all added up.
frames_total() {
  kachel inspect --socket "$SOCK" --json tree | grep -oE '"frames":[0-9]+' | awk -F: '{ s += $2 } END { print s + 0 }'
}

# toggle_calendar: opens the calendar, or closes it. A headless shell has its fake clock moved to the frames of the change.
toggle_calendar() {
  if [ "$MODE" = headless ]; then
    kachel call --socket "$SOCK" panels toggle calendar >/dev/null || die "the calendar does not toggle"
    kachel inspect --socket "$SOCK" clock.advance settle=true >/dev/null
  elif [ -n "${MEASURE_SOCKET:-}" ]; then
    kachel call --socket "$MEASURE_SOCKET" panels toggle calendar || die "the calendar does not toggle"
  else
    kachel call --pid "$PID" panels toggle calendar || die "the calendar does not toggle"
  fi
}

# move_window: opens and closes the calendar every PERIOD ms, for MOVE seconds, and leaves it shut.
move_window() {
  local t0 open=0 before after
  t0=$(now_ms)
  if [ "$MODE" = headless ]; then before=$(frames_total); fi
  while [ $(( $(now_ms) - t0 )) -lt $(( MOVE * 1000 )) ]; do
    toggle_calendar
    open=$(( 1 - open ))
    if [ "$MODE" = headless ]; then
      after=$(frames_total)
      if [ "$after" -gt "$before" ]; then FRAMES=$(( FRAMES + after - before )); fi
      before=$after
    fi
    sleep "$(awk -v p="$PERIOD" 'BEGIN { print p / 1000 }')"
  done
  if [ "$open" = 1 ]; then
    toggle_calendar
    if [ "$MODE" = headless ]; then
      after=$(frames_total)
      if [ "$after" -gt "$before" ]; then FRAMES=$(( FRAMES + after - before )); fi
    fi
  fi
}

# measure LABEL COMMAND...: runs COMMAND and prints the row of the CPU, PSS and RSS over the time it took.
measure() {
  local label="$1" t0 t1 k0 k1 pss rss cpu
  shift
  k0=$(ticks); t0=$(now_ms)
  "$@"
  t1=$(now_ms); k1=$(ticks)
  read -r pss rss <<< "$(mem)"
  cpu=$(awk -v dk="$(( k1 - k0 ))" -v dt="$(( t1 - t0 ))" -v hz="$TICKS" \
    'BEGIN { printf "%.1f", dk / hz / (dt / 1000) * 100 }')
  printf '%-74s %6s %9s %9s\n' "$label" "$cpu" "$pss" "$rss"
}

main() {
  case "${1:-}" in
    "") ;;
    --session)
      MODE=session
      if [ -n "${2:-}" ]; then PID="$2"; check_pid; else find_session; fi
      ;;
    *) die "unknown argument: $1 (without one, or --session [PID])" ;;
  esac
  if [ "$MODE" = headless ]; then start_headless; fi

  echo "measure of the shell (version: $(kachel --version))"
  echo "shell: PID $PID"
  if [ "$MODE" = headless ]; then
    echo "renderer: headless, offscreen (VK_ICD_FILENAMES: ${VK_ICD_FILENAMES:-not set})"
  else
    echo "renderer: session"
  fi
  echo "machine: $(awk -F': ' '/^model name/ { print $2; exit }' "$PROC/cpuinfo" 2>/dev/null || true)"
  echo "clock ticks: $TICKS per second"
  echo
  printf '%-74s %6s %9s %9s\n' "what" "CPU %" "PSS MiB" "RSS MiB"

  sleep "$SETTLE"
  measure "at rest, after $SETTLE s of settling, over $REST s" sleep "$REST"
  measure "while a panel moves (open and close every $PERIOD ms), over $MOVE s" move_window
  measure "at rest again, over $AFTER s" sleep "$AFTER"

  echo
  if [ "$MODE" = headless ]; then
    echo "frames drawn while moving: $FRAMES"
    echo "headless: the fake clock moves only when this script advances it, so the rest rows show the shell without the"
    echo "real clock's timers, and the moving row is the cost of the frames it asks for on a software renderer. These are"
    echo "not the figures of a session."
    if grep -q 'panic\[' "$TMP/run.log"; then die "the shell panicked: $(grep -m1 'panic\[' "$TMP/run.log")"; fi
  fi
}

main "$@"
