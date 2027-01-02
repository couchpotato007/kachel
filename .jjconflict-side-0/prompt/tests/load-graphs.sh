#!/usr/bin/env bash
# The graphs of the load panel have a thin base line in the idle colour over their whole width, so that a graph that has
# not filled yet still reads as a graph.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar"
python3 - "$XDG_CONFIG_HOME/bar/settings.json" <<'PY'
import json, sys
mods = [("prompt","left"),("workspaces","left"),("title","left"),("media","right"),("tray","right"),("battery","right"),
        ("bluetooth","right"),("notifications","right"),("network","right"),("sound","right"),("control","right"),("clock","right"),("load","right")]
json.dump({"modules": [{"name": n, "group": g} for n, g in mods], "position": "top", "hide": False}, open(sys.argv[1], "w"))
PY

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake system="$FAKES/load.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#load >/dev/null; settle
s1=$(stage_of DP-1)

expect_eq "the base line of the processor is as wide as its graph" "$(bounds_of "$s1" load-cpu-graph-base | awk '{ print $3 }')" "$(bounds_of "$s1" load-cpu-graph | awk '{ print $3 }')"
expect_eq "the base line of the processor sits on the bottom of its graph" "$(bounds_of "$s1" load-cpu-graph-base | awk '{ print $2 + $4 }')" "$(bounds_of "$s1" load-cpu-graph | awk '{ print $2 + $4 }')"
expect_node "the memory graph has its base line" "$s1" load-memory-graph-base
expect_node "the graphics graph has its base line" "$s1" load-gpu-graph-base

finish "the graphs have a base line over their whole width"
