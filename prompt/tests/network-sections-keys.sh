#!/usr/bin/env bash
# The VPN, hotspot and addresses sections by keyboard alone: Return takes the keys into the page, Down and Up move over the rows,
# Return presses the row (its switch, or its fold), and the fields take the typing. The rows are counted as the page draws them.
source "$(dirname "$0")/lib.sh"

export XDG_STATE_HOME="$TMP/state"
HOTSPOT_SECRET="keys-marker-8812"

# key KEY...: each key, as the keyboard sends it, to the settings window; the page settles after each.
key() { local k; for k in "$@"; do insp key surface="$K" key="$k" >/dev/null; settle; done; }
# down N: N times Down.
down() { local i; for i in $(seq 1 "$1"); do key Down; done; }

# The VPN rows: Return takes the keys in, then the fifth row, the active VPN, is pressed: it goes down.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-vpn.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
K=$(settings_window)
key Return
down 5
key Return
expect_in "Return on the active VPN's row takes it down" "$(fake_log dbus DeactivateConnection)" "ActiveConnection/2"
key Down Return
expect_in "Return on the next VPN's row brings it up" "$(fake_log dbus ActivateConnection)" "/Settings/4"
stop_shell

# The hotspot: its row is after the VPN rows and the import; Return presses its switch, which starts it.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-hotspot.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
K=$(settings_window)
key Return
down 9
key o
expect_text "o opens the hotspot's fold" "$K" "band"
key Down Down s
expect_text "s on the password's row shows the password" "$K" "hide"
key s Return
insp type surface="$K" text="$HOTSPOT_SECRET" >/dev/null; settle
key Return
expect_in "Return in the password starts the hotspot" "$(fake_log dbus AddAndActivateConnection)" "AddAndActivateConnection"
expect_in "the hotspot carries the typed password" "$(fake_log dbus AddAndActivateConnection)" "$HOTSPOT_SECRET"
expect_not_in "the password is in no tree" "$(insp --json tree)" "$HOTSPOT_SECRET"
stop_shell

# The addresses: the joined network's fold, the section with o, the method chosen in its popup, the address typed, and apply
# with Return; the trial's first key, keep, keeps the change.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
K=$(settings_window)
key Return
down 2
key Return
down 4
key o
expect_text "o opens the addresses section" "$K" "method"
down 1
key Return
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; settle
insp key surface="$P" key=Return >/dev/null; settle
expect_node "by hand shows the address field" "$K" network.addr-address-value
down 1
key Return
insp type surface="$K" text="192.168.1.50/24" >/dev/null; settle
key Return
down 4
key Return
expect_in "Return on apply sends the new address" "$(fake_log dbus Update)" "192.168.1.50"
expect_text "the trial asks to keep the addresses" "$K" "keep these addresses?"
down 1
key b
expect_no_text "b on the question brings the old addresses back" "$K" "keep these addresses?"
expect_text "the page shows the old method again" "$K" "automatic"
stop_shell

# Return on the question keeps the new addresses.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-wired.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call network address 10.1.1.9/24 10.1.1.1 1.1.1.1 >/dev/null; settle
settings_call settings open network >/dev/null; settle
K=$(settings_window)
key Return
down 2
key Return
key Down o
expect_text "a trial of a call is asked on the page" "$K" "keep these addresses?"
# The fake keeps its automatic profile: method, apply, then the question.
down 3
key Return
expect_no_text "Return on keep ends the question" "$K" "keep these addresses?"
stop_shell

finish "the VPN, hotspot and addresses sections by keyboard"
