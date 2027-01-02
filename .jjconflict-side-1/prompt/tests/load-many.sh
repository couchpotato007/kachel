#!/usr/bin/env bash
# The load panel with 300 processes and a name of 60 characters: the list scrolls inside the panel, the cursor goes to its
# end and back, the long name is cut with an ellipsis, and nothing is drawn outside the panel.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar"
python3 - "$XDG_CONFIG_HOME/bar/settings.json" <<'PY'
import json, sys
mods = [("prompt","left"),("workspaces","left"),("title","left"),("media","right"),("tray","right"),("battery","right"),
        ("bluetooth","right"),("notifications","right"),("network","right"),("sound","right"),("control","right"),("clock","right"),("load","right")]
json.dump({"modules": [{"name": n, "group": g} for n, g in mods], "position": "top", "hide": False}, open(sys.argv[1], "w"))
PY

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake system="$FAKES/load-many.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#load >/dev/null; settle
s1=$(stage_of DP-1)
press() { insp key surface="$s1" key="$1" >/dev/null; settle; }

expect_node "the list scrolls" "$s1" load-list
expect_eq "no text is outside the panel with 300 processes" "$(texts_outside "$s1" 8)" "0"
press n
expect_text "the long name is in the list, sorted by name first" "$s1" "a-process-with-a-sixty-character-name-that-is-long-enough-to-cut"
expect_in "the long name is cut, not drawn over" "$(node_chunk "$s1" load-process-0-name)" '"ellipsis":true'
press End
expect_node "the last row is in view" "$s1" load-process-299
expect_eq "the panel keeps its texts inside at the end of the list" "$(texts_outside "$s1" 8)" "0"
press Home
expect_node "the first row is in view again" "$s1" load-process-0

finish "the load panel with 300 processes and long names"
