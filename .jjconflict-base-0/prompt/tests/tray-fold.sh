#!/usr/bin/env bash
# More items than fit: five icons and a +N pill for the rest. A click on the +N opens the list of the items.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray-many.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null
insp clock.advance settle=true >/dev/null

bar=bar-HEADLESS-1
expect_node "the fifth item is shown" "$bar" tray-epsilon
expect_no_node "the sixth item is folded" "$bar" tray-zeta
expect_text "the rest folds behind a plus N" "$bar" "+3"

insp click surface="$bar" node=#tray-more >/dev/null
insp wait >/dev/null
s=$(stage_of HEADLESS-1)
expect_text "the click opens the list, with the folded items" "$s" "theta"
expect_text "and the first items too" "$s" "alpha"

finish
