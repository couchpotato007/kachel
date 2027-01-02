#!/usr/bin/env bash
# The media module in the bar: it shows the mark and the label of the shown player on every monitor, it sits left of the
# control pill, and its label is cut with an ellipsis when the track is long.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json"
# The players are read from the bus after the start: the shell is idle once they are listed.
insp wait >/dev/null

expect_node "the media module is in the bar of DP-1" bar-DP-1 media-pill
expect_node "the media module is in the bar of DP-2 too" bar-DP-2 media-pill
expect_text "the label shows the title and the artist of the playing player" bar-DP-1 "Song · Band"
expect_text "a playing player has the play sign" bar-DP-1 "▶"

mx=$(centre_of bar-DP-1 media-pill | cut -d' ' -f1)
cx=$(centre_of bar-DP-1 control-pill | cut -d' ' -f1)
expect_eq "the module is left of the control pill" "$([ "$mx" -lt "$cx" ] && echo yes)" "yes"

# The label is one line of media_text: a short one is not cut.
expect_eq "the short label is not cut" "$(node_chunk bar-DP-1 media-text | grep -c '"ellipsis":true')" "0"

# A middle press on the module plays or pauses the shown player; the wheel over it does nothing.
insp pointer surface=bar-DP-1 node=#media-pill action=down button=middle >/dev/null
insp pointer surface=bar-DP-1 node=#media-pill action=up button=middle >/dev/null
expect_in "a middle press plays or pauses the shown player" "$(cat "$FAKE_LOG" 2>/dev/null)" '"method":"PlayPause"'
calls_before=$(grep -c '"method":"\(PlayPause\|Next\|Previous\|Seek\|SetPosition\)"' "$FAKE_LOG" 2>/dev/null)
insp scroll surface=bar-DP-1 node=#media-pill dy=48 >/dev/null
calls_after=$(grep -c '"method":"\(PlayPause\|Next\|Previous\|Seek\|SetPosition\)"' "$FAKE_LOG" 2>/dev/null)
expect_eq "the wheel over the module does nothing" "$calls_after" "$calls_before"
expect_text "the wheel leaves the label" bar-DP-1 "Song · Band"

finish "the media module shows the shown player in the bar"
