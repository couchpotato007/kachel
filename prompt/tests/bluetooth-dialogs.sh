#!/usr/bin/env bash
# The questions of Bluetooth, as floating surfaces on the monitor: switching off an adapter with a keyboard on it asks first;
# the forget of a paired device removes it only after its second press; and a pairing that the page starts shows BlueZ's question, which
# Escape refuses.
source "$(dirname "$0")/lib.sh"
sent() { cat "$FAKE_LOG" 2>/dev/null; }
# dialog_of ID: the floating surface (`panel-N`) of the question that has the node ID; empty while it is not shown.
dialog_of() { insp --json find id="$1" | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

# Switching off with a connected keyboard: the question is asked, and nothing is sent until the first button is pressed.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#bluetooth-pill >/dev/null; insp wait >/dev/null
S=$(stage_of DP-1)
insp key surface="$S" key=Return >/dev/null; insp wait >/dev/null
wait_until sh -c "test -n \"\$(insp --json find id=bluetooth-ask-0 | grep -oE 'panel-[0-9]+' | head -1)\""
Q=$(dialog_of bluetooth-ask-0)
expect_node "switching off asks first when a keyboard is connected" "$Q" bluetooth-ask-0
expect_eq "nothing is switched off before the answer" "$(sent | grep -c '"method":"Set"')" "0"
insp click surface="$Q" node=#bluetooth-ask-1 >/dev/null; insp wait >/dev/null
expect_eq "cancel sends nothing to BlueZ" "$(sent | grep -c '"method":"Set"')" "0"
insp key surface="$S" key=Return >/dev/null; insp wait >/dev/null
wait_until sh -c "test -n \"\$(dialog_of bluetooth-ask-0)\""
Q=$(dialog_of bluetooth-ask-0)
insp click surface="$Q" node=#bluetooth-ask-0 >/dev/null; insp wait >/dev/null
expect_in "switch off sends the power of the adapter to BlueZ" "$(sent)" '"method":"Set"'
stop_shell

# The rest of a paired device: `o` opens its trust, rename and forget; trust is a switch, rename asks for the name, and forget asks
# first and removes the device only at the second press.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
for i in 1 2 3 4; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=o >/dev/null; insp wait >/dev/null
expect_text "o opens the rest of a paired device" "$W" "rename"
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "the trust switch takes the trust away from the keyboard" "$(sent)" '"Trusted"'
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
wait_until sh -c "test -n \"\$(dialog_of bluetooth-name)\""
Q=$(dialog_of bluetooth-name)
expect_node "rename asks for the name in its own question" "$Q" bluetooth-name
insp type surface="$Q" text=Keys >/dev/null; insp wait >/dev/null
insp key surface="$Q" key=Return >/dev/null; insp wait >/dev/null
expect_in "a rename sends the new name as the alias" "$(sent)" '"Alias"'
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_text "forget asks first" "$W" "really?"
expect_eq "nothing is removed before the answer" "$(sent | grep -c 'RemoveDevice')" "0"
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "the second press removes the device" "$(sent)" '"method":"RemoveDevice"'
stop_shell

# A device that is not ours asks to pair: the page lets devices pair, BlueZ's confirmation of the code is shown as a question,
# and Escape refuses it. (A pairing that the page starts is not shown headless: the fake answers BlueZ's Pair at once, so
# BlueZ never asks the agent; see FINDINGS.)
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-pairing.json"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
press() { insp key surface="$W" key="$1" >/dev/null; insp wait >/dev/null; }
press Return
press Down; press Down; press Return
expect_in "letting devices pair registers the agent with BlueZ" "$(sent)" '"method":"RegisterAgent"'
# The fake's clock runs the fake's events: BlueZ asks the agent for the code once the page has let devices pair.
insp clock.advance by=4000 >/dev/null 2>&1; insp wait >/dev/null
wait_until sh -c "test -n \"\$(dialog_of bluetooth-pair-0)\""
P=$(dialog_of bluetooth-pair-0)
expect_node "the confirmation of a device that is not ours is a question" "$P" bluetooth-pair-0
insp key surface="$P" key=Escape >/dev/null; insp wait >/dev/null
wait_until sh -c "test -z \"\$(dialog_of bluetooth-pair-0)\""
expect_eq "Escape refuses the pairing and the question is gone" "$(dialog_of bluetooth-pair-0)" ""
stop_shell

finish "the Bluetooth questions: the switch-off guard, the menu of a device and a pairing"
