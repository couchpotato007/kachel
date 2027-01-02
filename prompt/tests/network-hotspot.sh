#!/usr/bin/env bash
# The hotspot section of the network page: a switch; closed below it, the name, the password (hidden, an eye shows it) and the
# band. A hotspot that would end the Wi-Fi connection says so in its note before it is switched on. A short password is refused in
# words, with no call. The password is in no output, state or log of the shell except the request that carries it to NetworkManager.
source "$(dirname "$0")/lib.sh"

SECRET="hotspot-marker-3305"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-hotspot.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w1=$(settings_window)

# The switch, and the note before it: the Wi-Fi connection Home would end.
expect_node "the hotspot has its switch" "$w1" network.hotspot-switch
expect_text "the hotspot says that it ends the connection" "$w1" "ends the connection to Home"
expect_no_text "the fields stay closed" "$w1" "band"

# Closed below the switch: the name (Kachel), the password and the band.
insp click surface="$w1" node=#network.hotspot-fold >/dev/null; settle
expect_text "the name is suggested" "$w1" "Kachel"
expect_node "the password is a field" "$w1" hotspot-password-value
expect_text "the band is a choice" "$w1" "any band"
expect_node "the password has its eye" "$w1" network.hotspot-password-1-press

# The password is typed: while the field has the keys, no tree, no state and no log shows it.
insp click surface="$w1" node=#hotspot-password-value >/dev/null; settle
insp type surface="$w1" text="$SECRET" >/dev/null; settle
expect_not_in "the password is not in the tree" "$(insp --json tree)" "$SECRET"
expect_not_in "the password is in no state" "$(insp --json state.get path=network)" "$SECRET"
expect_not_in "the password is in no log of the shell" "$(cat "$LOG")" "$SECRET"

# The eye shows it, and shuts again.
insp click surface="$w1" node=#network.hotspot-password-1-press >/dev/null; settle
expect_in "the eye shows the password" "$(insp --json tree)" "$SECRET"
insp click surface="$w1" node=#network.hotspot-password-1-press >/dev/null; settle
expect_not_in "the eye hides it again" "$(insp --json tree)" "$SECRET"

# A short password is refused in words, with no call (the field still has the keys: it is the one that was typed in).
insp click surface="$w1" node=#hotspot-password >/dev/null; settle
insp key surface="$w1" key=a mods=ctrl >/dev/null; settle
insp key surface="$w1" key=BackSpace >/dev/null; settle
insp type surface="$w1" text=abc >/dev/null; settle
insp key surface="$w1" key=Return >/dev/null; settle
expect_text "a short password says how long it must be" "$w1" "at least 8 characters"
expect_not_in "a short password makes no call" "$(fake_log dbus AddAndActivateConnection)" "AddAndActivateConnection"

# Return with the long password starts the hotspot, with its name and the password; the state keeps nothing of it.
insp click surface="$w1" node=#hotspot-password-value >/dev/null; settle
insp key surface="$w1" key=a mods=ctrl >/dev/null; settle
insp key surface="$w1" key=BackSpace >/dev/null; settle
insp type surface="$w1" text="$SECRET" >/dev/null; settle
insp key surface="$w1" key=Return >/dev/null; settle
expect_in "Return adds and activates the hotspot" "$(fake_log dbus AddAndActivateConnection)" "AddAndActivateConnection"
expect_in "the hotspot carries its name" "$(fake_log dbus AddAndActivateConnection)" "Kachel"
expect_in "the hotspot carries the password to NetworkManager" "$(fake_log dbus AddAndActivateConnection)" "$SECRET"
expect_not_in "the password is in no other line of the fake log" "$(grep -v AddAndActivateConnection "$FAKE_LOG")" "$SECRET"
expect_not_in "the password is in no state after the hotspot starts" "$(insp --json state.get path=network)" "$SECRET"
expect_not_in "the password is in no log after the hotspot starts" "$(cat "$LOG")" "$SECRET"
stop_shell

# By the call: the hotspot starts with the name and the password that the page has typed.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-hotspot.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w3=$(settings_window)
insp click surface="$w3" node=#network.hotspot-fold >/dev/null; settle
insp click surface="$w3" node=#hotspot-password-value >/dev/null; settle
insp type surface="$w3" text="$SECRET" >/dev/null; settle
settings_call network hotspot >/dev/null 2>&1; settle
expect_in "the call starts the hotspot" "$(fake_log dbus AddAndActivateConnection)" "AddAndActivateConnection"
expect_in "the call carries the typed password" "$(fake_log dbus AddAndActivateConnection)" "$SECRET"
stop_shell

# Without the permission to share, the row says why, and has no switch.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w2=$(settings_window)
expect_no_node "a computer that cannot share has no hotspot switch" "$w2" network.hotspot-switch
expect_text "the reason shows in the row" "$w2" "the adapter is not read yet"
stop_shell

finish "the hotspot section of the network page"
