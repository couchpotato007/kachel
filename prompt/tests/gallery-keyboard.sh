#!/usr/bin/env bash
# The gallery by keyboard alone: Tab moves from one control to the next, the arrows, Home and End choose and set,
# Enter and Space press, and typing goes into the field. Every step is read back from the gallery's readouts.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT/gallery"

# press KEY: one key, as the keyboard sends it, to the focused control of the gallery.
press() { insp key surface=window-1 key="$1" "${@:2}"; }

# path_of ID: the path of the node with this id in the gallery.
path_of() { insp find surface=window-1 id="$1" | awk '{print $2}' | head -1; }

expect_text "the list starts at its first row" window-1 "chosen 0"

# Tab reaches the list first: it is the first control of the gallery.
reply=$(press Tab)
expect_in "Tab moves the focus to the list" "$reply" "\"focused\":\"$(path_of list)\""

press Down >/dev/null
expect_text "Down chooses the second row" window-1 "chosen 1"
press End >/dev/null
expect_text "End chooses the last row" window-1 "chosen 2"
press Home >/dev/null
expect_text "Home chooses the first row" window-1 "chosen 0"
press Up >/dev/null
expect_text "Up stays on the first row at its top" window-1 "chosen 0"

# The two sample rows take the focus by Tab, and Enter presses the one that has it.
reply=$(press Tab)
expect_in "Tab moves the focus to the first sample row" "$reply" "\"focused\":\"$(path_of row-chosen)\""
reply=$(press Return)
expect_in "Enter presses the first sample row" "$reply" "\"clicked\":\"$(path_of row-chosen)\""
reply=$(press Tab)
expect_in "Tab moves the focus to the second sample row" "$reply" "\"focused\":\"$(path_of row-plain)\""
reply=$(press space)
expect_in "Space presses the second sample row" "$reply" "\"clicked\":\"$(path_of row-plain)\""

# The wifi tile: Enter presses it and turns it off.
reply=$(press Tab)
expect_in "Tab moves the focus to the wifi tile" "$reply" "\"focused\":\"$(path_of tile-wifi)\""
press Return >/dev/null
expect_in "Enter turns the wifi tile off" "$(insp --json state.get path=main)" '"wifi":false'
expect_in "the bluetooth tile is still off" "$(insp --json state.get path=main)" '"bluetooth":false'

# The bluetooth tile: Space presses it too, and the reply names the tile as clicked.
reply=$(press Tab)
expect_in "Tab moves the focus to the bluetooth tile" "$reply" "\"focused\":\"$(path_of tile-bluetooth)\""
reply=$(press space)
expect_in "Space presses the bluetooth tile" "$reply" "\"clicked\":\"$(path_of tile-bluetooth)\""
expect_in "and turns it on" "$(insp --json state.get path=main)" '"bluetooth":true'

# The slider: the arrows step it by 5 %, Home and End go to its ends.
press Tab >/dev/null
press Right >/dev/null
expect_text "Right raises the level to 55 %" window-1 "level 55 %"
press Left >/dev/null
press Left >/dev/null
expect_text "Left twice lowers it to 45 %" window-1 "level 45 %"
press Home >/dev/null
expect_text "Home takes it to 0 %" window-1 "level 0 %"
press End >/dev/null
expect_text "End takes it to 100 %" window-1 "level 100 %"

# The field: Tab puts the cursor in it, and the typed text is read back edit by edit.
reply=$(press Tab)
expect_in "Tab moves the focus to the field" "$reply" "\"focused\":\"$(path_of field)\""
insp type surface=window-1 text=kachel >/dev/null
expect_text "the typed text is in the field's readout" window-1 "typed kachel"

# The filled sample field is the next stop (it has no readout); then the dialog: Tab moves to its first button,
# and Enter presses it.
press Tab >/dev/null
press Tab >/dev/null
reply=$(press Return)
expect_in "Enter presses the first button of the dialog" "$reply" "\"clicked\":\"$(path_of dialog-0)\""
expect_text "the answer is read back" window-1 "answer Restart"

finish
