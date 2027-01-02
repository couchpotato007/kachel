#!/usr/bin/env bash
# The load panel of a machine without a graphics card, without sensors, without fans, without network adapters and without
# disks: the graphs that it does not have are left out, and no line of them is shown, nor an error.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar"
python3 - "$XDG_CONFIG_HOME/bar/settings.json" <<'PY'
import json, sys
mods = [("prompt","left"),("workspaces","left"),("title","left"),("media","right"),("tray","right"),("battery","right"),
        ("bluetooth","right"),("notifications","right"),("network","right"),("sound","right"),("control","right"),("clock","right"),("load","right")]
json.dump({"modules": [{"name": n, "group": g} for n, g in mods], "position": "top", "hide": False}, open(sys.argv[1], "w"))
PY

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake system="$FAKES/load-bare.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#load >/dev/null; settle
s1=$(stage_of DP-1)

expect_node "the processor graph is there" "$s1" load-cpu
expect_node "the memory graph is there" "$s1" load-memory
expect_no_node "no graphics card: no graphics graph" "$s1" load-gpu
expect_no_node "no network adapter: no traffic graph" "$s1" load-traffic
expect_no_node "no sensors: no temperatures" "$s1" load-temps
expect_no_node "no fans: no fan line" "$s1" load-fans
expect_no_node "no disks: no disk line" "$s1" load-disk-0
expect_node "the processes are there" "$s1" load-process-0
expect_text "the processor reads its percent" "$s1" "35 %"
expect_no_text "nothing reads as an error" "$s1" "error"
expect_eq "no text is cut or outside the panel" "$(texts_outside "$s1" 8)" "0"

finish "the load panel without graphics card, sensors, traffic and disks"
