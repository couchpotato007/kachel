#!/usr/bin/env bash
# The keyboard layout in the bar: with two layouts of niri a module shows the short name of the one in use, and a click
# switches to the next one. With one layout, or without niri, the module is left out of the bar.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-keys.json" --fake time="$FAKES/clock.json"
expect_text "the module shows the short name of the layout in use" bar-DP-1 "US"
expect_node "the module is a pill of its own" bar-DP-1 "layout-pill"
insp click surface=bar-DP-1 node=#layout-pill >/dev/null; insp wait >/dev/null
expect_in "a click asks niri for the next layout" "$(fake_log niri)" '{"Index":1}'
expect_text "the bar shows the layout that niri switched to" bar-DP-1 "GE"
settings_call keyboard layout 0 >/dev/null; insp wait >/dev/null
expect_in "the call keyboard layout asks niri for that layout" "$(fake_log niri)" '{"Index":0}'
settings_call keyboard next >/dev/null; insp wait >/dev/null
expect_eq "the call keyboard next goes on to the next layout" "$(fake_log niri | tail -1)" '{"SwitchLayout":{"layout":{"Index":1}}}'
stop_shell

# One layout: there is nothing to switch, so the module is not in the bar.
ONE="$TMP/niri-one-layout.json"
python3 - "$FAKES/niri-keys.json" "$ONE" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["keyboard_layouts"] = {"names": ["English (US)"], "current_idx": 0}
json.dump(d, open(sys.argv[2], "w"))
PY
start_shell "$ROOT" --fake niri="$ONE" --fake time="$FAKES/clock.json"
expect_no_node "one layout leaves the module out" bar-DP-1 "layout-pill"
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
expect_no_node "without a layout the module is left out" bar-DP-1 "layout-pill"
stop_shell

finish "the keyboard layout is a module of the bar with two layouts, and a click switches to the next"
