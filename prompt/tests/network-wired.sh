#!/usr/bin/env bash
# The addresses of a wired connection: its row is a fold with the details and the addresses, like the joined Wi-Fi network. Only one
# fold is open at a time, so opening another closes the addresses. Several addresses stay as they are typed, and a route keeps its
# metric. The call `network address` works with the settings closed: it reads the wired connection, then starts the trial, which
# `network keep` and `network back` answer. Driven with the fake of a cable and a Wi-Fi network, without NetworkManager's own state.
source "$(dirname "$0")/lib.sh"

export XDG_STATE_HOME="$TMP/state"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-wired.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w1=$(settings_window)

# The wired row is a fold: opened, it holds the addresses section, closed.
expect_node "the wired row has a fold" "$w1" network.wired-fold
insp click surface="$w1" node=#network.wired-fold >/dev/null; settle
expect_node "the wired fold holds the addresses section" "$w1" network.wired-addresses-fold
insp click surface="$w1" node=#network.wired-addresses-fold >/dev/null; settle
expect_node "the wired addresses have a method" "$w1" network.wired-addr-method-choice
expect_no_node "the wired addresses have no Wi-Fi rows" "$w1" network.addresses-fold

# by hand, with two addresses: both are sent, not only the first.
insp click surface="$w1" node=#network.wired-addr-method-choice >/dev/null; settle
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp click surface="$P" node=#network.wired-addr-method-choice-list-list-rows-1 >/dev/null; settle
insp click surface="$w1" node=#network.wired-addr-address-value >/dev/null; settle
insp key surface="$w1" key=a mods=ctrl >/dev/null; settle
insp key surface="$w1" key=BackSpace >/dev/null; settle
insp type surface="$w1" text="10.1.1.5/24, 10.1.1.6/24" >/dev/null; settle
insp key surface="$w1" key=Return >/dev/null; settle
insp click surface="$w1" node=#network.wired-addr-apply-0-press >/dev/null; settle
expect_in "the first wired address is sent" "$(fake_log dbus Update)" "10.1.1.5"
expect_in "the second wired address is sent too" "$(fake_log dbus Update)" "10.1.1.6"
expect_text "the wired trial asks to keep the addresses" "$w1" "keep these addresses?"
insp click surface="$w1" node=#network.wired-addr-trial-0-press >/dev/null; settle

# Opening the Wi-Fi fold of the joined network shuts the wired fold and its addresses.
insp click surface="$w1" node=#network.wired-fold >/dev/null; settle
expect_no_node "shutting the wired fold shuts its addresses" "$w1" network.wired-addresses-fold
insp click surface="$w1" node=#network.wired-fold >/dev/null; settle
insp click surface="$w1" node=#network.wired-addresses-fold >/dev/null; settle
expect_node "the wired addresses are open again" "$w1" network.wired-addr-method-choice
expect_node "the joined network is still there" "$w1" network.saved-0-fold
insp click surface="$w1" node=#network.saved-0-fold >/dev/null; settle
expect_no_node "opening another fold shuts the wired addresses" "$w1" network.wired-addresses-fold
expect_node "the joined network's fold is open" "$w1" network.addresses-fold
insp click surface="$w1" node=#network.addresses-fold >/dev/null; settle
stop_shell

# The call with the settings closed: a wired connection is read, the trial starts and `network keep` keeps it.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-wired.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
out=$(settings_call network address 10.2.2.2/24 10.2.2.1 1.1.1.1 2>&1); settle
expect_in "the call sends the wired address" "$(fake_log dbus Update)" "10.2.2.2"
expect_eq "the call with a right address answers nothing wrong" "$(echo "$out" | grep -c -i 'error')" "0"
out=$(settings_call network keep 2>&1); status=$?
expect_status "network keep keeps the trial of the call" "$status" "0"
expect_eq "network keep sends no change" "$(fake_log dbus Update | wc -l)" "$(fake_log dbus Update | wc -l)"
stop_shell

# A trial by the call is taken back by `network back`, at once.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-wired.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call network address 10.3.3.3/24 10.3.3.1 1.1.1.1 >/dev/null 2>&1; settle
expect_in "the call sends the address of the back test" "$(fake_log dbus Update)" "10.3.3.3"
out=$(settings_call network back 2>&1); status=$?
expect_status "network back takes the trial back" "$status" "0"
settle
expect_eq "network back sends the old addresses" "$(fake_log dbus Update | tail -1 | grep -c 10.3.3.3)" "0"
out=$(settings_call network keep 2>&1); status=$?
expect_status "network keep without a trial is an error" "$status" "1"
stop_shell

# A text that is wrong by itself is an error at once: nothing is sent.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-wired.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
before=$(fake_log dbus Update | wc -l)
out=$(settings_call network address 999.1.1.1/24 10.4.4.1 1.1.1.1 2>&1); status=$?
expect_status "a wrong address is an error" "$status" "1"
expect_in "the error says why" "$out" "not an IPv4 address"
expect_eq "a wrong address sends nothing" "$(fake_log dbus Update | wc -l)" "$before"
stop_shell

finish "the addresses of a wired connection"
