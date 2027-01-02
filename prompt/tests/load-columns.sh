#!/usr/bin/env bash
# The columns of the process list: the numbers of the processor and of the memory stand under their heads, aligned to the
# right edge of their column, and the name of each row lines up with the name of the head. The two graphs of a row have a
# clear gap between the value of the left one and the name of the right one.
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

x_of() { bounds_of "$s1" "$1" | awk '{ print $1 }'; }
right_of() { bounds_of "$s1" "$1" | awk '{ printf "%.1f", $1 + $3 }'; }

expect_eq "the right edge of the cpu head is the right edge of the row's cpu" "$(right_of load-head-cpu)" "$(right_of load-process-0-cpu)"
expect_eq "the right edge of the cpu head is the right edge of the next row's cpu" "$(right_of load-head-cpu)" "$(right_of load-process-1-cpu)"
expect_eq "the right edge of the memory head is the right edge of the row's memory" "$(right_of load-head-memory)" "$(right_of load-process-0-memory)"
expect_eq "the right edge of the memory head is the right edge of the next row's memory" "$(right_of load-head-memory)" "$(right_of load-process-1-memory)"
expect_eq "the name of a row lines up with the name of the head" "$(x_of load-head-name)" "$(x_of load-process-0-name)"

# Two graphs of a row: the value of the left one and the name of the right one have a gap of 28 px between them.
gap=$(awk -v a="$(x_of load-memory-name)" -v b="$(right_of load-cpu-value)" 'BEGIN { printf "%.0f", a - b }')
expect_eq "the gap between the processor's value and the memory's name is 28 px" "$gap" "28"

# Own words are lower case; the names of the system stay as the system gives them.
expect_text "the name of the processor graph is lower case" "$s1" "processor"
expect_text "the head of the list is lower case" "$s1" "cpu"

finish "the columns of the list line up with their heads, and the graphs have a gap"
