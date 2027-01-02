#!/usr/bin/env bash
# The menu of a tray item by keyboard alone: the item is opened by its name, the arrows move over the rows that can be
# chosen (a separator and a disabled row are passed over), Enter goes into a submenu, Escape goes back one level and
# then closes the menu.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

s=$(stage_of HEADLESS-1)
kachel call --socket "$SOCK" tray open network >/dev/null 2>&1
insp wait >/dev/null
expect_text "the call opens the menu of the network item" "$s" "Wi-Fi"
focus() { insp --json state.get path=panels | grep -oE '"menu_focus":[0-9]+' | grep -oE '[0-9]+$'; }
press() { insp key surface="$s" key="$1" >/dev/null; }

expect_eq "the first row has the focus" "$(focus)" "0"
press Down; press Down
expect_eq "Down moves to the third choosable row, the VPN submenu" "$(focus)" "2"
press Return; insp wait >/dev/null
expect_text "Enter goes into the submenu" "$s" "home"
expect_eq "the back row has the focus in a submenu" "$(focus)" "0"
press Down
expect_eq "Down skips the disabled work row" "$(focus)" "1"
press Escape; insp wait >/dev/null
expect_no_text "Escape goes back to the top level" "$s" "home"
expect_text "and the top level is shown again" "$s" "Airplane mode"
expect_eq "the VPN row has the focus again" "$(focus)" "2"
press Escape; insp wait >/dev/null
expect_no_text "a second Escape closes the menu" "$s" "Wi-Fi"

finish
