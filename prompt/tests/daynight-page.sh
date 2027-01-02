#!/usr/bin/env bash
# The page of the day and night: the night light and light and dark are chosen in their lists by mouse and by keyboard, the
# warmth is a level, the fixed times show under their choice, and the page is the "more" of the night light's tile. Without the
# night light's protocol its section is left out.
source "$(dirname "$0")/lib.sh"
day_file() { cat "$TMP/config/daynight/settings.json" 2>/dev/null; }

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/day-summer.json" --fake nightlight="$FAKES/day-nightlight.json"
settings_call settings open day >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_text "the page is titled day and night" "$W" "day and night"
expect_text "the night light section is there" "$W" "night light"
expect_text "the light and dark section is there" "$W" "light and dark"
expect_text "the warmth is 4000 K" "$W" "4000 K"

# By mouse: the night light's list chooses "fixed times", and its two fixed times show under it.
insp click surface="$W" node=#settings-rows-1 >/dev/null; insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
expect_node "the list of the night light opens" "$P" day.night-choice-list-list-rows-3
insp click surface="$P" node=#day.night-choice-list-list-rows-3 >/dev/null; settle
expect_in "the choice is fixed times" "$(day_file)" '"night": "Times"'
expect_node "the from time shows" "$W" day.night-from-choice
expect_node "the to time shows" "$W" day.night-to-choice
expect_text "the from time is 22:00" "$W" "22:00"

# By keyboard: the warmth is a level; Right moves it by 100 K.
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
for _ in 1 2; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=Right >/dev/null; settle
expect_in "Right on the warmth makes it 4100" "$(day_file)" '"kelvin": 4100'
expect_text "the level shows 4100 K" "$W" "4100 K"

# The light and dark list chooses the sun; without a place, the row says why.
insp key surface="$W" key=Escape >/dev/null; insp wait >/dev/null
insp click surface="$W" node=#settings-rows-5 >/dev/null; insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp click surface="$P" node=#day.shade-choice-list-list-rows-2 >/dev/null; settle
expect_in "the light and dark choice is the sun" "$(day_file)" '"shade": "WithSun"'
expect_text "with no place the sun says so" "$W" "needs a place"
expect_node "the place is missing" "$W" day-place

# The "more" of the night light's tile opens this page (and does not switch the light).
settings_call settings close >/dev/null 2>&1; insp wait >/dev/null
insp click surface=bar-DP-1 node=#control-pill >/dev/null; insp wait >/dev/null
s1=$(stage_of DP-1)
insp click surface="$s1" node=#tile-night-light-more >/dev/null; settle
expect_in "the more of the night light's tile opens the day page" "$(insp --json state.get path=settings)" '"page":"day"'

finish "the day and night page by mouse and keyboard"
