#!/usr/bin/env bash
# Caps Lock and the keyboard layout on the short display: a change of the light shows `on` or `off`, and a change of the
# layout shows its name. Each card leaves after 1.5 s, and a later change opens one again.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-keys.json" --fake time="$FAKES/clock.json" --fake keyboard="$FAKES/keyboard.json"

card_surface() { card_of DP-1; }

expect_eq "nothing shows at the start: the light and the layout are what they are" "$(card_of DP-1)" ""

insp clock.advance by=1000 >/dev/null  # the fake turns Caps Lock on at 1000 ms
expect_text "Caps Lock on shows on" "$(card_surface)" "on"
expect_text "the card is titled caps lock" "$(card_surface)" "caps lock"

insp clock.advance by=2000 >/dev/null  # off at 3000 ms, after the first card has left at 2500 ms
expect_text "Caps Lock off shows off" "$(card_surface)" "off"

insp clock.advance by=2000 >/dev/null  # the fake switches the layout to German at 5000 ms
expect_text "a layout change shows the name of the layout" "$(card_surface)" "German"
expect_text "the card is titled keyboard" "$(card_surface)" "keyboard"

finish
