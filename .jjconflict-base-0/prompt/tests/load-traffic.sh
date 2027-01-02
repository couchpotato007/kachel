#!/usr/bin/env bash
# The traffic graph: the upload and the download lie on the same place, and the smaller of the two is drawn in front of the
# larger one, whichever of them is larger.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar"
python3 - "$XDG_CONFIG_HOME/bar/settings.json" <<'PY'
import json, sys
mods = [("prompt","left"),("workspaces","left"),("title","left"),("media","right"),("tray","right"),("battery","right"),
        ("bluetooth","right"),("notifications","right"),("network","right"),("sound","right"),("control","right"),("clock","right"),("load","right")]
json.dump({"modules": [{"name": n, "group": g} for n, g in mods], "position": "top", "hide": False}, open(sys.argv[1], "w"))
PY

# The download is the larger one: the upload is in front.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake system="$FAKES/load.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#load >/dev/null; settle
s1=$(stage_of DP-1)
insp clock.advance by=3000 >/dev/null; settle
expect_eq "the upload and the download lie on the same place" "$(bounds_of "$s1" load-up-graph)" "$(bounds_of "$s1" load-down-graph)"
# The tree lists a node's children before its own id, so the place of an id in the tree is the order of drawing: the later
# one is in front.
front_of() { insp --json tree surface="$s1" | grep -ob "\"id\":\"$1\"" | head -1 | cut -d: -f1; }
front_is() { if [ "$(front_of "$1")" -gt "$(front_of "$2")" ]; then echo "$1"; else echo "$2"; fi; }
expect_eq "the smaller upload is in front of the download" "$(front_is load-up load-down)" "load-up"
stop_shell

# The upload is the larger one: the download is in front.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake system="$FAKES/load-upload.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#load >/dev/null; settle
s1=$(stage_of DP-1)
insp clock.advance by=3000 >/dev/null; settle
expect_eq "with the larger upload, both lie on the same place" "$(bounds_of "$s1" load-up-graph)" "$(bounds_of "$s1" load-down-graph)"
expect_eq "with the larger upload, the smaller download is in front" "$(front_is load-down load-up)" "load-down"
stop_shell

finish "the traffic graphs lie on one place, and the smaller one is in front"
