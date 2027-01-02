#!/usr/bin/env bash
# The wallpaper: one background per monitor behind the windows. Without a choice it is the plain ground and draws no picture;
# a choice for all monitors shows its picture on each of them; a choice for one monitor shows its own on that one only; the
# fit is cover or contain; a picture that is gone or broken leaves the plain ground; and a monitor that comes later gets its
# picture. At rest the background draws nothing, so its frames stand still.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/pics"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$FAKES/wallpapers/broken.png" "$TMP/pics/"
WALLPAPER="$TMP/config/wallpaper/settings.json"

# choose_config JSON: the choices of the wallpaper in the file of the test, before the shell starts.
choose_config() {
  mkdir -p "$TMP/config/wallpaper"
  printf '%s' "$1" >"$WALLPAPER"
}

# --- no choice: the plain ground on each monitor, and no picture
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
expect_in "the first monitor has its background" "$(insp tree)" "surface background-DP-1"
expect_in "the second monitor has its background" "$(insp tree)" "surface background-DP-2"
expect_node "the first background is there" background-DP-1 wallpaper-DP-1
expect_no_node "no picture without a choice" background-DP-1 wallpaper-picture
expect_no_node "no picture under it without a choice" background-DP-1 wallpaper-under
expect_eq "no picture is drawn without a choice" "$(image_of background-DP-1)" ""
stop_shell

# --- a choice for all monitors: the same picture on each, filled
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
expect_eq "the first monitor shows the chosen picture" "$(image_of background-DP-1)" "$TMP/pics/sea.png"
expect_eq "the second monitor shows the same picture" "$(image_of background-DP-2)" "$TMP/pics/sea.png"
expect_eq "the picture is ready" "$(state_of background-DP-1)" "ready"
expect_in "the picture is filled: cover" "$(insp --json tree surface=background-DP-1)" '"fit":"Cover"'
expect_num "the picture fills the monitor" "$(bounds_of background-DP-1 wallpaper-under | awk '{ print $3 }')" "1920"
expect_num "the picture is as high as the monitor" "$(bounds_of background-DP-1 wallpaper-under | awk '{ print $4 }')" "1080"
stop_shell

# --- the fit: contain shows the whole picture inside the monitor
choose_config "{\"folder\": \"$TMP/pics\", \"fit\": \"fit\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
expect_in "the picture is fitted: contain" "$(insp --json tree surface=background-DP-1)" '"fit":"Contain"'
stop_shell

# --- a choice for one monitor: it shows its own, the other the choice for all
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/sea.png\", \"picks\": [{\"output\": \"DP-2\", \"path\": \"$TMP/pics/dunes.jpg\"}]}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
expect_eq "the first monitor keeps the choice for all" "$(image_of background-DP-1)" "$TMP/pics/sea.png"
expect_eq "the second monitor shows its own choice" "$(image_of background-DP-2)" "$TMP/pics/dunes.jpg"
stop_shell

# --- a picture that is gone leaves the plain ground
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/gone.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
expect_eq "a picture that is gone is not ready" "$(state_of background-DP-1)" "failed"
expect_in "the plain ground is still there" "$(insp tree surface=background-DP-1)" "Background"
expect_eq "its opacity is 0, so the ground shows" "$(insp --json tree surface=background-DP-1 | grep -oE '"opacity":[0-9.]+' | sed -n 2p)" '"opacity":0.0'
stop_shell

# --- a broken picture leaves the plain ground too, and is told once in the log
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/broken.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
expect_eq "a broken picture is failed" "$(state_of background-DP-1)" "failed"
expect_in "the reason is in the log" "$(cat "$LOG")" "W0017"
stop_shell

# --- a monitor that comes later gets its picture: the fake plugs DP-2 in after a second
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-late.json" --fake time="$FAKES/clock.json"
expect_no_node "before the plug there is no background for the second monitor" background-DP-1 wallpaper-DP-2
expect_not_in "no second background before the plug" "$(insp tree)" "surface background-DP-2"
insp clock.advance by=1500 >/dev/null
settle
expect_in "the monitor plugged later has a background" "$(insp tree)" "surface background-DP-2"
expect_eq "the monitor plugged later shows the picture" "$(image_of background-DP-2)" "$TMP/pics/sea.png"
stop_shell

# --- a change is a fade between two pictures: the old one stays under the new one until the new one is opaque, so no frame
# is darker than both pictures; a picture that cannot be read leaves the plain ground.
# picture_count SURFACE: how many pictures the background has in its tree.
picture_count() { for i in wallpaper-under wallpaper-picture; do insp --json find surface="$1" id=$i; done | grep -o '"surface"' | wc -l; }
# ready_count SURFACE: how many pictures of the surface are ready (the effect of a sweep has a state of its own, not counted).
ready_count() { insp --json tree surface="$1" | grep -oE '"Image":\{[^}]*"state":"ready"' | wc -l; }
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
insp clock.advance by=100 >/dev/null
expect_eq "during the fade the old and the new picture are both there" "$(picture_count background-DP-1)" "2"
insp clock.advance by=600 >/dev/null
settle
expect_eq "after the fade only the new picture is there" "$(picture_count background-DP-1)" "1"
expect_eq "and it is the new one" "$(image_of background-DP-1)" "$TMP/pics/dunes.jpg"
settings_call wallpaper set "$TMP/pics/gone.png" >/dev/null 2>&1
insp clock.advance by=600 >/dev/null
settle
expect_eq "a new picture that cannot be read leaves no picture drawn" "$(ready_count background-DP-1)" "0"
stop_shell

# --- at rest the background draws nothing: its frames stand still
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
f1=$(frames_of background-DP-1)
sleep 1
settle
expect_eq "the background is at rest" "$(frames_of background-DP-1)" "$f1"
stop_shell

finish "the wallpaper draws one picture per monitor"
