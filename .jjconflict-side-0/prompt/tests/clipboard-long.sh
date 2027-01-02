#!/usr/bin/env bash
# The clipboard with a long text: a line that is wider than its row is cut with an ellipsis at the row's width, and the note
# and the buttons of the chosen row keep their room beside it, so the text never runs under them. A text of two lines does
# the same on its chosen row, line by line.
source "$(dirname "$0")/lib.sh"

clip_surface() { insp --json find id=clipboard | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
# id_of TEXT: the id of the history entry whose text has TEXT (the entries are one to a line of the JSON).
id_of() { insp --json clipboard.history | sed 's/{"id":/\n{"id":/g' | grep -F -- "$1" | head -1 | grep -oE '"id":[0-9]+' | grep -oE '[0-9]+'; }
# right_of SURFACE ID: the right edge of the node with this id, in logical pixels.
right_of() { bounds_of "$1" "$2" | awk '{ print $1 + $3 }'; }
# left_of SURFACE ID: the left edge of the node with this id, in logical pixels.
left_of() { bounds_of "$1" "$2" | awk '{ print $1 }'; }
# expect_before DESCRIPTION A B: A is not right of B (both are numbers of logical pixels).
expect_before() {
  CHECKS=$((CHECKS + 1))
  if [ -z "$2" ] || [ -z "$3" ] || ! awk -v a="$2" -v b="$3" 'BEGIN { exit !(a <= b + 0.01) }'; then
    FAILED+=("$1: $2 is right of $3, or has no box")
  fi
}
# expect_ellipsis DESCRIPTION SURFACE ID: the text node is cut with an ellipsis.
expect_ellipsis() {
  CHECKS=$((CHECKS + 1))
  if ! node_chunk "$2" "$3" | grep -qF '"ellipsis":true'; then
    FAILED+=("$1: the text #$3 on $2 is not cut with an ellipsis")
  fi
}

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake clipboard="$FAKES/clip-long.json"

kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
expect_in "the clipboard opens as a panel" "$S" "panel-"

# One line of 10 000 characters: the search chooses it, so it is the chosen row with its buttons.
insp type surface="$S" text=xxx >/dev/null
insp wait >/dev/null
X=$(id_of "xxxxxxxxxx")
expect_node "the long row has its pin button" "$S" "pin-$X"
expect_ellipsis "the long line is cut with an ellipsis" "$S" "row-$X-text-0"
expect_before "the long line ends before the note" "$(right_of "$S" "row-$X-text-0")" "$(left_of "$S" "row-$X-note")"
# expect_wide DESCRIPTION SURFACE ID MIN: the node is at least MIN logical pixels wide (a squeezed note is no note).
expect_wide() {
  CHECKS=$((CHECKS + 1))
  if ! awk -v a="$(bounds_of "$2" "$3" | awk '{ print $3 }')" -v b="$4" 'BEGIN { exit !(a + 0 >= b) }'; then
    FAILED+=("$1: #$3 on $2 is narrower than $4 px")
  fi
}
expect_wide "the note keeps its width" "$S" "row-$X-note" 10
expect_before "the note ends before the pin button" "$(right_of "$S" "row-$X-note")" "$(left_of "$S" "pin-$X")"
expect_before "the pin button ends before the delete button" "$(right_of "$S" "pin-$X")" "$(left_of "$S" "del-$X")"
expect_before "the delete button ends inside the row" "$(right_of "$S" "del-$X")" "$(right_of "$S" "row-$X")"
expect_before "the long line stays inside the row" "$(right_of "$S" "row-$X-text-0")" "$(right_of "$S" "row-$X")"

# A text of two lines, chosen: each line ends before the buttons.
insp key surface="$S" key=Escape >/dev/null
insp wait >/dev/null
insp type surface="$S" text=word >/dev/null
insp wait >/dev/null
W=$(id_of "word word word")
expect_node "the two-line row has its pin button" "$S" "pin-$W"
expect_before "the first line of the two-line text ends before the pin button" \
  "$(right_of "$S" "row-$W-text-0")" "$(left_of "$S" "pin-$W")"
expect_before "the second line of the two-line text ends before the pin button" \
  "$(right_of "$S" "row-$W-text-1")" "$(left_of "$S" "pin-$W")"

finish "the clipboard cuts a long text before its note and buttons"
