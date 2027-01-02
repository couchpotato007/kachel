#!/usr/bin/env bash
# The dropdown of a choice in the settings, by the keyboard and the mouse: Enter or a click opens the list with the entry in use,
# Up and Down move its cursor, Enter chooses and closes, Escape and a press outside close it and nothing else; Left and Right do
# nothing on a closed choice; a list of more than eight entries is filtered by typing. The list is a popup of its own, so its
# keys and its text are those of its `popup-N` surface: the keys of the window do not reach it.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

key() { insp key surface="$W" key="$1" >/dev/null; insp wait >/dev/null; }
# popup: the popup surface of the open list, or empty when no list is open.
popup() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }
# pkey KEY: a key to the open list.
pkey() { insp key surface="$P" key="$1" >/dev/null; insp wait >/dev/null; }

# The preset is the first setting of the page: Enter goes into the page, Enter again opens its list.
key Return
key Return
P=$(popup)
expect_in "Enter opens the list of the presets, with the note of each" "$(insp --json tree surface="$P")" '"text":"square, compact"'

# Up and Down move the cursor; Enter chooses the entry under it and closes the list.
pkey Down
pkey Return
expect_eq "Enter chooses and closes the list" "$(popup)" ""
expect_text "the chosen preset is the value of the row" "$W" "sharp"
expect_text "and its look is set: the corners are 0 px" "$W" "0 px"

# Escape closes the list and nothing else: the window and its page stay.
key Return
P=$(popup)
expect_eq "the list opens again" "$([ -n "$P" ] && echo yes)" "yes"
pkey Escape
expect_eq "Escape closes the list" "$(popup)" ""
expect_node "and the window stays on its page" "$W" settings-title
expect_text "the page is still the look" "$W" "transparency"

# A press outside the list closes it and is consumed: the page under the press gets nothing.
key Return
P=$(popup)
insp click surface="$W" node=#settings-title >/dev/null
insp wait >/dev/null
expect_eq "a press outside closes the list" "$(popup)" ""
expect_text "and the press did not change the preset" "$W" "sharp"

# Left and Right on a closed choice do nothing.
key Right
key Left
expect_eq "Left and Right do not open the list" "$(popup)" ""
expect_text "and they do not change the choice" "$W" "sharp"

# A click on the value opens the list as well.
insp click surface="$W" node=#look.preset-choice >/dev/null
insp wait >/dev/null
P=$(popup)
expect_eq "a click on the value opens the list" "$([ -n "$P" ] && echo yes)" "yes"
pkey Escape
expect_eq "and Escape closes it" "$(popup)" ""

# More than eight entries: the list has a field at its top, which filters them by typing at once.
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-nine.json" --fake time="$FAKES/clock.json"
settings_call settings open wallpaper >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
key Return
key Down
key Return
P=$(popup)
expect_in "the monitors of nine screens open a list with a field to filter it" "$(insp --json find surface="$P" id=wallpaper.scope-choice-list-filter)" '"id":"wallpaper.scope-choice-list-filter"'
insp click surface="$P" node=#wallpaper.scope-choice-list-filter >/dev/null
insp wait >/dev/null
insp type surface="$P" text="DP-8" >/dev/null 2>&1
insp wait >/dev/null
P=$(popup)
expect_in "the filter leaves the one monitor that matches" "$(insp --json tree surface="$P")" '"text":"DP-8"'
insp key surface="$P" key=Tab >/dev/null
insp wait >/dev/null
pkey Return
expect_eq "Enter chooses the one that the filter leaves, and closes the list" "$(popup)" ""
expect_text "the monitors show that one" "$W" "DP-8"

# Home and End belong to the text of the filter while it has the keys; after Tab they are the list's: End moves the cursor to the last entry and Home back to the first (all monitors).
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-nine.json" --fake time="$FAKES/clock.json"
settings_call settings open wallpaper >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
key Return; key Down; key Return
P=$(popup)
insp key surface="$P" key=Tab >/dev/null; insp key surface="$P" key=End >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_text "End and Enter choose the last monitor" "$W" "DP-9"
for _ in 1 2 3 4 5; do sleep 0.2; insp wait >/dev/null; done
key Return; key Down; key Return
P=$(popup)
insp key surface="$P" key=Tab >/dev/null; insp key surface="$P" key=End >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Home >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_text "Home goes back to the first entry, all monitors" "$W" "all monitors"
# the list closes with an exit that the inspector only runs while it is asked to wait: a key sent during it does nothing
for _ in 1 2 3 4 5; do sleep 0.2; insp wait >/dev/null; done

# popups: the open lists, once a list that is closing has left the tree (its exit runs while the inspector waits).
popups() { for _ in 1 2 3 4 5; do sleep 0.2; insp wait >/dev/null; done; insp --json tree | grep -oE '"popup-[0-9]+"' | sort -u | wc -l | tr -d ' '; }

# open_monitors ROOT-FAKE: a fresh shell on the wallpaper page, with the list of the monitors open (Enter, Down, Enter).
open_monitors() {
  stop_shell 2>/dev/null
  start_shell "$ROOT" --fake niri="$1" --fake time="$FAKES/clock.json"
  settings_call settings open wallpaper >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window)
  key Return; key Down; key Return
}

# Only one list is open: a press on the page closes it, and no second list opens.
open_monitors "$FAKES/niri-nine.json"
expect_eq "one list is open" "$(popups)" "1"
insp click surface="$W" node=#settings-title >/dev/null; insp wait >/dev/null
expect_eq "a press on the page closes it, and no second list opens" "$(popups)" "0"

# A click on another page closes the list.
open_monitors "$FAKES/niri-nine.json"
expect_eq "a list is open before the page changes" "$(popups)" "1"
insp click surface="$W" node=#settings-pages-1 >/dev/null; insp wait >/dev/null
expect_eq "a click on another page closes the list" "$(popups)" "0"

# Closing the window closes the list.
open_monitors "$FAKES/niri-nine.json"
expect_eq "a list is open before the window closes" "$(popups)" "1"
settings_call settings close >/dev/null 2>&1; insp wait >/dev/null
expect_eq "closing the window closes the list" "$(popups)" "0"

# A long name: the list cuts it with an ellipsis and keeps the other names whole.
LONG="DP-9-a-very-long-output-name-that-cannot-fit-the-list-of-monitors-at-all"
sed "s/DP-9/$LONG/g" "$FAKES/niri-nine.json" > "$TMP/niri-long.json"
open_monitors "$TMP/niri-long.json"
P=$(popup)
expect_eq "the long name is cut with an ellipsis" "$(insp --json tree surface="$P" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "1"
expect_in "the other names stay whole" "$(insp --json tree surface="$P")" '"text":"all monitors"'
stop_shell

finish "the dropdown of a choice in the settings"
