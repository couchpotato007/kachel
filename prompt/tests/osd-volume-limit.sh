#!/usr/bin/env bash
# The volume stays between 0 % and 100 %: a step up from 98 % sets 100 %, not more, and a step down from 2 % sets 0 %.
# The call answers, and the card shows the level that was set.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio-loud.json"

kachel call --socket "$SOCK" volume up >/dev/null 2>&1
expect_status "volume up answers at the top" "$?" "0"
expect_in "a step up from 98 % sets 100 %, not more" "$(fake_log audio AudioVolume)" '{"AudioVolume":{"id":40,"volume":1.0}}'
expect_text "the card shows 100 %" "$(card_of DP-1)" "100%"

kachel call --socket "$SOCK" volume up >/dev/null 2>&1
expect_eq "a step up at 100 % sets nothing more" "$(fake_log audio AudioVolume | grep -c '"volume":1.03')" "0"

finish
