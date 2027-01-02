#!/usr/bin/env bash
# The floating surface in the gallery: it opens on a click as a surface of its own, with a gap of 8 px to the edges it
# sits on, a frame with its title, and the font of the shell; Escape closes it, and a click on the surface's text does not.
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
# The question breaks over lines within the width of the dialog (theme.sizes.dialog_text, 300 px): its words are texts of
# their own, and the row of them is no wider than that.
expect_text "and its question, word by word" "$s" "kachel: "
expect_text "the words of the question go on" "$s" "412 "
expect_in "the question is no wider than the dialog text" \
  "$(awk -v w="$(bounds_of "$s" floating-dialog-question | awk '{ print $3 }')" 'BEGIN { print (w <= 300.01 ? "yes" : "no") }')" "yes"
# A surface does not inherit the font of the tree it is written in, so the floating dialog sets the font of the shell itself.
expect_in "its text is in the font of the shell" "$(insp --json tree surface="$s")" '"font":"Cascadia Mono"'

insp key surface="$s" key=Escape >/dev/null
insp wait >/dev/null
expect_text "Escape closes it" window-1 "floating closed"
expect_eq "its surface is gone" "$(insp tree | grep -c '^surface panel-')" "0"

finish "the floating surface"
