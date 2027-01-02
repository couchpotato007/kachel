#!/usr/bin/env bash
# The levels of the control center by mouse: a press on the sign of the volume mutes it and unmutes it, and a press on a
# profile chooses it. The readouts say what the services report.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

expect_text "the volume reads its level" "$s1" "volume 40 %"
expect_text "the brightness reads its level" "$s1" "brightness 40 %"
expect_text "the profile reads the chosen one" "$s1" "profile balanced"

insp click surface="$s1" node=#volume-sign >/dev/null; settle
expect_in "a press on the sign mutes the output" "$(fake_log audio)" '"AudioMute":{"id":40,"muted":true}'
expect_text "a muted volume says so" "$s1" "volume muted"
insp click surface="$s1" node=#volume-sign >/dev/null; settle
expect_in "a second press unmutes it" "$(fake_log audio)" '"AudioMute":{"id":40,"muted":false}'
expect_text "the unmuted volume shows its level again" "$s1" "volume 40 %"

insp click surface="$s1" node=#profile-power-saver >/dev/null; settle
expect_in "a press on a profile chooses it" "$(fake_log dbus ActiveProfile)" '"Str":"power-saver"'
expect_text "the profile line keeps the profile the service reports until it changes" "$s1" "profile balanced"

finish "the levels of the control center by mouse"
