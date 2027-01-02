#!/usr/bin/env bash
# Panels by keyboard alone: the control center is opened by a click, the arrows move its focus, and `?` shows the keys.
# The first Escape goes back out of them, the second closes the panel. The keys of each control are in control-keys.sh.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

s1=$(stage_of DP-1)
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
press() { insp key surface="$s1" key="$1" "${@:2}"; }
focus() { insp --json state.get path=control | grep -oE '"focus":[0-9]+' | grep -oE '[0-9]+$'; }
expect_text "the control center is open" "$s1" "do not disturb"

expect_eq "the first item has the focus" "$(focus)" "0"
press Down >/dev/null
expect_eq "Down goes from the only tile to the settings" "$(focus)" "1"
press Down >/dev/null
expect_eq "Down stops at the settings, the last item" "$(focus)" "1"
press Home >/dev/null
expect_eq "Home goes to the first item" "$(focus)" "0"

# `?` shows the keys; the first Escape goes back out of them, the second closes the panel.
press question >/dev/null
expect_text "? shows the keys of the panel" "$s1" "keys"
expect_no_text "the keys replace the content" "$s1" "do not disturb"
press Escape >/dev/null
insp wait >/dev/null
expect_text "the first Escape goes back to the content" "$s1" "do not disturb"
expect_text "and the panel is still open" "$s1" "do not disturb"
press Escape >/dev/null
insp wait >/dev/null
expect_no_text "the second Escape closes the panel" "$s1" "do not disturb"
expect_in "the stage is click-through again" "$(insp --json tree surface="$s1")" '"click_through":true'

finish "panels by keyboard alone"
