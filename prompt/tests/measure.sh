#!/usr/bin/env bash
# The measurement of the shell, headless and with short times: it prints three rows of CPU, PSS and RSS, the frames that
# the moving window drew, and it ends the shell that it started itself.
source "$(dirname "$0")/lib.sh"

out=$(MEASURE_SETTLE=1 MEASURE_REST=1 MEASURE_MOVE=3 MEASURE_AFTER=1 MEASURE_PERIOD=500 bash "$ROOT/measure.sh" 2>"$TMP/err")
status=$?
expect_eq "the run ends with status 0" "$status" 0
expect_in "the run says that it is headless" "$out" "renderer: headless"
expect_eq "three rows with CPU, PSS and RSS figures" \
  "$(printf '%s\n' "$out" | grep -cE '[0-9]+\.[0-9]+ +[0-9]+\.[0-9]+ +[0-9]+\.[0-9]+$')" 3

frames=$(printf '%s\n' "$out" | sed -n 's/^frames drawn while moving: //p')
expect_eq "the moving window draws frames" "$([ "${frames:-0}" -gt 0 ] && echo yes || echo no)" yes

pid=$(printf '%s\n' "$out" | sed -n 's/^shell: PID //p')
expect_in "the run names the shell it started" "$out" "shell: PID "
expect_eq "the shell it started is ended" "$(if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then echo alive; else echo gone; fi)" gone

finish "the headless measurement prints its figures and ends its shell"
