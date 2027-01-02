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
# The texts outside the frame, except the rows of the list: a row that the list scrolls out of view is clipped, not drawn.
outside_but_rows() {
  insp --json tree surface="$1" | python3 -c '
import json, sys
frame = None; texts = []
def walk(n, skip):
    global frame
    if isinstance(n, list):
        for c in n: walk(c, skip)
        return
    if not isinstance(n, dict): return
    i = str(n.get("id") or ""); b = n.get("bounds")
    if i == "panel-frame": frame = b
    skip = skip or i.startswith("panel-title-") or i.startswith("load-process-")
    if b and n.get("type") == "Text" and not skip: texts.append(b)
    for v in n.values():
        if isinstance(v, (dict, list)): walk(v, skip)
walk(json.load(sys.stdin), False)
print(sum(1 for t in texts if t["x"] < frame["x"] + 8 - .01 or t["y"] < frame["y"] + 8 - .01
          or t["x"] + t["w"] > frame["x"] + frame["w"] - 8 + .01 or t["y"] + t["h"] > frame["y"] + frame["h"] - 8 + .01))'
}

expect_node "the list scrolls" "$s1" load-list
expect_eq "no text is outside the panel with 300 processes" "$(outside_but_rows "$s1")" "0"
press n
expect_text "the long name is in the list, sorted by name first" "$s1" "a-process-with-a-sixty-character-name-that-is-long-enough-to-cut"
expect_in "the long name is cut, not drawn over" "$(node_chunk "$s1" load-process-0-name)" '"ellipsis":true'
press End
expect_node "the last row is in view" "$s1" load-process-299
expect_eq "the panel keeps its texts inside at the end of the list" "$(outside_but_rows "$s1")" "0"
press Home
expect_node "the first row is in view again" "$s1" load-process-0

finish "the load panel with 300 processes and long names"
