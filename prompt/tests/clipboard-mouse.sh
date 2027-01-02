#!/usr/bin/env bash
# The clipboard by mouse: hovering a row chooses it, and its two buttons are on the chosen row: pin pins it (the accent mark
# shows), delete deletes it. A click on a row copies the entry and closes the clipboard; a press outside it closes it.
source "$(dirname "$0")/lib.sh"

clip_surface() { insp --json find id=clipboard | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
# line_of_t SURFACE TEXT: the line of the tree where a text node shows TEXT.
line_of_t() { insp tree surface="$1" | grep -nF "text=\"$2\"" | head -1 | cut -d: -f1; }
# id_of TEXT: the id of the history entry whose text has TEXT.
id_of() { insp --json clipboard.history | sed 's/{"id":/\n{"id":/g' | grep -F -- "$1" | head -1 | grep -oE '"id":[0-9]+' | grep -oE '[0-9]+'; }

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake clipboard="$FAKES/clipboard.json"
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
last=$(id_of "last copy"); indented=$(id_of "indented first"); picture=$(id_of "1920")

# Hovering the picture row chooses it: the buttons move to it.
insp pointer surface="$S" node=#row-$picture action=move >/dev/null
insp wait >/dev/null
expect_node "hovering a row chooses it, and its buttons come with it" "$S" "del-$picture"
expect_no_node "the row that was chosen has no buttons" "$S" "del-$last"

# Pin on the chosen row: the accent mark shows at the row, and the button says unpin.
insp click surface="$S" node=#pin-$picture >/dev/null
insp wait >/dev/null
expect_text "pin turns the button into unpin" "$S" "unpin"
expect_text "a pinned picture says that it is pinned for this run only" "$S" "this run"
expect_in "the pinned row has the accent mark" "$(insp tree surface="$S")" "10.0x3.0"
expect_eq "the pinned picture is listed above the rest" \
  "$([ "$(line_of_t "$S" "1920 × 1080")" -lt "$(line_of_t "$S" "last copy")" ] && echo yes)" "yes"

# Delete on a row deletes it from the history and from the list.
insp click surface="$S" node=#del-$picture >/dev/null
insp wait >/dev/null
expect_eq "delete sends the entry's removal" "$(fake_log clipboard | grep -cF "\"remove\",\"id\":$picture")" "1"
expect_no_text "the row is gone" "$S" "1920 × 1080"

# A click on a row copies it and closes the clipboard.
insp click surface="$S" node=#row-$indented >/dev/null
insp wait >/dev/null
expect_eq "a click on a row copies its entry" "$(fake_log clipboard | grep -F '"put"')" \
  "{\"Clipboard\":{\"op\":\"put\",\"id\":$indented,\"kind\":\"text\"}}"
expect_eq "and closes the clipboard" "$(clip_surface)" ""

# A press on the bar beside the panel closes it.
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
insp click surface=bar-DP-1 x=20 y=10 >/dev/null  # the bar beside the panel, not the panel
insp wait >/dev/null
expect_eq "a press outside the clipboard closes it" "$(clip_surface)" ""

finish "the clipboard by mouse: hover, pin, delete, copy, and a press outside"
