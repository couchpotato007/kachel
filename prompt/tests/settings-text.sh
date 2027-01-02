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
# stands outside the cursor), and the status line lies at the foot of the window, under the page.
page=$(bounds_of "$W" settings-page)
rows=$(bounds_of "$W" settings-rows)
status=$(bounds_of "$W" status)
expect_num "the rows end one gutter (12 px) before the right edge of the page" \
  "$(awk -v p="$page" -v r="$rows" 'BEGIN { split(p, a, " "); split(r, b, " "); printf "%.2f", a[1] + a[3] - 12 - (b[1] + b[3]) }' )" "0.00"
expect_in "the status line lies under the page" \
  "$(awk -v p="$page" -v s="$status" 'BEGIN { split(p, a, " "); split(s, b, " "); print (b[2] >= a[2] + a[4] ? "yes" : "no") }')" "yes"
expect_in "the status line is at the foot of the window" \
  "$(awk -v s="$status" 'BEGIN { split(s, b, " "); print (b[2] + b[4] >= 440 ? "yes" : "no") }')" "yes"

# The presets in turn: Enter on the preset row (the fifth row) steps to the next one.
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
for _ in 1 2 3 4; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
for preset in sharp float glass soft; do
  insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
  expect_eq "the $preset preset cuts no text" "$(cut_count)" "0"
done

# The smallest window: its minimum size is 560 by 340.
insp window surface="$W" action=resize width=560 height=340 >/dev/null; insp wait >/dev/null
expect_eq "the smallest window cuts no text" "$(cut_count)" "0"

foot_inside() { awk -v s="$(bounds_of "$W" status)" -v h="$1" 'BEGIN { split(s, b, " "); print (b[2] + b[4] <= h && b[4] >= 14 ? "yes" : "no") }'; }
expect_eq "the status line stays whole inside the smallest window" "$(foot_inside 340)" "yes"
small=$(bounds_of "$W" settings-page | cut -d' ' -f4)

# A tall window: the page takes the height that is left.
insp window surface="$W" action=resize width=720 height=700 >/dev/null; insp wait >/dev/null
expect_eq "the status line is inside the tall window" "$(foot_inside 700)" "yes"
tall=$(bounds_of "$W" settings-page | cut -d' ' -f4)
expect_num "the page is as much taller as the window" "$(awk -v a="$tall" -v b="$small" 'BEGIN { printf "%.2f", a - b }')" "360.00"

finish "the texts of the settings window are not cut"
