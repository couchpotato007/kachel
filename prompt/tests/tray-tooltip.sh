#!/usr/bin/env bash
# The tooltip of a tray item: a small card under the icon after 500 ms of hover, with the title and the text; it goes
# when the pointer leaves.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

bar=bar-HEADLESS-1
insp pointer surface="$bar" node=#tray-network action=move >/dev/null
insp clock.advance by=400 >/dev/null
expect_not_in "no tooltip before 500 ms" "$(insp tree)" "wired: connected"
insp clock.advance by=200 >/dev/null
insp wait >/dev/null
expect_in "the tooltip shows the text of the item after 500 ms" "$(insp tree)" "wired: connected"

insp pointer surface="$bar" node=#tray-network action=leave >/dev/null
insp clock.advance by=100 >/dev/null
insp wait >/dev/null
expect_not_in "the tooltip goes when the pointer leaves" "$(insp tree)" "wired: connected"

finish
