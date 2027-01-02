#!/usr/bin/env bash
# The VPN section of the network page: one row for each saved VPN with its switch, and "remove" behind its fold (asked first);
# "import" takes the path of a WireGuard file and adds its connection without activating it. The bar shows a lock while a VPN is
# active. By mouse and by keyboard; the key of the WireGuard file is a marker and is in no output, state or log of the shell.
source "$(dirname "$0")/lib.sh"

KEY="dnBua2V5LW1hcmtlci00NDcxLS0tLS0tLS0tLS0tLS0="  # a 32-byte key of the marker words; the file needs its base64 form
FILE="$TMP/Cabin.conf"
printf '[Interface]\nPrivateKey = %s\nAddress = 10.8.0.2/24\n\n[Peer]\nPublicKey = cGVlci1tYXJrZXItMDA0Mi0tLS0tLS0tLS0tLS0tLS0=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 203.0.113.7:51820\n' "$KEY" > "$FILE"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-vpn.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w1=$(settings_window)

# The bar has a lock while a VPN is active (Work is active in the fake), and none on a machine without one.
expect_node "the bar shows a lock while a VPN is active" bar-DP-1 network-vpn

# Both saved VPNs are rows: the active one with its switch on, the other one off.
expect_text "the active VPN is a row" "$w1" "Work"
expect_text "the other VPN is a row" "$w1" "Lab"
expect_node "a VPN row has its switch" "$w1" network.vpn-1-switch

# The switch turns a VPN on (its saved connection is activated) and off (its active connection is deactivated).
insp click surface="$w1" node=#network.vpn-1-switch >/dev/null; settle
expect_in "the switch activates the saved connection of the VPN" "$(fake_log dbus ActivateConnection)" "/Settings/4"
insp click surface="$w1" node=#network.vpn-0-switch >/dev/null; settle
expect_in "the switch of an active VPN deactivates it" "$(fake_log dbus DeactivateConnection)" "ActiveConnection/2"

# Remove is behind the fold of the row and asks first; the second press deletes the saved connection.
insp click surface="$w1" node=#network.vpn-0-fold >/dev/null; settle
insp click surface="$w1" node=#network.vpn-remove-0 >/dev/null; settle
expect_text "remove asks first" "$w1" "really?"
expect_not_in "asking removes nothing" "$(fake_log dbus Delete)" "Delete"
insp click surface="$w1" node=#network.vpn-remove-0 >/dev/null; settle
expect_in "the second press removes the VPN" "$(fake_log dbus Delete)" "Delete"
expect_not_in "the removal does not touch the other VPN" "$(fake_log dbus Delete)" "/Settings/4"

# Import: the path of the file goes in the field, and the press adds the connection (named by the file) without activating it.
insp click surface="$w1" node=#vpn-path-value >/dev/null; settle
insp type surface="$w1" text="$FILE" >/dev/null; settle
expect_not_in "the key is not in the tree" "$(insp --json tree)" "$KEY"
insp click surface="$w1" node=#network.vpn-path-1-press >/dev/null; settle
expect_in "the import adds the connection" "$(fake_log dbus AddConnection)" "Cabin"
expect_not_in "the import activates nothing" "$(fake_log dbus ActivateConnection)" "Cabin"
expect_not_in "the key is in no line of the fake log but the request that carries it" "$(grep -v AddConnection "$FAKE_LOG")" "$KEY"
expect_not_in "the key is in no state" "$(insp --json state.get path=network)" "$KEY"
expect_not_in "the key is in no log of the shell" "$(cat "$LOG")" "$KEY"
# Return in the path field imports too, by the keys alone.
n=$(fake_log dbus AddConnection | wc -l)
insp click surface="$w1" node=#vpn-path >/dev/null; settle
insp type surface="$w1" text="$FILE" >/dev/null; settle
insp key surface="$w1" key=Return >/dev/null; settle
expect_eq "Return in the path field imports" "$(fake_log dbus AddConnection | wc -l)" "$((n+1))"
stop_shell

# By the call: the VPN is switched by its name.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-vpn.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call network vpn Lab >/dev/null 2>&1; settle
expect_in "the call activates the VPN" "$(fake_log dbus ActivateConnection)" "/Settings/4"
expect_not_in "a call with no such VPN activates nothing" "$(settings_call network vpn Nope 2>&1)" "ok"
stop_shell

# The control center has a VPN tile: its line names the active VPN, and a press takes it down.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-vpn.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#control-pill >/dev/null; settle
c1=$(stage_of DP-1)
expect_node "the control center has the vpn tile" "$c1" tile-vpn
expect_text "the tile names the active VPN" "$c1" "Work"
insp click surface="$c1" node=#tile-vpn >/dev/null; settle
expect_in "a press of the tile takes the active VPN down" "$(fake_log dbus DeactivateConnection)" "ActiveConnection/2"
stop_shell

# A machine without a VPN shows no lock, no VPN tile and no VPN rows.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
expect_no_node "no lock without a VPN" bar-DP-1 network-vpn
insp click surface=bar-DP-1 node=#control-pill >/dev/null; settle
expect_no_node "no vpn tile without a VPN" "$(stage_of DP-1)" tile-vpn
stop_shell

finish "the VPN section of the network page"
