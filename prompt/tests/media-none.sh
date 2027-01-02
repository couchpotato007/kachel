#!/usr/bin/env bash
# Without a player the media module is left out of the bar, with no empty box and no error; the rest of the bar stays, and
# the calls of the media answer in words.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

expect_no_node "no player, no media module on DP-1" bar-DP-1 media-pill
expect_no_node "no player, no media module on DP-2" bar-DP-2 media-pill
expect_node "the control pill is still there" bar-DP-1 control-pill
expect_node "the clock is still there" bar-DP-1 clock-pill

# The calls say so in words when there is no player to act on.
out=$(kachel call --socket "$SOCK" media play-pause 2>&1)
expect_status "play-pause without a player is an error" "$?" "1"
expect_in "the error says there is no player" "$out" "no player"

finish "without a player the media module is left out"
