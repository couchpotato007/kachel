#!/usr/bin/env bash
# The tray by `kachel call`: `tray focus` opens the list of the items for the keyboard alone, Enter activates the
# focused item, `m` opens its menu; `tray open NAME` opens the menu of an item by a part of its title, and an item
# without a menu gets its ContextMenu.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

s=$(stage_of HEADLESS-1)
kachel call --socket "$SOCK" tray focus >/dev/null 2>&1
insp wait >/dev/null
expect_text "the list shows the first item" "$s" "network"
expect_text "the list shows the second item" "$s" "discord"
expect_no_text "the list has no passive item" "$s" "bluetooth"

insp key surface="$s" key=Down >/dev/null
insp key surface="$s" key=Return >/dev/null
insp wait >/dev/null
expect_in "Enter activates the focused item" "$(fake_log dbus Activate)" 'StatusNotifierItem-103-1'
expect_no_text "the list is gone" "$s" "discord"

kachel call --socket "$SOCK" tray focus >/dev/null 2>&1
insp wait >/dev/null
insp key surface="$s" key=m >/dev/null
insp wait >/dev/null
expect_text "m opens the menu of the focused item" "$s" "Wi-Fi"

kachel call --socket "$SOCK" tray open battery >/dev/null 2>&1
insp wait >/dev/null
expect_in "a call for an item without a menu asks it for its ContextMenu" "$(fake_log dbus ContextMenu)" 'StatusNotifierItem-104-1'

missing=$(kachel call --socket "$SOCK" tray open nothing 2>&1)
expect_in "a name that is no item is an error in words" "$missing" "no item"

finish
