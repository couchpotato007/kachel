#!/usr/bin/env bash
# The change of the wallpaper is a transition: the new picture comes up over the old one, 400 ms, as a fade or as a sweep from
# the middle of the monitor, or at once (`none`). `less` and `none` motion have no transition at all. A picture is decoded
# before it starts, so a frame with no picture is never drawn.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/pics"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$TMP/pics/"
WALLPAPER="$TMP/config/wallpaper/settings.json"
# choose_config JSON [MOTION]: the choices of the wallpaper (and the motion of the look) in the files of the test.
choose_config() {
  mkdir -p "$TMP/config/wallpaper" "$TMP/config/kachel"
  printf '%s' "$1" >"$WALLPAPER"
  printf '{"motion": "%s"}' "${2:-full}" >"$TMP/config/kachel/settings.json"
}
# picture_count SURFACE: how many pictures the background has in its tree (the old one under, the new one over it).
picture_count() { for i in wallpaper-under wallpaper-picture; do insp --json find surface="$1" id=$i; done | grep -o '"surface"' | wc -l; }
# transition_of SURFACE: the transition that the new picture carries, as its prop (a fade, a sweep; "" when there is none).
transition_of() { insp --json tree surface="$1" | grep -oE '"transition":"[a-z]+"' | head -1 | cut -d'"' -f4; }

# --- a fade is the default: the new picture comes up over the old one for 400 ms
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
insp clock.advance by=100 >/dev/null
expect_eq "the fade keeps the old picture under the new one" "$(picture_count background-DP-1)" "2"
expect_eq "the fade is named fade" "$(transition_of background-DP-1)" "fade"
insp clock.advance by=700 >/dev/null
settle
expect_eq "after the fade only the new picture is there" "$(picture_count background-DP-1)" "1"
stop_shell

# --- a sweep: the new picture is shown from the middle of the monitor out to the edges, over the same 400 ms
choose_config "{\"folder\": \"$TMP/pics\", \"transition\": \"sweep\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
insp clock.advance by=100 >/dev/null
expect_eq "the sweep keeps the old picture under the new one" "$(picture_count background-DP-1)" "2"
expect_eq "the sweep is named sweep" "$(transition_of background-DP-1)" "sweep"
insp clock.advance by=700 >/dev/null
settle
expect_eq "after the sweep only the new picture is there" "$(picture_count background-DP-1)" "1"
expect_eq "and it is the new one" "$(image_of background-DP-1)" "$TMP/pics/dunes.jpg"
stop_shell

# --- none: the new picture replaces the old one at once, with no frame in between
choose_config "{\"folder\": \"$TMP/pics\", \"transition\": \"none\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
insp wait >/dev/null
expect_eq "none shows the new picture at once: no old one is left under it" "$(picture_count background-DP-1)" "1"
expect_eq "and it is the new one at once" "$(image_of background-DP-1)" "$TMP/pics/dunes.jpg"
stop_shell

# --- less motion has no transition: the fade of the choice is not run
choose_config "{\"folder\": \"$TMP/pics\", \"all\": \"$TMP/pics/sea.png\"}" less
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
insp wait >/dev/null
expect_eq "less motion shows the new picture at once: no old one is left under it" "$(picture_count background-DP-1)" "1"
settle
stop_shell

# --- a picture that is gone or broken: the change is made, the plain ground shows, and no picture is half drawn
choose_config "{\"folder\": \"$TMP/pics\", \"transition\": \"sweep\", \"all\": \"$TMP/pics/sea.png\"}"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call wallpaper set "$TMP/pics/gone.png" >/dev/null 2>&1
insp clock.advance by=700 >/dev/null
settle
expect_eq "a picture that is gone draws no picture" "$(state_of background-DP-1)" "failed"
stop_shell

# --- the page: the transition row (after the picture row) is chosen by the keys: Enter opens its dropdown at the choice in use
# (sweep, from the block before), Down moves to none, and Enter chooses it.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settings_call settings open wallpaper >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Tab >/dev/null; insp wait >/dev/null
for _ in 1 2 3; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
expect_text "the transition row is there" "$W" "transition"
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "the dropdown chooses none in the file" "$(cat "$WALLPAPER")" '"transition": "none"'
stop_shell

finish "the wallpaper changes with a transition, and less motion and none change at once"
