#!/usr/bin/env bash
# A player that goes while its panel is open: the module leaves the bar and the open panel closes with it, and a panel
# that is not open stays closed.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-one.json"
insp wait >/dev/null
s1=$(stage_of DP-1)

expect_node "the module is in the bar while the player is listed" bar-DP-1 media-pill
insp click surface=bar-DP-1 node=#media-pill >/dev/null
insp wait >/dev/null
expect_text "the panel is open" "$s1" "Song"

# The only player goes while the panel is open.
insp clock.advance by=20000 >/dev/null
insp wait >/dev/null
expect_no_node "the module leaves the bar with the last player" bar-DP-1 media-pill
expect_no_node "the open panel closes with it" "$s1" media-panel
expect_in "the stage is click-through again" "$(insp --json tree surface="$s1")" '"click_through":true'

finish "a player that goes while its panel is open"
