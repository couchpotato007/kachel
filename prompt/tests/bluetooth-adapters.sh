#!/usr/bin/env bash
# Two adapters on the page: the adapter row chooses the one that the shell acts on, and the switch and the visibility act on
# the chosen one only. A call names no device that is not there, and says so in words.
source "$(dirname "$0")/lib.sh"
sent() { cat "$FAKE_LOG" 2>/dev/null; }

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-two.json"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_text "the page names the first adapter" "$W" "Laptop"
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_text "the adapter row chooses the second adapter" "$W" "Desk"

# The switch is the row above: it switches the chosen adapter, the second one, and not the first.
insp key surface="$W" key=Up >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "the switch acts on the chosen adapter" "$(sent)" '/org/bluez/hci1'

# The visibility row sets the chosen adapter visible for a time.
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "the visibility is set on the chosen adapter" "$(sent)" '"Discoverable"'
# Left goes the other way: back to hidden.
before=$(value_of bluetooth visible_pick)
insp key surface="$W" key=Left >/dev/null; settle
expect_eq "Left does nothing to a press row, the visibility stays" "$(value_of bluetooth visible_pick)" "$before"
stop_shell

# A call names a device that is not there: it says so, and the tile of the control center has no refusal of its own.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json"
insp wait >/dev/null
expect_in "a call names a device that is not there, in words" "$(settings_call bluetooth connect Nope 2>&1)" "no device Nope"
settings_call bluetooth connect Headphones >/dev/null 2>&1; insp wait >/dev/null
expect_in "a call for a known device connects it" "$(sent)" '"method":"Connect"'
stop_shell

finish "two adapters on the page, and the words of a call that names no device"
