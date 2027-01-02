#!/usr/bin/env bash
# Panels by mouse: a click on a module of the bar opens its panel under it, on the monitor of that bar. A second click
# on the same module closes it, a click on the other module moves the panel to it, and a click beside the panel closes it.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

s1=$(stage_of DP-1)
s2=$(stage_of DP-2)
expect_in "the first monitor has a panel stage" "$s1" "panel-"
expect_in "the second monitor has a panel stage of its own" "$s2" "panel-"
expect_eq "the two stages are two surfaces" "$([ "$s1" != "$s2" ] && echo yes)" "yes"
expect_in "the stage takes no input while no panel is open" "$(insp --json tree surface="$s1")" '"click_through":true'
expect_no_text "no calendar at the start" "$s1" "january 2027"

# A click on the clock opens the calendar under it, on the first monitor only.
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
expect_text "the clock opens the calendar on its monitor" "$s1" "january 2027"
expect_no_text "the calendar is not on the second monitor" "$s2" "january 2027"
expect_in "the stage takes input while the calendar is open" "$(insp --json tree surface="$s1")" '"click_through":false'

# A second click on the same module closes it again.
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
expect_no_text "a second click on the clock closes the calendar" "$s1" "january 2027"
expect_in "the stage is click-through again" "$(insp --json tree surface="$s1")" '"click_through":true'

# The control center opens, and a click on the clock moves the panel to the calendar.
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
expect_text "the control pill opens the control center" "$s1" "do not disturb"
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
expect_text "a click on the clock moves the panel to the calendar" "$s1" "january 2027"
expect_no_text "the control center is gone" "$s1" "do not disturb"

# A click on the stage beside the panel closes it.
insp click surface="$s1" x=20 y=200 >/dev/null
insp wait >/dev/null
expect_no_text "a click beside the panel closes it" "$s1" "january 2027"
expect_in "the stage is click-through after that" "$(insp --json tree surface="$s1")" '"click_through":true'

# The second monitor opens its own panel.
insp click surface=bar-DP-2 node=#clock-pill >/dev/null
insp wait >/dev/null
expect_text "a click on the clock of the second monitor opens the calendar there" "$s2" "january 2027"
expect_no_text "and the first monitor has none" "$s1" "january 2027"

finish "panels open by mouse"
