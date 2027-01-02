#!/usr/bin/env bash
# The processes of the load panel: busiest first, sorted by a click on the head or by c, m and n, searched with /, and
# ended after a question (end, force, keep). A stop that the process ignores leaves it there, so force is offered. A
# process that the system protects is refused in words at its row, and one that has gone is told too. Only fakes end here.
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
press() { insp key surface="$s1" key="$1" >/dev/null; settle; }
name_of_row() { insp find surface="$s1" id="load-process-$1-name" | sed -E 's/.*text="([^"]*)".*/\1/'; }

# The busiest first: the processor, then the memory as the tie.
expect_eq "the busiest process is the first row" "$(name_of_row 0)" "firefox"
expect_eq "the second row is the next busiest" "$(name_of_row 1)" "stubborn-app"

# Clicking the head sorts by name; the letter n does the same.
insp click surface="$s1" node=#load-head-name >/dev/null; settle
expect_eq "a click on the name sorts by name" "$(name_of_row 1)" "htop"
press c
expect_eq "c sorts by the processor again" "$(name_of_row 1)" "stubborn-app"
press m
expect_eq "m sorts by the memory" "$(name_of_row 1)" "stubborn-app"

# The search: / opens the field, and the text keeps only the processes that match.
press slash
insp type surface="$s1" text=htop >/dev/null; settle
expect_node "the search field is open" "$s1" load-search
expect_text "the search keeps htop" "$s1" "htop"
expect_no_text "the search drops firefox" "$s1" "firefox"
press Escape
expect_no_node "Escape closes the search" "$s1" load-search

# Enter asks about the cursor's process, with keep in focus; Left moves to end, Enter ends it.
press Return
expect_text "Enter on a row asks" "$s1" "end firefox?"
press Left
press Left
press Return
expect_in "end stops the process with a SIGTERM" "$(fake_log system)" '"signal":"TERM"'
expect_in "the stop names the process of the row" "$(fake_log system)" '"pid":101'
insp clock.advance by=2500 >/dev/null; settle
expect_no_text "a process that ended leaves the list" "$s1" "firefox"

# A stubborn process stays after a stop: its row says so, and the next question offers force first.
insp click surface="$s1" node=#load-process-0 >/dev/null; settle
expect_text "a click on a row asks" "$s1" "end stubborn-app?"
press Left
press Left
press Return
insp clock.advance by=2500 >/dev/null; settle
expect_text "the stubborn process stays and its row says the stop was sent" "$s1" "stop sent"
press Return
press Return
expect_in "force ends it with a SIGKILL" "$(fake_log system)" '"signal":"KILL"'

# A protected process is refused in words, at its row.
expect_eq "the protected process is on the third row" "$(name_of_row 2)" "systemd"
insp click surface="$s1" node=#load-process-2 >/dev/null; settle
press Left
press Left
press Return
expect_text "the refusal is told at the row, in the words of the system" "$s1" "process 1 may not be signalled"

finish "the processes: order, search, question, stop and force, refusal"
