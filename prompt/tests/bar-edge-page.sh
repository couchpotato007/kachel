#!/usr/bin/env bash
# The first two rows of the bar page: the position (top or bottom, a choice) and the hiding (a switch). Left and Right set the position as on the look
# page, a click turns it, and Space turns the hiding; both are written to the file of the bar.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
settings_call settings open bar >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_text "the page starts with the edge at the top" "$W" "top"

insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_in "Right puts the bar at the bottom" "$(cat "$XDG_CONFIG_HOME/bar/settings.json")" '"position": "bottom"'
expect_in "the bar is at the bottom now" "$(insp --json tree surface=bar-DP-1)" '"h":36.0'

insp key surface="$W" key=Left >/dev/null; insp wait >/dev/null
expect_not_in "Left puts the bar back at the top: the default is not written" "$(cat "$XDG_CONFIG_HOME/bar/settings.json")" '"position"'

insp click surface="$W" node=#bar.hide-switch >/dev/null; insp wait >/dev/null
expect_in "a click turns the hiding on" "$(cat "$XDG_CONFIG_HOME/bar/settings.json")" '"hide": true'
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=space >/dev/null; insp wait >/dev/null
expect_not_in "Space turns the hiding off again: the default is not written" "$(cat "$XDG_CONFIG_HOME/bar/settings.json")" '"hide"'
stop_shell
finish "the edge and the hiding on the bar page"
