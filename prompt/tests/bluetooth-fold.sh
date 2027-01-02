#!/usr/bin/env bash
# The fold of a paired device on the Bluetooth page: "o" opens it, its rows (trust, rename, forget) stand one step right of the
# device's row, and rename and forget have their one word once: their button, with no label beside it.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
for i in 1 2 3 4; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=o >/dev/null; settle
expect_text "o opens the fold of the keyboard" "$W" "trust"
expect_eq "the trust row stands one step right of its device" \
  "$(awk -v a="$(bounds_of "$W" "bluetooth.trust:/org/bluez/hci0/dev_AA-name" | cut -d' ' -f1)" -v b="$(bounds_of "$W" "bluetooth.device:/org/bluez/hci0/dev_AA-name" | cut -d' ' -f1)" 'BEGIN { print (a - b >= 16) ? "yes" : "no, " (a - b) }')" "yes"
expect_eq "rename is one word: its button, with no label beside it" \
  "$(insp --json find surface="$W" type=Text | grep -o '"text":"rename"' | wc -l | tr -d ' ')" "1"
expect_eq "forget is one word: its button, with no label beside it" \
  "$(insp --json find surface="$W" type=Text | grep -o '"text":"forget"' | wc -l | tr -d ' ')" "1"
stop_shell

finish "the fold of a paired device on the Bluetooth page"
