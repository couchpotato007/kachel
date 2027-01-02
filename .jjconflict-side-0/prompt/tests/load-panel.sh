#!/usr/bin/env bash
# The load panel: the load module of the bar opens it beside the module; it shows the processor, the memory, the graphics
# card, the traffic, the temperatures, the fans, the disks and the processes of the fake. Its processes are sorted by the
# processor, the memory and the name, and searched.
source "$(dirname "$0")/lib.sh"

# The load module is used: it stands in the right group of the bar (the arrangement is the user's file).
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
expect_node "the load module is in the bar" bar-DP-1 load
insp click surface=bar-DP-1 node=#load >/dev/null; settle
s1=$(stage_of DP-1)

expect_node "the panel shows the graphs" "$s1" load-cpu
expect_text "the processor reads its percent" "$s1" "35 %"
expect_text "the memory reads its used size" "$s1" "4.0 GB"
expect_text "the graphics card reads its percent" "$s1" "20 %"
expect_node "the traffic graph is there" "$s1" load-traffic
expect_text "the temperatures show the warmest first" "$s1" "Processor"
expect_text "the fans are on one line" "$s1" "CPU fan 1200 rpm · Case fan 900 rpm"
expect_text "the disks show the used and the total" "$s1" "200 GB of 500 GB"
expect_node "the list of the processes is there" "$s1" load-process-0

expect_no_text "three temperatures at first, the warmest three" "$s1" "Board"
insp key surface="$s1" key=f >/dev/null; settle
expect_text "f shows every sensor" "$s1" "Board"
expect_text "f shows each fan on its own line" "$s1" "Case fan 900 rpm"

finish "the load panel opens from its module and shows the fake's values"
