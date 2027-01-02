#!/usr/bin/env bash
# The texts of the settings window are not cut: a text that is wider than its place shows an ellipsis, and none does in any
# preset, at the default size and at the smallest size of the window. The value texts stay whole.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

cut_count() { insp --json tree surface="$W" | grep -o '"ellipsis":true' | wc -l; }
expect_eq "the default look cuts no text" "$(cut_count)" "0"

# At the default size the page fills the width beside the pages, its rows reach the gutter of the scroll bar (which
# stands outside the cursor), and it reaches the foot of the window (the window is 640 px tall, the page ends 24 px above it).
page=$(bounds_of "$W" settings-page)
rows=$(bounds_of "$W" settings-rows)
expect_num "the rows end one gutter (12 px) before the right edge of the page" \
  "$(awk -v p="$page" -v r="$rows" 'BEGIN { split(p, a, " "); split(r, b, " "); printf "%.2f", a[1] + a[3] - 12 - (b[1] + b[3]) }' )" "0.00"
expect_in "the page reaches the foot of the window" \
  "$(awk -v p="$page" 'BEGIN { split(p, a, " "); print (a[2] + a[4] >= 600 && a[2] + a[4] <= 640 ? "yes" : "no") }')" "yes"

# Every page in turn: the page of the look has the most rows, so the others are checked as well.
for page in themes wallpaper bar dock network bluetooth sound power day notifications about look; do
  settings_call settings open "$page" >/dev/null 2>&1; insp wait >/dev/null
  expect_eq "the $page page cuts no text" "$(cut_count)" "0"
done

# The smallest window: its minimum size is 640 by 400.
insp window surface="$W" action=resize width=640 height=400 >/dev/null; insp wait >/dev/null
expect_eq "the smallest window cuts no text" "$(cut_count)" "0"

page_inside() { awk -v p="$(bounds_of "$W" settings-page)" -v h="$1" 'BEGIN { split(p, a, " "); print (a[4] > 0 && a[2] + a[4] <= h ? "yes" : "no") }'; }
expect_eq "the page stays inside the smallest window" "$(page_inside 400)" "yes"
small=$(bounds_of "$W" settings-page | cut -d' ' -f4)

# A tall window: the page takes the height that is left.
insp window surface="$W" action=resize width=720 height=700 >/dev/null; insp wait >/dev/null
expect_eq "the page is inside the tall window" "$(page_inside 700)" "yes"
tall=$(bounds_of "$W" settings-page | cut -d' ' -f4)
expect_num "the page is as much taller as the window" "$(awk -v a="$tall" -v b="$small" 'BEGIN { printf "%.2f", a - b }')" "300.00"

finish "the texts of the settings window are not cut"
