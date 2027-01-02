#!/usr/bin/env bash
# The menu of a tray item by mouse: a right click opens it as a panel under the icon, in the look of the shell. A
# submenu replaces the rows with a back row, a disabled row does nothing, and a click on a row chooses it: the item
# gets the Event and the menu closes.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

bar=bar-HEADLESS-1
s=$(stage_of HEADLESS-1)
expect_no_text "no menu at the start" "$s" "Wi-Fi"

insp click surface="$bar" node=#tray-network button=right >/dev/null
insp wait >/dev/null
expect_text "a right click opens the menu of the item" "$s" "Wi-Fi"
expect_text "a mnemonic is not shown" "$s" "Settings"
expect_no_text "the mnemonic underscore is not shown" "$s" "_Settings"
expect_text "a row without a check shows its name" "$s" "VPN"

# The menu hangs under its icon: the centre of its frame is the centre of the icon (1 px). The frame is read from its
# cursor, which spans the frame inside its padding, so its painted centre is the frame's (the frame glides, see `painted_of`).
insp clock.advance settle=true >/dev/null
expect_eq "a separator is a line as wide as the rows" "$(bounds_of "$s" tray-menu-line-2 | awk '{ print $3 }')" "$(bounds_of "$s" tray-menu-cursor | awk '{ print $3 }')"
icon=$(bounds_of "$bar" tray-network | awk '{ print $1 + $3 / 2 }')
frame=$(painted_of "$s" tray-menu-cursor | awk '{ print $1 + $3 / 2 }')
expect_eq "the menu is centred under its icon" "$(awk -v a="$icon" -v b="$frame" 'BEGIN { d = a - b; print (d < 1 && d > -1) ? "yes" : "no" }')" "yes"

insp click surface="$s" node=#tray-menu-4 >/dev/null
insp wait >/dev/null
expect_text "a submenu shows its back row" "$s" "‹ back"
expect_text "the submenu shows its rows" "$s" "home"
expect_no_text "the rows of the top level are gone" "$s" "Airplane mode"

insp click surface="$s" node=#tray-menu-back >/dev/null
insp wait >/dev/null
expect_text "the back row goes to the top level" "$s" "Airplane mode"

insp click surface="$s" node=#tray-menu-1 >/dev/null
insp wait >/dev/null
expect_in "a click on a row sends its Event to the item" "$(fake_log dbus Event)" '"method":"Event"'
expect_no_text "the menu closes when a row is chosen" "$s" "Wi-Fi"

finish
