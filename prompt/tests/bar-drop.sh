#!/usr/bin/env bash
# The empty centre of the bar page says "empty" in dim text under its heading, and a module that is dragged onto it goes into
# the centre. A drag moves nothing before the drop, and it reaches every place of a group.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
settings_call settings open bar >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_text "the empty centre says empty" "$W" "empty"
expect_in "the word of the empty centre is dim" "$(insp --json tree surface="$W")" '"color":"#9a8d97ff"'

# drag_to FROM TO: drags the middle of the node FROM to the middle of TO in steps of 6 px, as a mouse does.
drag_to() {
  read -r cx cy <<< "$(centre_of "$W" "$1")"
  read -r dx dy <<< "$(centre_of "$W" "$2")"
  insp pointer surface="$W" x="$cx" y="$cy" action=move >/dev/null
  insp pointer surface="$W" x="$cx" y="$cy" action=down >/dev/null; insp wait >/dev/null
  for y in $(seq "${cy%.*}" "$([ "${dy%.*}" -gt "${cy%.*}" ] && echo 6 || echo -6)" "${dy%.*}") "$dy"; do
    insp pointer surface="$W" x="$cx" y="$y" action=move >/dev/null; insp wait >/dev/null
  done
}
drop() { insp pointer surface="$W" x="$cx" y="$dy" action=up >/dev/null; insp wait >/dev/null; }
groups_now() { python3 -c 'import json, sys; print(" ".join(m["group"] + ":" + m["name"] for m in json.load(sys.stdin)["modules"] if m["group"] != "off"))' \
  < "$XDG_CONFIG_HOME/bar/settings.json"; }
REST="right:tray right:battery right:bluetooth right:notifications right:network right:sound right:control right:layout right:clock"

drag_to bar-prompt bar-drop-centre
expect_no_node "no row is the target over an empty group" "$W" bar-drop-line
drop
expect_eq "a slow drag puts the prompt into the empty centre" "$(groups_now)" "left:workspaces left:title centre:prompt right:media $REST"
drag_to bar-media bar-prompt
expect_node "a line shows where the drop goes" "$W" bar-drop-line
drop
expect_eq "a drop on a row of another group goes before it" "$(groups_now)" "left:workspaces left:title centre:media centre:prompt $REST"
expect_no_node "the line is gone after the drop" "$W" bar-drop-line
drag_to bar-title bar-heading-centre; drop
expect_eq "a drop on the name of a group goes to its end" "$(groups_now)" "left:workspaces centre:media centre:prompt centre:title $REST"
drag_to bar-media bar-title; drop
expect_eq "within a group the row takes the place, on the way down" "$(groups_now)" "left:workspaces centre:prompt centre:title centre:media $REST"
drag_to bar-media bar-prompt; drop
expect_eq "and on the way up" "$(groups_now)" "left:workspaces centre:media centre:prompt centre:title $REST"
stop_shell
finish "the empty centre of the bar page"
