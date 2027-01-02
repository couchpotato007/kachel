#!/usr/bin/env bash
# The output's slider in the sound panel by mouse: a drag sets the level in steps, and the level it holds is shown while the
# pointer is down, so a report of the service in between (here the output falls to 10 %) does not pull the knob back. The
# release sends the level it ends at, and that level shows.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-drag.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#sound-pill >/dev/null; settle
s1=$(stage_of DP-1)

read -r vx vy vw vh <<< "$(bounds_of "$s1" sound-out | sed 's/\.[0-9]*//g')"
read -r fw _ <<< "$(bounds_of "$s1" panel-frame | awk '{print int($3)}')"
sw=$(insp --json tree surface="$s1" | grep -o '"size":{"w":[0-9]*' | head -1 | grep -o '[0-9]*$')
ox=$(( sw - fw - 8 ))
cx=$(( ox + vx + vw / 2 ))
cy=$(( vy + vh / 2 ))

shows() { insp find surface="$s1" type=Text | grep -qF "text=\"$1\""; }
expect_text "the output reads its percent before a drag" "$s1" "40 %"

insp pointer surface="$s1" node=#sound-out action=down >/dev/null; settle
insp pointer surface="$s1" x="$(( cx + 33 ))" y="$cy" action=move >/dev/null; settle
expect_text "a drag shows the level it holds" "$s1" "50 %"

insp clock.advance by=61000 >/dev/null; settle
expect_text "a report of the service during a drag does not pull the readout back" "$s1" "50 %"

insp pointer surface="$s1" x="$(( cx + 33 ))" y="$cy" action=up >/dev/null; settle
expect_num "the release sends the level it ends at" "$(fake_log audio AudioVolume | tail -1 | grep -o '"volume":[0-9.]*' | cut -d: -f2)" 0.5
expect_text "after the release the level that was set shows" "$s1" "50 %"

finish "the output's slider holds the level during a drag"
