#!/usr/bin/env bash
# Panels by keyboard alone: the control center is opened by a click, then the keys move the focus, change the slider
# and press the tiles and the rows. `?` shows the keys, the first Escape goes back out of them, and the second closes.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

s1=$(stage_of DP-1)
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
press() { insp key surface="$s1" key="$1" "${@:2}"; }
focus() { insp --json state.get path=panels | grep -oE '"control_focus":[0-9]+' | grep -oE '[0-9]+$'; }
expect_text "the control center is open" "$s1" "keep awake"

expect_eq "the first item has the focus" "$(focus)" "0"
press Down >/dev/null
expect_eq "Down moves the focus to the second item" "$(focus)" "1"
press j >/dev/null
expect_eq "j moves the focus to the slider" "$(focus)" "2"
press Down >/dev/null; press Down >/dev/null; press Down >/dev/null; press Down >/dev/null
expect_eq "Down stops at the last item" "$(focus)" "5"
press k >/dev/null
expect_eq "k moves the focus back up" "$(focus)" "4"
press Home >/dev/null
expect_eq "Home goes to the first item" "$(focus)" "0"

# The tiles: Space presses the first one, Enter presses it again.
press space >/dev/null
expect_in "Space turns the keep awake tile on" "$(insp --json state.get path=panels)" '"keep_awake":true'
press Return >/dev/null
expect_in "Enter turns it off again" "$(insp --json state.get path=panels)" '"keep_awake":false'

# The slider: l raises it by 5 %, h lowers it.
press Down >/dev/null; press Down >/dev/null
expect_eq "the slider has the focus" "$(focus)" "2"
press l >/dev/null; press Right >/dev/null
expect_text "l and Right raise the level to 60 %" "$s1" "level 60 %"
press h >/dev/null
expect_text "h lowers the level to 55 %" "$s1" "level 55 %"

# The rows: the focus on the third row and Enter chooses it.
press End >/dev/null
expect_eq "End goes to the last item" "$(focus)" "5"
press Return >/dev/null
expect_in "Enter chooses the last row" "$(insp --json state.get path=panels)" '"control_row":2' 

# `?` shows the keys; the first Escape goes back out of them, the second closes the panel.
press question >/dev/null
expect_text "? shows the keys of the panel" "$s1" "keys"
expect_no_text "the keys replace the content" "$s1" "keep awake"
press Escape >/dev/null
insp wait >/dev/null
expect_text "the first Escape goes back to the content" "$s1" "keep awake"
expect_text "and the panel is still open" "$s1" "level 55 %"
press Escape >/dev/null
insp wait >/dev/null
expect_no_text "the second Escape closes the panel" "$s1" "keep awake"
expect_in "the stage is click-through again" "$(insp --json tree surface="$s1")" '"click_through":true'

finish "panels by keyboard alone"
