#!/usr/bin/env bash
# The wallpaper page of the settings: its rows say the fit, the monitor the choice is for, and the picture; under them the
# folder and the grid of the previews. The keys reach the grid from the row of the picture (Enter opens it, Escape goes back),
# and the mouse chooses a preview. `/` searches the names. A picture that is gone is named as missing; a folder with no
# pictures, or none at all, says so in words.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/pics" "$TMP/empty"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$TMP/pics/"
WALLPAPER="$TMP/config/wallpaper/settings.json"
mkdir -p "$TMP/config/wallpaper"
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/sea.png" >"$WALLPAPER"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settings_call settings open wallpaper >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
# choose MOVE: Enter opens the dropdown of the row in focus, the key MOVE (Down or Up) moves its cursor and Enter chooses.
choose() {
  insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
  local P
  P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
  insp key surface="$P" key="$1" >/dev/null; insp wait >/dev/null
  insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
}
insp key surface="$W" key=Tab >/dev/null; insp wait >/dev/null  # the rows have the keys, not the pages
expect_text "the page is the wallpaper page" "$W" "wallpaper"
expect_text "the fit row says fill" "$W" "fill"
expect_text "the scope row says all monitors" "$W" "all monitors"
expect_text "the picture row names the choice" "$W" "sea.png"
expect_node "the grid has a preview for the first picture" "$W" wallpaper-cell-0
expect_node "and one for the second" "$W" wallpaper-cell-1
expect_text "the preview names the picture" "$W" "dunes.jpg"

# The keys: Down twice goes to the row of the picture, Enter opens the grid, Right moves its cursor, Enter chooses.
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "Enter on a preview chooses it for all monitors" "$(cat "$WALLPAPER")" "\"all\": \"$TMP/pics/sea.png\""
settle
expect_eq "the picture of the first monitor is the chosen one" "$(image_of background-DP-1)" "$TMP/pics/sea.png"

# Escape goes back to the rows; Right on the picture row leaves the choice as it is.
insp key surface="$W" key=Escape >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Up >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Up >/dev/null; insp wait >/dev/null
choose Down
expect_text "Escape goes back to the rows, and the dropdown of the fit row turns it to fit" "$W" "fit"
expect_in "the fit is kept in the file" "$(cat "$WALLPAPER")" '"fit": "fit"'
choose Up
expect_text "the dropdown turns it back to fill" "$W" "fill"

# The scope: Down to the row, Right goes to the first monitor, and the picture row says what it shows for it.
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
choose Down
expect_text "the dropdown of the monitors turns the scope to the first monitor" "$W" "DP-1"

# A search: Enter on the picture row, then `/`, the text, and Enter chooses the first match for the scope (DP-1).
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=slash >/dev/null; insp wait >/dev/null
insp type surface="$W" text=dune >/dev/null; insp wait >/dev/null
expect_node "the search field is open" "$W" wallpaper-search
expect_no_node "the search hides the other picture" "$W" wallpaper-cell-1
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "the search chooses for the scope" "$(cat "$WALLPAPER")" "\"output\":\"DP-1\""
expect_in "the choice for the first monitor is the dunes picture" "$(cat "$WALLPAPER")" "dunes.jpg"
insp key surface="$W" key=Escape >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Escape >/dev/null; insp wait >/dev/null

# A picture that is gone is named as missing, and the monitor shows the plain ground.
settings_call wallpaper set-monitor DP-1 "$TMP/pics/gone.png" >/dev/null 2>&1
settle
expect_text "the page names the picture that is gone" "$W" "missing: gone.png"

# A folder with no pictures, and a folder that is not there, are said in words.
printf '{"folder": "%s", "all": ""}' "$TMP/empty" >"$WALLPAPER"
settle
expect_text "an empty folder says so" "$W" "no pictures"
printf '{"folder": "%s", "all": ""}' "$TMP/nope" >"$WALLPAPER"
settle
expect_text "a folder that is not there says so" "$W" "no folder"

# The mouse chooses a preview too.
printf '{"folder": "%s", "all": ""}' "$TMP/pics" >"$WALLPAPER"
settle
insp click surface="$W" node=#wallpaper-cell-1 >/dev/null; insp wait >/dev/null
expect_in "a click on a preview chooses it" "$(cat "$WALLPAPER")" "sea.png"

stop_shell
finish "the wallpaper page chooses by keys and by mouse"
