#!/usr/bin/env bash
# The colours from the wallpaper come from the focused monitor's choice at the moment of the change (or the choice for all
# monitors): a change on a monitor that does not have the focus leaves the colours as they are, and a change on the focused
# monitor makes them from its picture. The focus is read from niri (the monitor of the focused workspace).
source "$(dirname "$0")/lib.sh"

export XDG_STATE_HOME="$TMP/state"
mkdir -p "$TMP/pics" "$TMP/config/wallpaper" "$TMP/config/kachel"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$TMP/pics/"
WALLPAPER="$TMP/config/wallpaper/settings.json"
# niri_focus OUTPUT: the fake niri of the test, with the focused workspace on OUTPUT (the fake of two monitors is made from the
# fake of the repository).
niri_focus() {
  python3 -I - "$FAKES/niri-two.json" "$TMP/niri-$1.json" "$1" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
for w in d["workspaces"]:
    w["is_focused"] = w["output"] == sys.argv[3] and w["is_active"]
json.dump(d, open(sys.argv[2], "w"))
PY
  echo "$TMP/niri-$1.json"
}
accent_now() { value_of theme colors | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["accent"])'; }
settle_colours() { local i; for i in 1 2 3 4 5 6 7 8 9 10; do insp wait >/dev/null; sleep 0.1; done; }

# --- focus on DP-1: the choice of DP-2 (not focused) leaves the colours of the focused picture; the choice of DP-1 takes its own
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/sea.png" >"$WALLPAPER"
start_shell "$ROOT" --fake niri="$(niri_focus DP-1)" --fake time="$FAKES/clock.json"
settle_colours
settings_call theme set wallpaper >/dev/null 2>&1
settle_colours
sea_accent=$(accent_now)
settings_call wallpaper set-monitor DP-2 "$TMP/pics/dunes.jpg" >/dev/null 2>&1
settle_colours
expect_eq "a change on the monitor without the focus keeps the colours of the focused one" "$(accent_now)" "$sea_accent"
expect_eq "and its picture is the one chosen" "$(image_of background-DP-2)" "$TMP/pics/dunes.jpg"
settings_call wallpaper set-monitor DP-1 "$TMP/pics/dunes.jpg" >/dev/null 2>&1
settle_colours
dunes_accent=$(accent_now)
expect_eq "a change on the focused monitor makes the colours from its picture" "$([ "$dunes_accent" != "$sea_accent" ] && echo yes || echo no)" "yes"
stop_shell

# --- focus on DP-2: its own choice is the colour source; a change on DP-2 makes them from the new picture
printf '{"folder": "%s", "all": "%s", "picks": [{"output": "DP-1", "path": "%s"}]}' "$TMP/pics" "$TMP/pics/sea.png" "$TMP/pics/sea.png" >"$WALLPAPER"
start_shell "$ROOT" --fake niri="$(niri_focus DP-2)" --fake time="$FAKES/clock.json"
settle_colours
settings_call theme set wallpaper >/dev/null 2>&1
settle_colours
expect_eq "focus on DP-2 without its own choice: the colours of the choice for all (sea)" "$(accent_now)" "$sea_accent"
settings_call wallpaper set-monitor DP-2 "$TMP/pics/dunes.jpg" >/dev/null 2>&1
settle_colours
expect_eq "a change on the focused DP-2 makes the colours from its picture (dunes)" "$(accent_now)" "$dunes_accent"
stop_shell

finish "the colours of the wallpaper come from the focused monitor's choice at the moment of the change"
