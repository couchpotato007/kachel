#!/usr/bin/env bash
# The overview opens by its call on the focused monitor: each monitor has a section with its name, the focused monitor first,
# every workspace is a line with its windows as tiles, the cursor is on the focused window, and the call closes it again.
# Without niri it is not offered, and with no window it shows the numbers alone.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
start_shell "$ROOT" --fake niri="$FAKES/niri-seven.json" --fake time="$FAKES/clock.json"

ov() { insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
spot() { insp --json state.get path=overview | python3 -c "import json,sys; s=json.load(sys.stdin)['derived']['spot']; print(s['line'], s['col'])"; }

kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
insp wait >/dev/null
o=$(ov)
expect_eq "the call opens the overview" "$([ -n "$o" ] && echo yes)" "yes"
expect_text "the focused window is a tile with its title" "$o" "browser"
expect_node "the first line is the workspace 1 of the monitor" "$o" "overview-line-1"
expect_node "the monitor DP-1 has a section with its name, as there are two monitors" "$o" "overview-out-DP-1"
expect_node "and so does DP-2" "$o" "overview-out-DP-2"
expect_eq "the cursor starts on the focused window: line 0, cell 0" "$(spot)" "0 0"

kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
insp wait >/dev/null
expect_eq "a second call closes it" "$(ov)" ""
stop_shell

# With no window the lines show their numbers alone, and no tile is shown.
start_shell "$ROOT" --fake niri="$FAKES/niri-empty.json" --fake time="$FAKES/clock.json"
kachel call --socket "$SOCK" overview open >/dev/null 2>&1
insp wait >/dev/null
o=$(ov)
expect_node "a workspace without window is a line with its number" "$o" "overview-label-1"
expect_no_node "no tile is shown without a window" "$o" "overview-win-2"
stop_shell

# With one monitor its name is not shown as a section heading: the lines are the whole overview.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
expect_node "with one monitor, its lines are shown" "$o" "overview-line-1"
expect_no_node "and its name is not a heading" "$o" "overview-out-DP-1"
stop_shell

# Without niri the overview is not offered: the call does nothing, and nothing is shown.
start_shell "$ROOT" --fake time="$FAKES/clock.json"
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
insp wait >/dev/null
expect_eq "without niri the overview does not open" "$(ov)" ""
stop_shell

finish "the overview opens by its call"
