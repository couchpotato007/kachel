#!/usr/bin/env bash
# Every page of the settings window fits its width: no node of the window reaches past the right edge of the window, on any
# page, with the fakes that fill the pages (the programs of the sound server, the network, Bluetooth and the notifications).
source "$(dirname "$0")/lib.sh"

PAGES="look bar themes notifications power network bluetooth sound about wallpaper"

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

finish "every page of the settings fits its window"
