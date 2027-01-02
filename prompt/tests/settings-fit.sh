#!/usr/bin/env bash
# Every page of the settings window fits its width: no node of the window reaches past the right edge of the window, on any
# page, with the fakes that fill the pages (the programs of the sound server, the network, Bluetooth and the notifications).
source "$(dirname "$0")/lib.sh"

PAGES="look bar dock themes notifications power network bluetooth sound about wallpaper"

# fit_pages RUN-NAME: opens every page of the settings in the shell that runs, and checks each one.
fit_pages() {
  local p w
  for p in $PAGES; do
    settings_call settings open "$p" >/dev/null; settle
    w=$(settings_window)
    expect_in "the window is open on $p" "$w" "window-"
    expect_eq "the page $p fits the width of the window" "$(overflow_of "$w")" ""
  done
  stop_shell
}

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json" \
  --fake dbus="$FAKES/network.json"
fit_pages networks

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json"
fit_pages bluetooth

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
fit_pages notifications

# The open list of the presets at the smallest window, in each density: every name of the list is in its popup, and none is cut.
# A popup may leave the window; the list itself must not scroll or cut a name.
density_fit() {
  local d=$1 P n
  mkdir -p "$TMP/config/kachel"
  printf '{"look": {"density": "%s"}}' "$d" > "$TMP/config/kachel/settings.json"
  settings_start
  settings_call settings open look >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window)
  insp window surface="$W" action=resize width=640 height=400 >/dev/null; settle
  expect_eq "$d: the names of all rows stand in one line, so no row is wider than the window" "$(insp --json tree surface="$W" | python3 -c '
import json, sys
xs = set()
def walk(n):
    if isinstance(n, dict):
        if str(n.get("id", "")).startswith("look.") and n["id"].endswith("-name"): xs.add(round(n["bounds"]["x"]))
        for v in n.values(): walk(v)
    elif isinstance(n, list):
        for v in n: walk(v)
walk(json.load(sys.stdin))
print(len(xs))')" "1"
  insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
  insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null; settle
  P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
  expect_eq "$d: the list of the presets opens at the smallest size" "$([ -n "$P" ] && echo yes)" "yes"
  for n in soft sharp float glass tube; do
    expect_in "$d: the list shows $n" "$(insp --json tree surface="$P")" "\"text\":\"$n\""
  done
  expect_eq "$d: no name of the list is cut" "$(insp --json tree surface="$P" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"
  stop_shell
}
for d in compact normal roomy; do density_fit "$d"; done

finish "every page of the settings fits its window"
