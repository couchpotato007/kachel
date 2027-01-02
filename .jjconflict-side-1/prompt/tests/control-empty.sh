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
expect_node "the settings are there" "$s1" "control-settings"

# One row of two tiles and the row of the settings: 2 x 14 + 56 + 10 + 26 = 120, and the foot of the frame (10) makes 130.
expect_num "the frame is the height of the tiles and the settings, with its foot" "$(bounds_of "$s1" panel-frame | awk '{ print $4 }')" "130"

finish "the control center without its services"
