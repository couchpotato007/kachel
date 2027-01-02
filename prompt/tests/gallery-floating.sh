#!/bin/bash
# The floating surface in the gallery: it opens on a click as a surface of its own, with a gap of 8 px to the edges it
# sits on and a frame with its title; Escape closes it, and a click on the surface's text does not.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT/gallery"

expect_text "the floating dialog starts closed" window-1 "floating closed"
expect_no_node "there is no floating surface at the start" window-1 floating
insp click surface=window-1 node=#open-floating >/dev/null
insp wait >/dev/null
expect_text "the click opens the floating dialog" window-1 "floating open"

# The gallery has no other panel, so the one panel surface of the run is the floating dialog.
s=$(insp tree | grep -oE '^surface panel-[0-9]+' | head -1 | cut -d' ' -f2)
expect_in "the floating dialog is a surface of its own" "$s" "panel-"
expect_in "it has a gap of 8 px to the edges it sits on" "$(insp --json tree surface="$s")" '"margin":8.0'
expect_text "it has the title of its frame" "$s" "build"
expect_text "and its question" "$s" "kachel: 412 tests passed"

insp key surface="$s" key=Escape >/dev/null
insp wait >/dev/null
expect_text "Escape closes it" window-1 "floating closed"
expect_eq "its surface is gone" "$(insp tree | grep -c '^surface panel-')" "0"

finish "the floating surface"
