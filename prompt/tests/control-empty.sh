#!/usr/bin/env bash
# The control center without its services: a tile of a service that is not here is left out, and so are its sliders and its
# profiles. Keep awake and do not disturb stay, so the panel is almost empty, and its frame is the height of what is there.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/no-services.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

expect_no_node "keep awake is left out without logind" "$s1" "tile-keep-awake"
expect_node "do not disturb is there" "$s1" "tile-do-not-disturb"
expect_no_node "flight mode is left out without radios" "$s1" "tile-flight"
expect_no_node "the night light is left out without a display" "$s1" "tile-night-light"
expect_no_node "the volume is left out without an output" "$s1" "control-volume"
expect_no_node "the profiles are left out without the service" "$s1" "control-profiles"
expect_text "the panel still has its keys" "$s1" "move"

# One row of two tiles, and the line of keys: 2 x 14 + 56 + 10 + 16 = 110, and the title band of the frame (24) makes 134.
expect_num "the frame is the height of the two tiles and the keys, with its title band" "$(bounds_of "$s1" panel-frame | awk '{ print $4 }')" "134"

finish "the control center without its services"
