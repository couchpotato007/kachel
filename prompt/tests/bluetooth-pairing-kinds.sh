#!/usr/bin/env bash
# Each kind of pairing that BlueZ asks for is a question of the shell: a code to confirm and an allow (two buttons, the first
# says yes), a code to show (only a refusal), and a PIN or a passkey that the user types: a PIN that is empty is refused in
# words, and a code that is typed goes back to BlueZ. The device asks while the page lets devices pair.
source "$(dirname "$0")/lib.sh"
sent() { cat "$FAKE_LOG" 2>/dev/null; }
# dialog_of ID: the floating surface (`panel-N`) of the question that has the node ID; empty while it is not shown.
dialog_of() { insp --json find id="$1" | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

# ask KIND: starts the shell with the fake of the kind, lets devices pair on the page, and waits for the question; Q is its surface.
ask() {
  start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-$1.json"
  insp wait >/dev/null
  settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window)
  insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
  for i in 1 2 3; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
  insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
  insp clock.advance by=4000 >/dev/null 2>&1; insp wait >/dev/null
  wait_until sh -c "insp --json find id=bluetooth-pair-0 | grep -q panel- || insp --json find id=bluetooth-code | grep -q panel-" 2>/dev/null
  Q=$(dialog_of bluetooth-pair-0)
  [ -z "$Q" ] && Q=$(dialog_of bluetooth-code)
}

# A code to confirm: the first button says yes, and BlueZ is answered.
ask pairing
expect_node "a code to confirm has a yes and a no" "$Q" bluetooth-pair-1
insp click surface="$Q" node=#bluetooth-pair-0 >/dev/null; insp wait >/dev/null
wait_until sh -c "test -z \"\$(dialog_of bluetooth-pair-0)\""
expect_eq "yes closes the question" "$(dialog_of bluetooth-pair-0)" ""
stop_shell

# An allow: the same two buttons, and the refusal is answered to BlueZ.
ask allow
expect_node "an allow has a yes and a no" "$Q" bluetooth-pair-1
insp click surface="$Q" node=#bluetooth-pair-1 >/dev/null; insp wait >/dev/null
wait_until sh -c "test -z \"\$(dialog_of bluetooth-pair-0)\""
expect_eq "no closes the question" "$(dialog_of bluetooth-pair-0)" ""
stop_shell

# A code that the device shows: the question has no yes, only the refusal.
ask display
expect_node "a code that the device shows is a question with the refusal only" "$Q" bluetooth-pair-0
expect_no_node "a code that the device shows has no yes" "$Q" bluetooth-pair-1
insp click surface="$Q" node=#bluetooth-pair-0 >/dev/null; insp wait >/dev/null
wait_until sh -c "test -z \"\$(dialog_of bluetooth-pair-0)\""
expect_eq "the refusal closes the question" "$(dialog_of bluetooth-pair-0)" ""
stop_shell

# A code that was not sent is forgotten with its question: the next one starts empty.
ask pin
insp click surface="$Q" node=#bluetooth-pair-send >/dev/null; insp wait >/dev/null
insp click surface="$Q" node=#bluetooth-code >/dev/null; insp wait >/dev/null
insp type surface="$Q" text=98 >/dev/null; insp wait >/dev/null
insp key surface="$Q" key=Escape >/dev/null; settle
wait_until sh -c "test -z \"\$(dialog_of bluetooth-code)\""
expect_eq "Escape closes the question of a code" "$(dialog_of bluetooth-code)" ""
expect_eq "the code that was typed is forgotten" "$(value_of bluetooth code_text)" '""'
expect_eq "and so are the words of its error" "$(value_of bluetooth code_error)" '""'
stop_shell

# A PIN to type: an empty PIN is refused in words and the question stays; a typed PIN goes back to BlueZ.
ask pin
expect_node "a PIN to type is a field" "$Q" bluetooth-code
insp click surface="$Q" node=#bluetooth-pair-send >/dev/null; insp wait >/dev/null
expect_text "an empty PIN says how long it is" "$Q" "a PIN has 1 to 16 characters"
insp click surface="$Q" node=#bluetooth-code >/dev/null; insp wait >/dev/null
insp type surface="$Q" text=1234 >/dev/null; insp wait >/dev/null
insp key surface="$Q" key=Return >/dev/null; insp wait >/dev/null
wait_until sh -c "test -z \"\$(dialog_of bluetooth-code)\""
expect_eq "a typed PIN closes the question" "$(dialog_of bluetooth-code)" ""
expect_in "the PIN goes back to BlueZ" "$(sent)" '1234'
stop_shell

# A passkey to type: the same field, and a passkey is up to six digits.
ask passkey
expect_node "a passkey to type is a field" "$Q" bluetooth-code
insp click surface="$Q" node=#bluetooth-code >/dev/null; insp wait >/dev/null
insp type surface="$Q" text=1234567 >/dev/null; insp wait >/dev/null
insp click surface="$Q" node=#bluetooth-pair-send >/dev/null; insp wait >/dev/null
expect_text "a passkey of seven digits is refused in words" "$Q" "a passkey is up to 6 digits"
stop_shell

finish "the kinds of pairing: confirm, allow, show, a PIN and a passkey"
