#!/usr/bin/env bash
# The clock of the bar follows the choices of the time page: the seconds switch adds the seconds, the 12 hours choice gives
# the hour without a zero and with pm, and the choices are kept in the file of the clock, so a new start shows them again.
source "$(dirname "$0")/lib.sh"

# The clock runs on, so the checks read its shape (hh:mm:ss, pm), not the time of a moment.
BAR() { insp find surface=bar-DP-1 type=Text; }
# No fake of the files: the choices are written to the configuration of the test, and a second start reads them back.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
expect_text "the clock shows the hour and the minute at first" bar-DP-1 "14:32"
settings_call settings open time >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#time.seconds-switch >/dev/null; insp wait >/dev/null
expect_in "the seconds show on the bar" "$(BAR)" 'text="14:32:'

insp click surface="$W" node=#time.hours-choice >/dev/null; insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
sleep 0.3
expect_in "the hour has no zero in front on 12 hours" "$(BAR)" 'text="2:32:'
expect_in "the 12 hours show am or pm" "$(BAR)" ' pm"'
expect_in "the choices are kept in the file of the clock" "$(cat "$XDG_CONFIG_HOME/clock/settings.json" 2>/dev/null)" '"hours": "12h"'
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
expect_in "a new start of the shell keeps the 12 hours and the seconds" "$(BAR)" 'text="2:32:'
stop_shell

finish "the clock shows the seconds and the 12 hours that the time page chose, and keeps them"
