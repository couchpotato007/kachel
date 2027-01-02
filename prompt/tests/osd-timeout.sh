#!/bin/bash
# The card stays 1.5 s after the last change, on the fake clock; a change in that time starts the 1.5 s again. After the
# card has left, no timer is left: the shell is idle at once.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"

kachel call --socket "$SOCK" volume up >/dev/null 2>&1   # at 0 ms: 45 %
insp clock.advance by=1400 >/dev/null
expect_in "the card is there 1.4 s after the change" "$(insp tree)" "surface panel-1"

insp clock.advance by=200 >/dev/null
insp clock.advance settle=true >/dev/null
expect_not_in "the card has left 1.5 s after the change" "$(insp tree)" "surface panel"

kachel call --socket "$SOCK" volume up >/dev/null 2>&1   # at 1600 ms: 50 %
insp clock.advance by=1000 >/dev/null
kachel call --socket "$SOCK" volume up >/dev/null 2>&1   # at 2600 ms: 55 %, which starts the 1.5 s again
insp clock.advance by=1000 >/dev/null                    # at 3600 ms
expect_text "a change in the time starts it again: the card is there 1 s after" panel-2 "55%"

insp clock.advance by=600 >/dev/null
insp clock.advance settle=true >/dev/null
expect_not_in "the card leaves 1.5 s after the last change" "$(insp tree)" "surface panel"

idle=$(insp wait timeout=1000 2>&1)
expect_status "no timer runs while the card is hidden: the shell is idle" "$?" "0"
expect_in "the shell answers that it waited" "$idle" "waited"

finish
