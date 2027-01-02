#!/usr/bin/env bash
# The calendar moves by months: Right and Left (and the wheel) change the month, `t` and a click on the title go back to today,
# and the grid slides in from the side of the change. The calendar opens on today's month whatever it showed last.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
s1=$(stage_of DP-1)

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
settle
expect_text "the calendar opens on January 2027" "$s1" "january 2027"

insp key surface="$s1" key=Right >/dev/null; settle
expect_text "Right shows the next month" "$s1" "february 2027"
insp key surface="$s1" key=Left >/dev/null; insp key surface="$s1" key=Left >/dev/null; settle
expect_text "Left twice shows the month before the last, across the year" "$s1" "december 2026"
expect_text "the December grid ends the year with its own weeks" "$s1" "53"
insp key surface="$s1" key=t >/dev/null; settle
expect_text "t goes back to today" "$s1" "january 2027"

read -r cx cy <<< "$(painted_of "$s1" calendar-grid | awk '{ printf "%d %d", $1 + $3 / 2, $2 + $4 / 2 }')"
insp scroll surface="$s1" x="$cx" y="$cy" dy=-48 >/dev/null; settle
expect_text "the wheel down shows the next month" "$s1" "february 2027"

insp click surface="$s1" node=#calendar-title-press >/dev/null; settle
expect_text "a click on the title goes back to today" "$s1" "january 2027"

# The grid slides in: the first week number of the grid starts beside its place, on the side of the change, and glides back
# to it. Its centre is compared, since the text of a week is narrower or wider.
centre_of_week() { read -r x _ w _ <<< "$(painted_of "$s1" calendar-week-0)"; awk -v x="$x" -v w="$w" 'BEGIN { printf "%.1f", x + w / 2 }'; }
rest=$(centre_of_week)
insp key surface="$s1" key=Right >/dev/null
expect_eq "right after a change the grid starts on the side it comes from" "$(awk -v c="$(centre_of_week)" -v r="$rest" 'BEGIN { print (c - r > 50) ? "yes" : "no" }')" "yes"
for i in 1 2 3 4 5; do insp wait >/dev/null; done
expect_eq "after the glide the grid is in its place, within a pixel of the text" "$(awk -v c="$(centre_of_week)" -v r="$rest" 'BEGIN { d = c - r; print (d < 1 && d > -1) ? "yes" : "no" }')" "yes"

# The keys that are no month are not taken: the calendar stays on the month it shows.
insp key surface="$s1" key=Up >/dev/null; settle
expect_text "Up does not change the month" "$s1" "february 2027"

# Closing and opening again gives today's month.
kachel call --socket "$SOCK" panels close >/dev/null; settle
insp click surface=bar-DP-1 node=#clock-pill >/dev/null; settle
expect_text "the calendar opens on today's month again" "$s1" "january 2027"

finish "the calendar moves by months"
