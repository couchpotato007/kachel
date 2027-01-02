#!/usr/bin/env bash
# The stage of a panel, without a panel open and at rest: it takes no input, a press on it reaches no node, it
# asks for no frame, and the calls of niri's keys open and close the panels.
source "$(dirname "$0")/lib.sh"

unset NIRI_SOCKET  # a session of niri would otherwise connect the shell to it
start_shell "$ROOT" --fake time="$FAKES/clock.json"

s=$(stage_of HEADLESS-1)
expect_in "the only monitor has a stage" "$s" "panel-"
expect_in "the stage is click-through while closed" "$(insp --json tree surface="$s")" '"click_through":true'

reply=$(insp click surface="$s" x=20 y=200)
expect_in "a press on the closed stage reaches nothing" "$reply" "clicked nothing"

# Nothing moves at rest: the frames of the stage stay where they are, with the panel closed and with it open.
before=$(frames_of "$s")
insp clock.advance by=5000 >/dev/null
expect_eq "no frame is asked for with the panel closed" "$(frames_of "$s")" "$before"

insp click surface=bar-HEADLESS-1 node=#clock-pill >/dev/null
insp wait >/dev/null
expect_text "the clock opens the calendar on the only monitor" "$s" "january 2027"
insp wait >/dev/null
settled=$(frames_of "$s")
insp clock.advance by=5000 >/dev/null
expect_eq "no frame is asked for with the panel open at rest" "$(frames_of "$s")" "$settled"

# The calls: `panels close` closes it, and `panels toggle` opens the control center on the focused monitor.
kachel call --socket "$SOCK" panels close >/dev/null 2>&1
insp wait >/dev/null
expect_no_text "the call closes the panel" "$s" "january 2027"
kachel call --socket "$SOCK" panels toggle control >/dev/null 2>&1
insp wait >/dev/null
expect_text "the call toggles the control center" "$s" "do not disturb"
expect_in "the call lists its functions" "$(kachel call --socket "$SOCK" --list 2>&1)" "panels toggle"
reply=$(kachel call --socket "$SOCK" panels toggle nothing 2>&1)
expect_in "an unknown panel is an error of the call" "$reply" "no panel"

finish "the stage of a panel"
