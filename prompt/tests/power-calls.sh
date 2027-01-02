#!/usr/bin/env bash
# The calls of the power page: `kachel call power profile NAME` chooses a profile, and `kachel call power limit on|off` switches the
# charge limit of the battery that has one. An unknown name, a computer without the service, and a limit that only switches are
# answered in words.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-laptop.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/power-laptop.json"
insp wait >/dev/null
out=$(kachel call --socket "$SOCK" power profile performance 2>&1); status=$?
expect_status "a known profile is chosen" "$status" "0"
expect_in "the profile is asked of the service" "$(fake_log dbus Set)" "performance"
out=$(kachel call --socket "$SOCK" power profile sleep 2>&1); status=$?
expect_not_in "an unknown profile is not asked of the service" "$(fake_log dbus Set)" "sleep"
expect_in "an unknown profile is answered in words" "$out" "there is no profile sleep"
out=$(kachel call --socket "$SOCK" power limit on 2>&1); status=$?
expect_status "the limit is switched on" "$status" "0"
expect_in "the limit is asked of UPower" "$(fake_log dbus EnableChargeThreshold)" '"Bool":true'
out=$(kachel call --socket "$SOCK" power limit 80 2>&1); status=$?
expect_in "a threshold cannot be set here, and the answer says so in words" "$out" "the limit is only on or off here"
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-laptop.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/no-services.json"
insp wait >/dev/null
out=$(kachel call --socket "$SOCK" power profile balanced 2>&1)
expect_in "without the profiles service the call says so in words" "$out" "there are no power profiles here"
out=$(kachel call --socket "$SOCK" power limit on 2>&1)
expect_in "without a battery the limit call says so in words" "$out" "no battery has a charge limit"
stop_shell

finish "the calls of the power page: profile and limit, answered in words"
