#!/usr/bin/env bash
# A state directory of the shell that cannot be written: a file stands where its folder goes. The row of the program says so, in words,
# and the run goes on without a panic.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state"
mkdir -p "$XDG_STATE_HOME"
: >"$XDG_STATE_HOME/prompt"
settings_start
settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#settings-rows-9 >/dev/null; insp wait >/dev/null
insp click surface="$W" node=#settings-rows-11 >/dev/null; insp wait >/dev/null
# The write is answered in real time: the row shows it after a moment.
not_written() { insp wait >/dev/null; insp find surface="$W" type=Text | grep -qF "not written"; }
wait_until not_written
expect_in "the row of foot says the file is not written" "$(reason_of "$W" theme-problem-foot)" "not written"
expect_eq "no file of foot is made" "$(test -e "$XDG_STATE_HOME/prompt/foot-colors.ini" && echo yes)" ""
expect_eq "no panic in the run" "$(grep -c 'panic\[' "$LOG")" "0"
finish "a state directory that cannot be written"
