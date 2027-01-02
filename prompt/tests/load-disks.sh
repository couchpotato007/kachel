#!/usr/bin/env bash
# The disks of the load panel: each level fills its share of one track that both disks share, the track starts at the same
# place and has the same width for every disk, and the used size is in a column of its own.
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

width_of() { bounds_of "$s1" "$1" | awk '{ print $3 }'; }
x_of() { bounds_of "$s1" "$1" | awk '{ print $1 }'; }
share() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.2f", a / b }'; }

# / has 200 of 500 GB (40 %) and /home 900 of 2000 GB (45 %): each level fills its share of the track.
expect_eq "the level of / fills 40 % of the track" "$(share "$(width_of load-disk-0-fill)" "$(width_of load-disk-0-track)")" "0.40"
expect_eq "the level of /home fills 45 % of the track" "$(share "$(width_of load-disk-1-fill)" "$(width_of load-disk-1-track)")" "0.45"

# Both tracks start at the same place and have the same width.
expect_eq "the tracks start at the same x" "$(x_of load-disk-0-track)" "$(x_of load-disk-1-track)"
expect_eq "the tracks have the same width" "$(width_of load-disk-0-track)" "$(width_of load-disk-1-track)"

# The used size is a column of its own, so its right edge is the same for both disks.
expect_eq "the used sizes end in one column" \
  "$(awk -v a="$(x_of load-disk-0-used)" -v b="$(width_of load-disk-0-used)" -v c="$(x_of load-disk-1-used)" -v d="$(width_of load-disk-1-used)" 'BEGIN { printf "%.0f", (a + b) - (c + d) }')" "0"
expect_in "the used size of / reads used of total" "$(insp find surface="$s1" id=load-disk-0-used)" '200 GB of 500 GB'

finish "the disks show their levels on one track, and their used sizes in a column"
