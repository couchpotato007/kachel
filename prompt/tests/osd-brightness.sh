#!/usr/bin/env bash
# The brightness on the short display: the calls `brightness up` and `down` set the level by 5 % and show it as a track;
# a change made by the kernel (a key, another program) shows the same way, and restarts the time of the card.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake brightness="$FAKES/brightness.json"

expect_eq "nothing shows at the start of the shell" "$(card_of DP-1)" ""

kachel call --socket "$SOCK" brightness up >/dev/null 2>&1
expect_status "brightness up answers" "$?" "0"
expect_in "the call sets the level by 5 %, on the display that is there" "$(fake_log brightness Brightness)" \
  '{"Brightness":{"name":"intel_backlight","level":450}}'
expect_text "the card shows the new level" "$(card_of DP-1)" "45%"
expect_text "the card is titled brightness" "$(card_of DP-1)" "brightness"

kachel call --socket "$SOCK" brightness down >/dev/null 2>&1
kachel call --socket "$SOCK" brightness down >/dev/null 2>&1
expect_in "two steps down from the level kept" "$(fake_log brightness Brightness)" \
  '{"Brightness":{"name":"intel_backlight","level":350}}'
expect_text "the card shows the level after the steps" "$(card_of DP-1)" "35%"

# The fake display changes by itself at 1000 ms, as a key of the keyboard would change it: the card shows that too.
insp clock.advance by=1000 >/dev/null
expect_text "a change of the kernel shows the card with its level" "$(card_of DP-1)" "70%"
expect_eq "the change of the kernel is one card" "$(cards_shown DP-1 DP-2)" "1"

finish
