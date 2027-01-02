#!/usr/bin/env bash
# The switches of the programs by the keyboard alone: Tab to the settings, Down to the row, Space or Enter turns its switch.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state"
STATE="$XDG_STATE_HOME/prompt"
settings_start
settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
# The fold "for other programs" opens by Enter on its row; its rows follow it.
insp key surface="$W" key=Tab >/dev/null; insp wait >/dev/null
for i in $(seq 1 9); do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "Enter on the fold opens the rows of the programs" "$(insp find surface="$W" type=Text)" 'text="foot"' 
# The focus is on the fold: niri is the next row, and foot the one after it.
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=space >/dev/null; insp wait >/dev/null
expect_eq "space turns foot's switch on, and its file is written" "$(test -e "$STATE/foot-colors.ini" && echo yes)" "yes"
expect_in "the file of foot holds the colours" "$(cat "$STATE/foot-colors.ini" 2>/dev/null)" "background=221f26"
finish "the programs by the keyboard alone"
