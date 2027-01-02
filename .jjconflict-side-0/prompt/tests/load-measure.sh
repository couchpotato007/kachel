#!/usr/bin/env bash
# The load panel measures only while it is open: its graphs gather a sample each second while it is seen, and nothing while
# it is shut; opening it again starts the graphs from nothing. `kachel call load open` opens it without a click.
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
expect_in "shut, the graphs read nothing" "$(insp state.get path=load)" '"cpu":[]'

settle_count() { insp state.get path=load | python3 -c 'import re,sys; m=re.search(r"\"cpu\":\[([^\]]*)\]", sys.stdin.read()); print(len(m.group(1).split(",")) if m.group(1) else 0)'; }
kachel call --socket "$SOCK" load open >/dev/null; settle
s1=$(stage_of DP-1)
expect_node "kachel call load open opens the panel" "$s1" load-panel
before=$(settle_count)
for k in 1 2 3; do insp clock.advance by=1000 >/dev/null; settle; done
expect_in "open, the graphs are on" "$(insp state.get path=load)" "state watching = true"
expect_eq "open, each second adds one sample" "$(settle_count)" "$((before + 3))"

kachel call --socket "$SOCK" panels close >/dev/null; settle
insp clock.advance by=5000 >/dev/null; settle
expect_in "shut, the graphs stop" "$(insp state.get path=load)" "state watching = false"
expect_eq "shut, the history is cleared" "$(settle_count)" "0"

finish "the graphs and the sensors are read while the panel is open only"
