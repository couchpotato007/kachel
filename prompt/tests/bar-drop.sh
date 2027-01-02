#!/usr/bin/env bash
# The empty centre of the bar page says "empty" in dim text under its heading, and a module that is dragged onto it goes into
# the centre: the file of the bar holds the new group.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
settings_call settings open bar >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_text "the empty centre says empty" "$W" "empty"
expect_in "the word of the empty centre is dim" "$(insp --json tree surface="$W")" '"color":"#9a8d97ff"'

read -r cx cy <<< "$(centre_of "$W" bar-prompt)"
read -r dx dy <<< "$(centre_of "$W" bar-drop-centre)"
insp pointer surface="$W" x="$cx" y="$cy" action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$cx" y="$cy" action=down >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$dx" y="$dy" action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$dx" y="$dy" action=up >/dev/null; insp wait >/dev/null
expect_in "the drop puts the prompt into the centre" "$(cat "$XDG_CONFIG_HOME/bar/settings.json")" '"group":"centre","name":"prompt"'
stop_shell
finish "the empty centre of the bar page"
