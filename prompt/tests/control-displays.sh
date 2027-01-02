#!/usr/bin/env bash
# The brightness of several displays: each display has a slider, and three at most. The panel grows by the sliders that are
# there: with a volume and three sliders of brightness it is 505 px high, 529 with the title band (three rows of tiles, the bluetooth tile is the fifth; four sliders, the profiles and
# the keys). A flight mode that waits for its switches is still a tile with a state line.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-displays.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

expect_node "the first display has a slider" "$s1" "control-brightness-panel_a"
expect_node "the third display has a slider" "$s1" "control-brightness-panel_c"
expect_no_node "the fourth display has no slider: three at most" "$s1" "control-brightness-panel_d"
# The frame has the title band under its content (24 px more than the 439 px of the sliders).
expect_num "the panel is 529 px high with four sliders" "$(bounds_of "$s1" panel-frame | awk '{ print $4 }')" "529"

finish "the brightness of several displays"
