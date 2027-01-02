#!/usr/bin/env bash
# The network page of the settings: the saved Wi-Fi networks with "connect by itself" and forget (asked first), the details of
# the connected adapter, and the join of a hidden network (its name, WPA or open, the password with Return).
source "$(dirname "$0")/lib.sh"

SECRET="hidden-pass-5519"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w1=$(settings_window)
expect_text "the page lists the saved networks" "$w1" "saved networks"
expect_text "the connected saved network is named" "$w1" "Home"
# The details are in columns: a dim label in one, the value in the next, and the value of a missing address is none.
expect_text "the address has its label" "$w1" "address"
expect_text "the address is none when there is none" "$w1" "none"
expect_node "the address line has its value" "$w1" network-address-value
# The saved networks are in columns: the state and the actions of each row start at the same place in every row.
expect_node "the second saved network is listed" "$w1" known-1
expect_node "the saved network has its state cell" "$w1" known-0-state
expect_node "the saved network has its actions cell" "$w1" known-0-actions
expect_node "the second saved network has its actions cell" "$w1" known-1-actions
expect_eq "the states of the saved networks line up" "$(bounds_of "$w1" known-0-state | awk '{print $1}')" "$(bounds_of "$w1" known-1-state | awk '{print $1}')"
expect_eq "the actions of the saved networks line up" "$(bounds_of "$w1" known-0-actions | awk '{print $1}')" "$(bounds_of "$w1" known-1-actions | awk '{print $1}')"
expect_text "the saved network connects by itself" "$w1" "connect by itself: on"

# Forget asks first, and keep does nothing.
insp click surface="$w1" node=#known-0-forget >/dev/null; settle
expect_text "forget asks about the name" "$w1" "forget Home?"
insp click surface="$w1" node=#known-0-forget-no >/dev/null; settle
expect_not_in "keep forgets nothing" "$(fake_log dbus Delete)" '"method":"Delete"'

# Forget deletes the saved connections of the name.
insp click surface="$w1" node=#known-0-forget >/dev/null; settle
insp click surface="$w1" node=#known-0-forget-yes >/dev/null; settle
expect_in "forget deletes the saved connection" "$(fake_log dbus Delete)" '"method":"Delete"'

# A hidden network: its name, WPA, and the password with Return.
insp click surface="$w1" node=#hidden-name >/dev/null; settle
insp type surface="$w1" text=Hidden-Cabin >/dev/null; settle
insp click surface="$w1" node=#hidden-password >/dev/null; settle
insp type surface="$w1" text="$SECRET" >/dev/null; settle
expect_not_in "the password is in no tree of the shell" "$(insp --json tree)" "$SECRET"
insp key surface="$w1" key=Return >/dev/null; settle
# The SSID goes to NetworkManager as bytes: "Hidden-Cabin" in base64.
expect_in "the hidden network is joined with its name" "$(fake_log dbus AddAndActivateConnection)" "SGlkZGVuLUNhYmlu"
expect_in "the join of the hidden network carries the password" "$(fake_log dbus AddAndActivateConnection)" "$SECRET"
# The same page by the keyboard alone: Tab takes the keys into the page, Up and Down move over its controls, Enter presses the
# one that has the cursor, and the name and the password of a hidden network are typed in the field that has the cursor.
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
k=$(settings_window)
key() { insp key surface="$k" key="$1" >/dev/null; settle; }
key Tab
key Return
# The first control is "connect by itself": Enter saves the profile with autoconnect off (the fake keeps its own answer).
expect_in "Enter on the first control saves connect by itself as off" "$(fake_log dbus Update)" '"autoconnect"},{"Variant":{"Bool":false}}'
key Down
key Return
expect_text "Down and Enter ask about forgetting the network" "$k" "forget Home?"
key Return
expect_not_in "Enter on keep forgets nothing" "$(fake_log dbus Delete)" '"method":"Delete"'
expect_no_text "keep closes the question" "$k" "forget Home?"
key Down
key Return
key Up
key Return
expect_in "Up and Enter on forget confirm delete the saved connection" "$(fake_log dbus Delete)" '"method":"Delete"'
key End
key Up
insp type surface="$k" text=Hidden-Cabin >/dev/null; settle
expect_in "the name of the hidden network is typed in its field" "$(insp --json find surface="$k" id=hidden-name)" '"text":"Hidden-Cabin"'
key Up
key Return
expect_no_node "open hides the password field" "$k" hidden-password
expect_node "open has the join button" "$k" hidden-join
key Up
key Return
expect_node "WPA brings the password field back" "$k" hidden-password
key Down
key Down
key Down
insp type surface="$k" text="$SECRET" >/dev/null; settle
expect_text "the name is kept while the cursor moves" "$k" "Hidden-Cabin"
key Return
expect_in "Enter in the password joins the hidden network with its name" "$(fake_log dbus AddAndActivateConnection)" "SGlkZGVuLUNhYmlu"
expect_in "and carries the password" "$(fake_log dbus AddAndActivateConnection)" "$SECRET"
finish "the network page of the settings"
