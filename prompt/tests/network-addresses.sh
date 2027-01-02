#!/usr/bin/env bash
# The addresses of the active connection on the network page: automatic, or by hand with the address, the router, the DNS servers
# and the routes. The fields are checked while they are typed, with the reason at the field. "apply" makes a trial: "keep" keeps it,
# "go back" and the end of the seconds bring the old addresses back. The call `network address` does the same by hand.
source "$(dirname "$0")/lib.sh"

export XDG_STATE_HOME="$TMP/state"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w1=$(settings_window)

# The active connection's fold holds the section, closed: its note says automatic.
insp click surface="$w1" node=#network.saved-0-fold >/dev/null; settle
expect_node "the joined network has the addresses section" "$w1" network.addresses-fold
expect_text "the section says it is automatic" "$w1" "automatic"
expect_no_node "the fields are closed" "$w1" network.addr-address-value

# Opened: the method is a choice; by hand shows the four fields.
insp click surface="$w1" node=#network.addresses-fold >/dev/null; settle
expect_node "the method is a choice" "$w1" network.addr-method-choice
insp click surface="$w1" node=#network.addr-method-choice >/dev/null; settle
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp click surface="$P" node=#network.addr-method-choice-list-list-rows-1 >/dev/null; settle
expect_node "by hand shows the address field" "$w1" network.addr-address-value
expect_node "by hand shows the router field" "$w1" network.addr-router-value
expect_node "by hand shows the dns field" "$w1" network.addr-dns-value
expect_node "by hand shows the routes field" "$w1" network.addr-routes-value
# A field that is not right says why, at the field; the trial is not started for it.
insp click surface="$w1" node=#network.addr-address-value >/dev/null; settle
insp type surface="$w1" text="999.1.1.1/24" >/dev/null; settle
insp key surface="$w1" key=Return >/dev/null; settle
expect_text "the address says why it is not right" "$w1" "IPv4 address 1: 999.1.1.1 is not an IPv4 address"
insp click surface="$w1" node=#network.addr-apply-0-press >/dev/null; settle
expect_not_in "a wrong field starts no trial" "$(fake_log dbus Update)" "999.1.1.1"
expect_no_text "a wrong field shows no trial" "$w1" "keep these addresses?"

# choose_by_hand: the method is by hand. The fake keeps the automatic profile it was given, so after a trial's end the section
# reads automatic again, and its fields are chosen again, as the user would.
choose_by_hand() {
  insp click surface="$w1" node=#network.addr-method-choice >/dev/null; settle
  local popup
  popup=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
  insp click surface="$popup" node=#network.addr-method-choice-list-list-rows-1 >/dev/null; settle
}

# set_address TEXT: the address field gets TEXT, in place of what it holds.
set_address() {
  choose_by_hand
  insp click surface="$w1" node=#network.addr-address-value >/dev/null; settle
  insp key surface="$w1" key=a mods=ctrl >/dev/null; settle
  insp key surface="$w1" key=BackSpace >/dev/null; settle
  insp type surface="$w1" text="$1" >/dev/null; settle
  insp key surface="$w1" key=Return >/dev/null; settle
}

# The right fields: apply starts the trial, which asks to keep, and counts the seconds down.
set_address "192.168.1.50/24"
insp click surface="$w1" node=#network.addr-router-value >/dev/null; settle
insp type surface="$w1" text="192.168.1.1" >/dev/null; settle
insp key surface="$w1" key=Return >/dev/null; settle
insp click surface="$w1" node=#network.addr-dns-value >/dev/null; settle
insp type surface="$w1" text="1.1.1.1" >/dev/null; settle
insp key surface="$w1" key=Return >/dev/null; settle
insp click surface="$w1" node=#network.addr-apply-0-press >/dev/null; settle
expect_in "apply sends the new address" "$(fake_log dbus Update)" "192.168.1.50"
expect_text "the trial asks to keep the addresses" "$w1" "keep these addresses?"
expect_text "the trial says how long it waits" "$w1" "back in 15 s"
insp clock.advance by=5000 >/dev/null; settle
expect_text "the seconds count down" "$w1" "back in 10 s"

# Keep: the addresses stay, the question is gone, and nothing is sent again.
updates=$(fake_log dbus Update | wc -l)
insp click surface="$w1" node=#network.addr-trial-0-press >/dev/null; settle
expect_no_text "keep ends the question" "$w1" "keep these addresses?"
expect_eq "keep sends no change" "$(fake_log dbus Update | wc -l)" "$updates"

# Go back: the change of the trial is taken back at once.
set_address "192.168.1.60/24"
insp click surface="$w1" node=#network.addr-apply-0-press >/dev/null; settle
insp clock.advance by=1000 >/dev/null; settle
insp click surface="$w1" node=#network.addr-trial-1-press >/dev/null; settle
expect_no_text "go back ends the question" "$w1" "keep these addresses?"
expect_eq "the way back sends the old addresses" "$(fake_log dbus Update | tail -1 | grep -c 192.168.1.60)" "0"

# No answer: after the seconds the trial goes back by itself.
set_address "192.168.1.70/24"
insp click surface="$w1" node=#network.addr-apply-0-press >/dev/null; settle
expect_text "the trial is asked for" "$w1" "keep these addresses?"
insp clock.advance by=16000 >/dev/null; settle
expect_no_text "the question goes when the seconds are over" "$w1" "keep these addresses?"
expect_eq "the seconds over send the old addresses" "$(fake_log dbus Update | tail -1 | grep -c 192.168.1.70)" "0"

# Closing the settings window takes a trial back, as "go back" does.
set_address "192.168.1.75/24"
insp click surface="$w1" node=#network.addr-apply-0-press >/dev/null; settle
expect_text "the trial runs before the window closes" "$w1" "keep these addresses?"
settings_call settings close >/dev/null 2>&1; settle
expect_eq "closing the window sends the old addresses" "$(fake_log dbus Update | tail -1 | grep -c 192.168.1.75)" "0"
stop_shell

# By the call: the addresses by hand, as a trial; a field that is not right is an error.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w2=$(settings_window)
insp click surface="$w2" node=#network.saved-0-fold >/dev/null; settle
insp click surface="$w2" node=#network.addresses-fold >/dev/null; settle
settings_call network address 192.168.1.80/24 192.168.1.1 1.1.1.1 >/dev/null 2>&1; settle
expect_in "the call sends the address" "$(fake_log dbus Update)" "192.168.1.80"
expect_text "the call starts the trial" "$w2" "keep these addresses?"
stop_shell

# A shell that ends during the countdown keeps the old addresses in a file without secrets; its next start gives them back.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w3=$(settings_window)
insp click surface="$w3" node=#network.saved-0-fold >/dev/null; settle
insp click surface="$w3" node=#network.addresses-fold >/dev/null; settle
settings_call network address 192.168.1.90/24 "" "" >/dev/null 2>&1; settle
expect_in "the old addresses are kept in the file during the trial" "$(cat "$XDG_STATE_HOME/kachel/network-trial.json" 2>/dev/null)" "Home"
expect_not_in "the file has no secret of the connection" "$(cat "$XDG_STATE_HOME/kachel/network-trial.json" 2>/dev/null)" "psk"
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
expect_in "the next start gives the old addresses back" "$(fake_log dbus Update)" "Update"
expect_not_in "the old addresses do not hold the new one" "$(fake_log dbus Update | tail -1)" "192.168.1.90"
expect_eq "the file is empty once they are back" "$(cat "$XDG_STATE_HOME/kachel/network-trial.json" 2>/dev/null)" ""
stop_shell

# Without NetworkManager at the start, the old addresses wait in the file and nothing is sent; they are given back once it is there.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call network address 192.168.1.95/24 "" "" >/dev/null 2>&1; settle
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/no-services.json" --fake-log="$TMP/fake-none.jsonl"
insp wait >/dev/null
expect_eq "without NetworkManager nothing is sent" "$(grep -c "\"method\":\"Update\"" "$TMP/fake-none.jsonl" 2>/dev/null; true)" "0"
expect_in "without NetworkManager the old addresses stay in the file" "$(cat "$XDG_STATE_HOME/kachel/network-trial.json" 2>/dev/null)" "Home"
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
expect_eq "with NetworkManager the file is given back and emptied" "$(cat "$XDG_STATE_HOME/kachel/network-trial.json" 2>/dev/null)" ""
stop_shell

finish "the addresses of the active connection"
