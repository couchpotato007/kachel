#!/usr/bin/env bash
# The title of the focused window is dim, and a long one is cut to the bar's room with an ellipsis. The whole title
# stays in the shell's tree, as the text of the node, so a test can read it.
source "$(dirname "$0")/lib.sh"

long=$(printf 'a very long window title %.0s' 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20)
short="Short"
sed "s/\"title\": \"browser\"/\"title\": \"$long\"/" "$FAKES/niri-one.json" > "$TMP/niri-long.json"
start_shell "$ROOT" --fake niri="$TMP/niri-long.json" --fake time="$FAKES/clock.json"

tree=$(insp --json tree surface=bar-DP-1)
expect_in "the whole title is the text of its node" "$tree" "\"text\":\"$long\""
expect_in "a title that does not fit is cut with an ellipsis" "$tree" '"ellipsis":true'
expect_in "the title is dim" "$tree" '"color":"#9a8d97ff"'

# A short title is not cut: the scene has no ellipsis for it.
sed "s/\"title\": \"browser\"/\"title\": \"$short\"/" "$FAKES/niri-one.json" > "$TMP/niri-short.json"
stop_shell
start_shell "$ROOT" --fake niri="$TMP/niri-short.json" --fake time="$FAKES/clock.json"
expect_text "a short title shows whole" bar-DP-1 "Short"
expect_not_in "a short title is not cut" "$(insp --json tree surface=bar-DP-1)" '"ellipsis":true'

finish
