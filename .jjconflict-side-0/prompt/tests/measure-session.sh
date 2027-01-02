#!/usr/bin/env bash
# The measurement of a running shell (`--session`): it measures the shell by its PID, opens and closes the calendar, leaves
# the shell running, and names the cases that it cannot choose a shell in.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
out=$(MEASURE_SOCKET="$SOCK" MEASURE_SETTLE=1 MEASURE_REST=1 MEASURE_MOVE=2 MEASURE_AFTER=1 MEASURE_PERIOD=500 \
  bash "$ROOT/measure.sh" --session "$PID" 2>"$TMP/err")
status=$?
expect_eq "measuring a shell by its PID ends with status 0" "$status" 0
expect_in "the run says that it measures a session" "$out" "renderer: session"
expect_eq "three rows with CPU, PSS and RSS figures" \
  "$(printf '%s\n' "$out" | grep -cE '[0-9]+\.[0-9]+ +[0-9]+\.[0-9]+ +[0-9]+\.[0-9]+$')" 3
expect_eq "the shell is still running after it was measured" "$(kill -0 "$PID" 2>/dev/null && echo alive || echo gone)" alive

# The calendar that the run opened and closed is shut: its exit glide ends once the clock moves on.
insp clock.advance settle=true >/dev/null
expect_eq "the calendar is shut after the run" "$(surface_of calendar-grid)" ""

# Without a PID the shell is looked for in the process table: none, or several, is a failure that says so. The second one is
# the service of Home Manager, whose folder is a path of the Nix store (`HASH-prompt`).
procs="$TMP/proc"
mkdir -p "$procs/100" "$procs/101" "$procs/102" "$TMP/empty"
printf 'kachel\0run\0--no-reload\0/home/user/prompt\0' > "$procs/100/cmdline"
printf '/nix/store/abc-kachel-0.1.0/bin/kachel\0run\0--no-reload\0/nix/store/4n1fdhx5ibyfclrdar5pispzxf7wqcw2-prompt\0' > "$procs/101/cmdline"
printf 'bash\0' > "$procs/102/cmdline"
# A process that has ended and is not waited for yet has an empty command line, and a headless run is a test and not the session.
mkdir -p "$procs/103" "$procs/104"
: > "$procs/103/cmdline"
printf 'kachel\0run\0--headless\0/home/user/prompt\0' > "$procs/104/cmdline"

out=$(MEASURE_PROC="$TMP/empty" bash "$ROOT/measure.sh" --session 2>&1)
expect_status "no shell in the process table" $? 1
expect_in "none says that no shell is found" "$out" "no kachel run of a prompt folder"

out=$(MEASURE_PROC="$procs" bash "$ROOT/measure.sh" --session 2>&1)
expect_status "two shells in the process table" $? 1
expect_in "several names how many match" "$out" "2 kachel runs of prompt folders match"
expect_not_in "a process without a command line is passed over in silence" "$out" "argv"

out=$(bash "$ROOT/measure.sh" --session 999999999 2>&1)
expect_status "a PID that is not running" $? 1
expect_in "a PID that is not running is named" "$out" "no process 999999999"

out=$(bash "$ROOT/measure.sh" --session $$ 2>&1)
expect_status "a process that is not kachel" $? 1
expect_in "the PID of another program is refused" "$out" "is not a kachel run"

stop_shell
finish "the session measurement measures by PID and chooses no shell of its own"
