#!/usr/bin/env bash
# The load without a reading of the system: the module is left out of the bar, and its panel, when it is opened by a call,
# says in words that there is no reading, with no graph and no empty box.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar"
python3 - "$XDG_CONFIG_HOME/bar/settings.json" <<'PY'
import json, sys
mods = [("prompt","left"),("workspaces","left"),("title","left"),("media","right"),("tray","right"),("battery","right"),
        ("bluetooth","right"),("notifications","right"),("network","right"),("sound","right"),("control","right"),("clock","right"),("load","right")]
json.dump({"modules": [{"name": n, "group": g} for n, g in mods], "position": "top", "hide": False}, open(sys.argv[1], "w"))
PY

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null
expect_no_node "without a reading the load module is left out of the bar" bar-DP-1 load

kachel call --socket "$SOCK" load open >/dev/null; settle
s1=$(stage_of DP-1)
expect_text "the panel says there is no reading" "$s1" "no system reading"
expect_no_node "no graph is drawn without a reading" "$s1" load-cpu
expect_no_node "no list is drawn without a reading" "$s1" load-list

finish "the load without a reading of the system"
