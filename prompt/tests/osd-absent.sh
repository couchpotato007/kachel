#!/bin/bash
# Without PipeWire, the backlight and the keyboard light, the calls of the volume and the brightness answer with the
# reason, and no card shows: a change that a service does not report is no change.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

out=$(kachel call --socket "$SOCK" volume up 2>&1); expect_status "volume up without PipeWire answers with an error" "$?" "1"
expect_in "the reason is that there is no output" "$out" "there is no output"
out=$(kachel call --socket "$SOCK" volume mute 2>&1); expect_status "volume mute without PipeWire answers with an error" "$?" "1"
out=$(kachel call --socket "$SOCK" brightness up 2>&1); expect_status "brightness up without a backlight answers with an error" "$?" "1"
expect_in "the reason is that there is no backlight" "$out" "there is no backlight"

insp clock.advance by=3000 >/dev/null
expect_not_in "no card shows without the services" "$(insp tree)" "surface panel"
expect_in "the bar is there" "$(insp tree)" "surface bar-DP-1"

finish
