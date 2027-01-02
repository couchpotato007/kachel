#!/usr/bin/env bash
# The sliders of the control center by mouse: a press on a track moves the focus to its slider, a drag sets the level in
# steps and holds the level it shows while the pointer is down, so a report of the service in between does not pull the
# knob back; after the release the service's value shows. The wheel moves a slider by one step.
source "$(dirname "$0")/lib.sh"

FAKE_AUDIO_LATE="$FAKES/control-audio-late.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus.json" \
  --fake audio="$FAKE_AUDIO_LATE" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

read -r vx vy vw vh <<< "$(bounds_of "$s1" control-volume | sed 's/\.[0-9]*//g')"
read -r fw _ <<< "$(bounds_of "$s1" panel-frame | awk '{print int($3)}')"
# The pointer's moves count from the surface, the tree from the panel: the panel sits 8 px from the right edge of the
# 1920 px surface, so its tree x plus this offset is the x of the pointer.
sw=$(insp --json tree surface="$s1" | grep -o '"size":{"w":[0-9]*' | head -1 | grep -o '[0-9]*$')
ox=$(( sw - fw - 8 ))
cx=$(( ox + vx + vw / 2 ))
cy=$(( vy + vh / 2 ))

insp click surface="$s1" node=#control-volume >/dev/null; settle
expect_in "a press on the track moves the focus to its slider" "$(insp --json state.get path=control)" '"focus":6'
expect_eq "a press without a drag sends no volume" "$(fake_log audio AudioVolume | grep -c AudioVolume)" "0"

# The volume that the last call to the audio service set.
last_volume() { fake_log audio AudioVolume | tail -1 | grep -o '"volume":[0-9.]*' | cut -d: -f2; }

# The drag is relative: the level it holds is the level the press starts from plus the way of the pointer. The first drag
# starts at 40 % and ends at 70 %; the second starts there and holds 90 % while the service reports 80 %.
insp pointer surface="$s1" node=#control-volume action=down >/dev/null
insp pointer surface="$s1" x="$(( cx + 31 ))" y="$cy" action=move >/dev/null
expect_text "a drag shows the level it holds" "$s1" "volume 50 %"
insp pointer surface="$s1" x="$(( cx + 62 ))" y="$cy" action=move >/dev/null
insp pointer surface="$s1" x="$(( cx + 93 ))" y="$cy" action=move >/dev/null
expect_text "a drag in several steps shows the level under the pointer" "$s1" "volume 70 %"
insp pointer surface="$s1" x="$(( cx + 93 ))" y="$cy" action=up >/dev/null; settle
expect_num "the drag sends the level it ends at" "$(last_volume)" 0.7

insp pointer surface="$s1" node=#control-volume action=down >/dev/null
insp pointer surface="$s1" x="$(( cx + 62 ))" y="$cy" action=move >/dev/null
insp clock.advance by=3000 >/dev/null; settle
expect_text "a report of the service during a drag does not pull the level back" "$s1" "volume 90 %"
insp pointer surface="$s1" x="$(( cx + 62 ))" y="$cy" action=up >/dev/null; settle
expect_text "after the release the service's value shows" "$s1" "volume 90 %"

insp scroll surface="$s1" x="$cx" y="$cy" dy=-48 >/dev/null; settle
expect_num "the wheel moves the slider by one step" "$(last_volume)" 0.95

finish "the sliders of the control center by mouse"
