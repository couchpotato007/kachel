#!/usr/bin/env bash
# The network at its edges: without NetworkManager the module is left out, without Wi-Fi the panel says there is no network,
# forty networks scroll, a name of 32 characters is in its row, and a network that leaves the range while its dialog is open
# says so in the dialog and joins nothing.
source "$(dirname "$0")/lib.sh"

# Without NetworkManager there is no network in the bar, and its panel has nothing to list.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-none.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
expect_no_node "without NetworkManager the bar has no network module" "bar-DP-1" "network-pill"
settings_call network open >/dev/null; settle
expect_in "without NetworkManager the panel says there is no network here" "$(insp --json find id=network-none)" '"id":"network-none"'
out=$(settings_call network toggle 2>&1); status=$?
expect_status "the toggle without Wi-Fi is a failed call" "$status" "1"
expect_in "the toggle says there is no Wi-Fi here" "$out" "no wi-fi here"
stop_shell

# Without Wi-Fi, a wired adapter is still hardware: the bar has its sign, and the panel has no Wi-Fi row.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-nowifi.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
expect_in "a wired adapter keeps the network module in the bar" "$(insp --json find surface=bar-DP-1 id=network-pill)" '"id":"network-pill"'
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
s1=$(stage_of DP-1)
expect_no_text "without Wi-Fi the panel has no Wi-Fi row" "$s1" "Wi-Fi"
expect_text "without Wi-Fi the panel says there is no network" "$s1" "no network here"
stop_shell

# Forty networks: the panel keeps eight rows in view and scrolls the rest; the last is reached with End.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-many.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
s1=$(stage_of DP-1)
expect_node "the list has its last row" "$s1" "network-items-40"
insp key surface="$s1" key=End >/dev/null; settle
expect_text "End shows the last network" "$s1" "Net34"
stop_shell

# A name of 32 characters is in its row in full; the row cuts it with an ellipsis rather than the panel.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-long.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
s1=$(stage_of DP-1)
expect_text "a long name is in its row" "$s1" "Neighbourhood-Wireless-Extended-"
# The long name takes no room of the others: every row ends inside of the panel, with its note whole.
expect_num "the rows keep the width of the content beside a long name" "$(bounds_of "$s1" network-items | awk '{print $3}')" 372
frame=$(bounds_of "$s1" panel-frame)
for i in 0 1 2 3 4 5 6; do
  expect_num "the note of row $i ends at the padding of its row" \
    "$(awk -v f="$frame" -v n="$(bounds_of "$s1" "network-items-$i-note")" 'BEGIN { split(f, a, " "); split(n, b, " "); print a[1] + a[3] - b[1] - b[3] }')" 28
done
stop_shell

# A network that leaves the range while its dialog is open: the dialog says so, and Return joins nothing.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-vanish.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
s1=$(stage_of DP-1)
insp click surface="$s1" node=#network-items-4 >/dev/null; settle
d1=$(surface_of network-dialog)
insp click surface="$d1" node=#network-password >/dev/null; settle
insp type surface="$d1" text=lantern-pass-88 >/dev/null; settle
insp clock.advance by=2000 >/dev/null; settle
expect_text "the dialog says the network is out of reach" "$d1" "out of reach"
insp key surface="$d1" key=Return >/dev/null; settle
expect_not_in "no join is sent to a network out of reach" "$(fake_log dbus AddAndActivateConnection)" "AddAndActivateConnection"
finish "the network at its edges"
