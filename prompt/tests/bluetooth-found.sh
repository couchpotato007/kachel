#!/usr/bin/env bash
# The Bluetooth page while a search runs: the section "found" lists the new devices of the search (one with a name of 60
# characters), each with its press "pair", by the mouse and by the keyboard alone. A connect that does not answer says
# "connecting" while it works, and the words stay for as long as BlueZ does not answer. The picture of the page is written to
# PICTURES (when it is set).
source "$(dirname "$0")/lib.sh"

PICTURES="${PICTURES:-}"
LONG="Speaker with a name of sixty characters, cut at the end abcdefghijk"
sent() { cat "$FAKE_LOG" 2>/dev/null; }

# The search is started by the keyboard: Return takes the keys into the page, three Downs reach the switch of the search.
start_search() {
  insp wait >/dev/null
  settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window)
  insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
  for i in 1 2 3; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
  insp key surface="$W" key=Return >/dev/null; settle
}

# The search finds two devices: the section shows both, each with its press.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-found.json" --fake-log="$FAKE_LOG"
start_search
expect_text "the search shows the section of the found devices" "$W" "found"
expect_text "the found device is named" "$W" "Headset"
expect_text "the device with a long name is named in full in the tree" "$W" "$LONG"
expect_text "each found device has its press to pair" "$W" "pair"
expect_eq "the found devices have their own row, one under the other" \
  "$(insp --json find surface="$W" type=Text | grep -o '"text":"pair"' | wc -l | tr -d ' ')" "2"

# By the keyboard: from the switch of the search, three Downs reach the first found device; Enter pairs it.
for i in 1 2 3; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=Return >/dev/null; settle
expect_in "Enter on a found device pairs it by the keyboard" "$(sent)" '"method":"Pair"'
expect_in "the pairing is sent for the found device" "$(sent)" "dev_FF"
stop_shell

# By the mouse: the press of the device with the long name pairs it.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-found.json" --fake-log="$FAKE_LOG"
start_search
insp click surface="$W" node="#bluetooth.found:/org/bluez/hci0/dev_GG-0-press" >/dev/null; settle
expect_in "a click on the press of the long device pairs it" "$(sent)" "dev_GG"
if [ -n "$PICTURES" ]; then
  insp window surface="$W" action=resize width=860 height=640 >/dev/null; settle
  insp screenshot surface="$W" --out "$PICTURES/bluetooth-found-860.png" >/dev/null
fi
stop_shell

# A connect that BlueZ does not answer: the row says connecting while it works, and keeps saying it.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-hang.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
for i in 1 2 3 4 5; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=Return >/dev/null; settle
expect_in "the connect is sent" "$(sent)" '"method":"Connect"'
expect_text "the row says connecting while BlueZ does not answer" "$W" "connecting"
insp clock.advance by=20000 >/dev/null; settle
expect_text "the row still says connecting after a long wait" "$W" "connecting"
stop_shell

finish "the Bluetooth page while it searches: found devices, pairing, and a connect that hangs"
