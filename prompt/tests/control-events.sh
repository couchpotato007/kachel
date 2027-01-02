#!/usr/bin/env bash
# The levels and the profile follow the services when another program changes them: the output's volume, the display's
# brightness and the profile of power show the new value, without a press.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus-events.json" \
  --fake audio="$FAKES/control-audio.json" --fake brightness="$FAKES/brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

shows() { insp find surface="$s1" type=Text | grep -qF "text=\"$1\""; }
wait_until shows "volume 80 %"
expect_text "the volume follows a change of another program" "$s1" "volume 80 %"
wait_until shows "brightness 70 %"
expect_text "the brightness follows a change of another program" "$s1" "brightness 70 %"
wait_until shows "profile performance"
expect_text "the profile follows a change of another program" "$s1" "profile performance"

finish "the control center follows the services"
