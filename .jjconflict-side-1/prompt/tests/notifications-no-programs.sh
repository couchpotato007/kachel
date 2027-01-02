#!/usr/bin/env bash
# The rules page of the notifications, before any program has sent one: a dim line says there are no programs yet, and it
# stands above the explanation of the modes.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/no-services.json"
settings_call settings open notifications >/dev/null; settle
w=$(settings_window)

expect_text "the page says there are no programs yet" "$w" "no programs yet"
above=$(bounds_of "$w" notifications-none | awk '{print $2}')
modes=$(bounds_of "$w" notifications-modes | awk '{print $2}')
expect_eq "the line stands above the explanation of the modes" \
  "$(awk -v a="$above" -v b="$modes" 'BEGIN { print (a != "" && b != "" && a < b) ? "yes" : "no" }')" "yes"

finish "the notifications page with no programs yet"
