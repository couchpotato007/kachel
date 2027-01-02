#!/usr/bin/env bash
# The calls of the wallpaper: `wallpaper set PATH` chooses a picture for the scope (all monitors), a path that is no picture is
# refused in words, and `wallpaper next` goes on to the next picture of the folder, round. A choice is kept over a restart.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/pics" "$TMP/empty"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$FAKES/wallpapers/notes.txt" "$TMP/pics/"
WALLPAPER="$TMP/config/wallpaper/settings.json"
mkdir -p "$TMP/config/wallpaper"
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/sea.png" >"$WALLPAPER"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle_colours
expect_eq "the choice in the file shows at the start" "$(image_of background-DP-1)" "$TMP/pics/sea.png"

settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
expect_status "set answers with success" "$?" "0"
settle_colours
expect_eq "set shows the picture on the first monitor" "$(image_of background-DP-1)" "$TMP/pics/dunes.jpg"
expect_eq "set shows the picture on the second monitor" "$(image_of background-DP-2)" "$TMP/pics/dunes.jpg"
expect_in "set is written to the file" "$(cat "$WALLPAPER")" "\"all\": \"$TMP/pics/dunes.jpg\""

err=$(settings_call wallpaper set "$TMP/pics/notes.txt" 2>&1)
expect_status "a file that is no picture is an error" "$?" "1"
expect_in "the error says it is no picture" "$err" "not a picture"
expect_in "the choice stays after the error" "$(cat "$WALLPAPER")" "\"all\": \"$TMP/pics/dunes.jpg\""

settings_call wallpaper next >/dev/null 2>&1
settle_colours
expect_eq "next goes on to the next picture of the folder" "$(image_of background-DP-1)" "$TMP/pics/sea.png"
settings_call wallpaper next >/dev/null 2>&1
settle_colours
expect_eq "next goes round to the first picture" "$(image_of background-DP-1)" "$TMP/pics/dunes.jpg"
stop_shell

# The choice is kept over a restart: the new run shows the same picture at once.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle_colours
expect_eq "the choice is kept over a restart" "$(image_of background-DP-2)" "$TMP/pics/dunes.jpg"
stop_shell

# An empty folder has nothing to go to next.
printf '{"folder": "%s", "all": ""}' "$TMP/empty" >"$WALLPAPER"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
err=$(settings_call wallpaper next 2>&1)
expect_status "next with no pictures is an error" "$?" "1"
expect_in "the error says there are no pictures" "$err" "no pictures"
stop_shell

# The calls act on all monitors, whatever the page shows: the scope of the page does not change them. set-monitor names one.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/sea.png" >"$WALLPAPER"
settings_call settings open wallpaper >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window); insp key surface="$W" key=Tab >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
settle_colours
insp clock.advance by=700 >/dev/null  # the change fades in after its colours
settle
expect_eq "set acts on all monitors, though the page shows the first one" "$(image_of background-DP-2)" "$TMP/pics/dunes.jpg"
expect_not_in "set leaves no choice for the monitor the page shows" "$(cat "$WALLPAPER")" "DP-1"
settings_call wallpaper set-monitor DP-2 "$TMP/pics/sea.png" >/dev/null 2>&1
expect_status "set-monitor answers with success" "$?" "0"
settle_colours
insp clock.advance by=700 >/dev/null  # the change fades in after its colours
settle
expect_eq "set-monitor shows the picture on its monitor" "$(image_of background-DP-2)" "$TMP/pics/sea.png"
expect_eq "and not on the other one" "$(image_of background-DP-1)" "$TMP/pics/dunes.jpg"
stop_shell

finish "the calls choose and go on through the pictures"
