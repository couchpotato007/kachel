#!/usr/bin/env bash
# A long list of players: the panel shows three rows at a time, the window follows the focus, and every text stays in
# the frame; Enter on the last row chooses that player.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-many.json"
insp wait >/dev/null

s1=$(stage_of DP-1)
insp click surface=bar-DP-1 node=#media-pill >/dev/null
insp wait >/dev/null
expect_node "the first rows of a long list are shown" "$s1" media-players-0
expect_node "three rows are shown at a time" "$s1" media-players-2
expect_no_node "the fourth row is not shown" "$s1" media-players-3
expect_eq "every text stays in the frame" "$(texts_outside "$s1" 14)" "0"

insp key surface="$s1" key=End >/dev/null
insp wait >/dev/null
expect_in "the last row is in the window after End" "$(insp find surface="$s1" type=Text)" "Player number 7"
expect_no_node "the first row has left the window" "$s1" media-players-3
insp key surface="$s1" key=Return >/dev/null
expect_in "Enter on the last row chooses its player" "$(insp --json state.get path=media)" '"chosen":"org.mpris.MediaPlayer2.player7"'

finish "a long list of players"
