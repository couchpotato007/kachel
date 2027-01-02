#!/bin/bash
# The cursor of the calendar moves by keys: by a day with the arrows and hl, by a week with jk, and Enter brings it back to
# today. It is a ring of its own, which is on today too, so it is seen on the accent of today. Each key is recorded once,
# so the glide of the cursor is read from the first and the last value of the record.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
s1=$(stage_of DP-1)

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
read -r x0 y0 day _ <<< "$(painted_of "$s1" calendar-cursor)"
expect_in "the cursor is the width of a day, and a day is a cell of the grid" "$day" "."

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
expect_num "l moves the cursor a day to the right, by the width of a day" "$DX" "$day"
expect_num "l keeps the cursor in its row" "$DY" "0.00"

press j
expect_num "j moves the cursor a week down" "$DY" "26.00"
expect_num "j keeps the cursor in its column" "$DX" "0.00"

press Return
expect_num "Enter brings the cursor back to today, in its column" "$(awk -v a="$LX" -v b="$x0" 'BEGIN { printf "%.2f", a - b }')" "0.00"
expect_num "and to its row" "$(awk -v a="$LY" -v b="$y0" 'BEGIN { printf "%.2f", a - b }')" "0.00"

finish "the cursor of the calendar by keys"
