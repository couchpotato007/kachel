#!/usr/bin/env bash
# The cursor of the calendar moves by keys: by a day with the arrows and hl, by a week with jk, and Enter brings it back to
# today. It is a ring of its own, which is on today too, so it is seen on the accent of today. Each key is recorded once,
# so the glide of the cursor is read from the first and the last value of the record.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
s1=$(stage_of DP-1)

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
read -r x0 y0 _ _ <<< "$(painted_of "$s1" calendar-cursor)"
# a day is a seventh of the grid; the ring of today lies 3 px inside its cell, so it moves 3 px less off today
day=$(bounds_of "$s1" calendar-grid | awk '{ printf "%.2f", $3 / 7 }')

# press KEY: records the key, and sets DX and DY to the change of the cursor along each axis, and LX and LY to its last place.
press() {
  local rec e xs ys
  rec=$(insp --json record do=key surface="$s1" key="$1" png=false)
  e=$(course_of "$rec" calendar-cursor)
  xs=$(values_of "$e" x)
  ys=$(values_of "$e" y)
  read -r DX DY LX LY <<< "$(awk -v x="$xs" -v y="$ys" 'BEGIN {
    n = split(x, a, ","); m = split(y, b, ",")
    printf "%.2f %.2f %.2f %.2f", a[n] - a[1], b[m] - b[1], a[n], b[m] }')"
}

press l
expect_num "l moves the cursor a day to the right, less the 3 px ring of today" "$DX" "$(awk -v d="$day" 'BEGIN { printf "%.2f", d - 3 }')"
expect_num "l keeps the cursor in its row, less the 3 px ring of today" "$DY" "-3.00"

press j
expect_num "j moves the cursor a week down" "$DY" "26.00"
expect_num "j keeps the cursor in its column" "$DX" "0.00"

press Return
expect_num "Enter brings the cursor back to today, in its column" "$(awk -v a="$LX" -v b="$x0" 'BEGIN { printf "%.2f", a - b }')" "0.00"
expect_num "and to its row" "$(awk -v a="$LY" -v b="$y0" 'BEGIN { printf "%.2f", a - b }')" "0.00"

# The weekend days are dim, as in the draft; today is the ground on its accent; a weekday is the text colour.
day_color() {
  insp --json tree surface="$s1" | sed 's/{"type":/\n/g' | grep -F "\"text\":\"$1\"" | head -1 | grep -oE '"color":"[^"]*"' | head -1
}
expect_eq "Sunday the 3rd is dim" "$(day_color 3)" '"color":"#9a8d97ff"'
expect_eq "Monday the 4th is the text colour" "$(day_color 4)" '"color":"#ece3dcff"'
expect_eq "today, the 2nd, is the ground on the accent" "$(day_color 2)" '"color":"#221f26ff"'

finish "the cursor of the calendar by keys"
