#!/usr/bin/env bash
# The look page lines up: the right edges of a switch, of the value of a choice (its chevron) and of the words of a level are
# one line, at the right edge of the row less its padding; the labels, the headings of the sections and the title start at
# one x, which is the row's padding, the dot of a changed setting and the gap further in.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
settle

right_of() { read -r x y w h <<< "$(bounds_of "$W" "$1")"; awk -v x="$x" -v w="$w" 'BEGIN { printf "%.1f", x + w }'; }
left_of() { read -r x y w h <<< "$(bounds_of "$W" "$1")"; awk -v x="$x" 'BEGIN { printf "%.1f", x }'; }

row_right=$(right_of settings-rows-2)
pad=$(awk -v r="$row_right" 'BEGIN { printf "%.1f", r }')
expect_num "the corners row ends one padding (14 px) inside its right edge" \
  "$(awk -v r="$row_right" 'BEGIN { printf "%.1f", r - 14 }')" "$(right_of look.corners-level-words)"
expect_num "the switch of CRT ends on the same line" "$(awk -v r="$row_right" 'BEGIN { printf "%.1f", r - 14 }')" "$(right_of look.crt-switch)"
expect_num "the value of the choice (its chevron) ends on the same line" "$(awk -v r="$row_right" 'BEGIN { printf "%.1f", r - 14 }')" "$(right_of look.floating-choice)"
expect_num "the words of the level of the font size end on the same line" "$(awk -v r="$row_right" 'BEGIN { printf "%.1f", r - 14 }')" "$(right_of look.font_size-level-words)"

label_x=$(left_of look.corners-name)
expect_num "the title starts at the x of the labels" "$label_x" "$(left_of settings-title)"
expect_num "the heading of the section starts at the x of the labels" "$label_x" "$(left_of settings-rows-heading-1)"

# The whole look page fits the default window without a scroll: the sample row at its foot ends inside the page.
page_bottom=$(bounds_of "$W" settings-page | awk '{ print $2 + $4 }')
sample_bottom=$(bounds_of "$W" sample-row | awk '{ print $2 + $4 }')
expect_eq "the sample of the look page ends inside the page at the default size" \
  "$(awk -v s="$sample_bottom" -v p="$page_bottom" 'BEGIN { print (s != "" && s <= p) ? "yes" : "no" }')" "yes"

finish "the look page lines its controls and labels up"
