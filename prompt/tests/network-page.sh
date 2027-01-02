#!/usr/bin/env bash
# The network page of the settings, as rows: the Wi-Fi switch, the saved networks (the joined one first, with its signal, and its
# details in its fold when the adapter has them), "connects by itself" as a switch, forget (asked first, taken back after a
# while), and the hidden network's join (its name, WPA or open, the password with Return). Driven by the mouse and by the keyboard.
source "$(dirname "$0")/lib.sh"

SECRET="hidden-pass-5519"
SSID64="SGlkZGVuLUNhYmlu"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w1=$(settings_window)

# The rows: the Wi-Fi switch, then the joined network with its signal, the other saved one and the closed hidden network.
expect_node "the Wi-Fi switch is a row" "$w1" network.wifi-switch
expect_text "the saved networks are a section" "$w1" "networks"
expect_text "the joined network is named" "$w1" "Home"
expect_text "the joined network says it is connected, with its signal" "$w1" "connected, 81 %"
# The closed row has its name, its note and its fold arrow: "connects by itself" is a switch inside the fold, not on the row.
expect_no_node "a closed row has no switch" "$w1" network.saved-0-auto-switch
expect_no_node "the other closed row has no switch either" "$w1" network.saved-1-auto-switch
expect_text "the hidden network is a closed row" "$w1" "hidden network"
expect_no_text "the details stay closed" "$w1" "speed"

# The fold of the joined network opens its details and forget. The fake has no address: its row is left out. Forget asks first,
# and the question is taken back by itself.
insp click surface="$w1" node=#network.saved-0-fold >/dev/null; settle
expect_node "the fold has the switch connects by itself first" "$w1" network.saved-0-auto-switch
expect_text "the switch has its label" "$w1" "connects by itself"
expect_text "the fold of the joined network shows its speed" "$w1" "speed"
# The rows of a fold stand one step right of their row.
expect_eq "the rows of the fold are indented against their row" \
  "$(awk -v a="$(bounds_of "$w1" network.saved-0-auto-name | cut -d' ' -f1)" -v b="$(bounds_of "$w1" network.saved-0-name | cut -d' ' -f1)" 'BEGIN { print (a - b >= 16) ? "yes" : "no, " (a - b) }')" "yes"
expect_text "the fold of the joined network shows its band" "$w1" "band"
expect_no_text "a missing address has no row" "$w1" "address"
expect_eq "the forget row has no label beside its button: forget is one word" \
  "$(insp --json find surface="$w1" type=Text | grep -o '"text":"forget"' | wc -l | tr -d ' ')" "1"
insp click surface="$w1" node=#network.forget-0 >/dev/null; settle
expect_text "forget asks first" "$w1" "really?"
expect_not_in "asking forgets nothing" "$(fake_log dbus Delete)" '"method":"Delete"'
insp clock.advance by=5000 >/dev/null; settle
expect_no_text "the question is taken back after theme.ask_wait" "$w1" "really?"
expect_not_in "a question that is taken back forgets nothing" "$(fake_log dbus Delete)" '"method":"Delete"'

# The other saved network has no details, and its fold shuts the one of the joined network: only one fold is open at a time.
insp click surface="$w1" node=#network.saved-1-fold >/dev/null; settle
expect_no_text "a network that is not joined has no details" "$w1" "speed"
expect_node "a network that is not joined has its switch in its fold" "$w1" network.saved-1-auto-switch
expect_no_text "the fold of the joined network is shut" "$w1" "band"

# Forget deletes the saved connections of the name, asked twice.
insp click surface="$w1" node=#network.forget-1 >/dev/null; settle
insp click surface="$w1" node=#network.forget-1 >/dev/null; settle
expect_in "forget deletes the saved connection" "$(fake_log dbus Delete)" '"method":"Delete"'

# A hidden network: its fold, its name, WPA (the default), and the password with Return.
insp click surface="$w1" node=#network.hidden-fold >/dev/null; settle
insp click surface="$w1" node=#hidden-name-value >/dev/null; settle
insp type surface="$w1" text=Hidden-Cabin >/dev/null; settle
insp click surface="$w1" node=#hidden-password-value >/dev/null; settle
insp type surface="$w1" text="$SECRET" >/dev/null; settle
expect_not_in "the password is in no tree of the shell" "$(insp --json tree)" "$SECRET"
insp key surface="$w1" key=Return >/dev/null; settle
expect_in "the hidden network is joined with its name" "$(fake_log dbus AddAndActivateConnection)" "$SSID64"
expect_in "the join of the hidden network carries the password" "$(fake_log dbus AddAndActivateConnection)" "$SECRET"
stop_shell

# The details of an adapter that has them: its address, gateway and dns have rows, with the values of the adapter.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-addr.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w2=$(settings_window)
insp click surface="$w2" node=#network.saved-0-fold >/dev/null; settle
expect_text "the address of the adapter has its row" "$w2" "address"
expect_text "the address is shown with its prefix" "$w2" "192.168.1.5/24"
expect_text "the gateway is shown" "$w2" "192.168.1.1"
expect_text "the dns has its row" "$w2" "dns"
stop_shell

# The same page by the keyboard alone: Return takes the keys into the page, Down and Up move over the rows, Return opens the fold
# of a row (or presses its switch, inside a fold), and "o" opens and shuts the fold of a saved network.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
k=$(settings_window)
key() { insp key surface="$k" key="$1" >/dev/null; settle; }
key Return
key Down
key Down
key Return
expect_text "Return on the joined network's row opens its fold" "$k" "speed"
key Down
key Return
expect_in "Return on connect by itself turns it off" "$(fake_log dbus Update)" '"autoconnect"},{"Variant":{"Bool":false}}'
key Up
key o
expect_no_text "o shuts the fold again" "$k" "speed"
key o
key Down
key Down
key Down
key Down
key Down
key Return
expect_text "Return on forget asks first" "$k" "really?"
key Return
expect_in "the second Return forgets the joined network" "$(fake_log dbus Delete)" '"method":"Delete"'
stop_shell

finish "the network page of the settings"
