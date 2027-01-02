#!/usr/bin/env bash
# The gallery by mouse: a click chooses a row and turns a tile, the wheel moves the slider a step, a press that is
# only a click does not set the slider, and a drag sets it to where the pointer is.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT/gallery"

insp click surface=window-1 node=#list-1 >/dev/null
expect_text "a click chooses the second row" window-1 "chosen 1"

insp click surface=window-1 node=#tile-wifi >/dev/null
expect_in "a click turns the wifi tile off" "$(insp --json state.get path=main)" '"wifi":false'

insp scroll surface=window-1 node=#slider dy=-48 >/dev/null
expect_text "the wheel up raises the slider a step" window-1 "level 55 %"
insp scroll surface=window-1 node=#slider dy=48 >/dev/null
insp scroll surface=window-1 node=#slider dy=48 >/dev/null
expect_text "the wheel down lowers it a step, twice" window-1 "level 45 %"

reply=$(insp click surface=window-1 node=#row-plain)
expect_in "a click presses the sample row" "$reply" "clicked"

# A press and release in place is a click: the slider has no place on its track for a click, so it stays.
insp click surface=window-1 node=#slider >/dev/null
expect_text "a click does not set the slider" window-1 "level 45 %"

# A drag that starts in the middle of the track and goes 44 px to the right sets it to 70 %: the value follows the pointer.
read -r x y <<< "$(centre_of window-1 slider)"
left=$((x - 110))  # the track starts at the left edge of the slider, 220 px wide
insp pointer surface=window-1 x="$((left + 110))" y="$y" action=down >/dev/null
insp pointer surface=window-1 x="$((left + 154))" y="$y" action=move >/dev/null
insp pointer surface=window-1 x="$((left + 154))" y="$y" action=up >/dev/null
expect_text "a drag of 44 px from the middle sets the slider to 70 %" window-1 "level 70 %"

# The field takes the focus by a click, and the typed text is read back.
insp click surface=window-1 node=#field >/dev/null
insp type surface=window-1 text=kachel >/dev/null
expect_text "the typed text is read back after a click" window-1 "typed kachel"

# The dialog's second button is pressed by a click.
insp click surface=window-1 node=#dialog-1 >/dev/null
expect_text "a click on the second button answers Later" window-1 "answer Later"

finish
