#!/usr/bin/env bash
# The look of the parts, read from the tree of the gallery: a row fills its list, its note stands at the right edge, a
# row is 32 px high with a cursor pill of 30 px inside it, and every text takes its colour and size from the theme.
source "$(dirname "$0")/lib.sh"

# computed_of SURFACE ID KEY: the computed value of KEY of a leaf node with this id, as the tree writes it.
computed_of() {
  insp --json tree surface="$1" | sed 's/{"type":/\n/g' | grep -F "\"id\":\"$2\"" | head -1 \
    | grep -o '"computed":{[^}]*}' | head -1 | grep -o "\"$3\":[^,}]*" | head -1 | sed "s/\"$3\"://" | tr -d '"'
}

start_shell "$ROOT/gallery"

read -r lx ly lw lh <<< "$(bounds_of window-1 list)"
read -r rx ry rw rh <<< "$(bounds_of window-1 list-1)"
expect_num "a row is as wide as its list" "$rw" "$lw"
expect_num "a row starts at the left edge of its list" "$rx" "$lx"
expect_num "a row is 32 px high" "$rh" "32"

read -r nx ny nw nh <<< "$(bounds_of window-1 list-1-note)"
expect_num "the note stands at the right edge, 14 px in from it" "$(awk -v a="$nx" -v b="$nw" -v c="$rx" -v d="$rw" 'BEGIN { print a + b - (c + d) }')" "-14"

read -r cx cy cw ch <<< "$(bounds_of window-1 list-cursor)"
read -r px py pw ph <<< "$(painted_of window-1 list-cursor)"
expect_num "the cursor pill is 30 px high" "$ph" "30"
expect_num "the cursor pill is 1 px below the top of its row" "$(awk -v a="$py" -v b="$ly" 'BEGIN { print a - b }')" "1"

read -r fx fy fw fh <<< "$(bounds_of window-1 row-plain)"
expect_num "a row of a sample list is 32 px high too" "$fh" "32"

expect_eq "a name takes the text colour of the theme" "$(computed_of window-1 list-1-name color)" "#ece3dcff"
expect_eq "a name is 13 px" "$(computed_of window-1 list-1-name text_size)" "13.0"
expect_eq "a note is dim" "$(computed_of window-1 list-1-note color)" "#9a8d97ff"
expect_eq "a note is 12 px" "$(computed_of window-1 list-1-note text_size)" "12.0"
expect_eq "a readout takes the text colour, not white" "$(computed_of window-1 readout-chosen color)" "#ece3dcff"
expect_eq "a readout is 13 px" "$(computed_of window-1 readout-chosen text_size)" "13.0"

# The knob is 18 px, and its way fits the track: at 0 its left edge is the left end, at 1 its right edge is the right end.
read -r sx sy sw sh <<< "$(bounds_of window-1 slider-0)"
read -r kx ky kw kh <<< "$(bounds_of window-1 slider-0-knob)"
expect_num "the knob is 18 px wide" "$kw" "18"
expect_num "the knob is 18 px high" "$kh" "18"
read -r k0x k0y k0w k0h <<< "$(painted_of window-1 slider-0-knob)"
expect_num "a slider at 0 has its knob at the left end of the track" "$k0x" "$sx"
read -r s1x s1y s1w s1h <<< "$(bounds_of window-1 slider-1)"
read -r k1x k1y k1w k1h <<< "$(painted_of window-1 slider-1-knob)"
expect_num "a slider at 1 has its knob at the right end of the track" "$(awk -v a="$k1x" -v b="$k1w" -v c="$s1x" -v d="$s1w" 'BEGIN { print a + b - (c + d) }')" "0"

finish
