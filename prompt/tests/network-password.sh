#!/usr/bin/env bash
# The password of a secured network that is not saved: the dialog asks for it, titled with the network's name; a short password
# is refused in words, Return joins with the password, and the password is in no output of the shell, no state and no log
# except the request that carries it to NetworkManager.
source "$(dirname "$0")/lib.sh"

SECRET="rosebud-7731"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
s1=$(stage_of DP-1)

# Office is secured and not saved: a press asks for the password, in a dialog, and joins nothing yet.
insp click surface="$s1" node=#network-items-4 >/dev/null; settle
d1=$(surface_of network-dialog)
expect_in "a press on a secured network not saved opens the password dialog" "$(insp --json find id=network-dialog)" '"id":"network-dialog"'
expect_text "the dialog is titled with the network's name" "$d1" "Office"
expect_not_in "no join is sent before the password" "$(fake_log dbus AddAndActivateConnection)" "AddAndActivateConnection"

# A short password is refused in words, with no call.
insp click surface="$d1" node=#network-password >/dev/null; settle
insp type surface="$d1" text=abc >/dev/null; settle
insp key surface="$d1" key=Return >/dev/null; settle
expect_text "a short password says how long it must be" "$d1" "at least 8 characters"
expect_not_in "a short password is sent to no one" "$(fake_log dbus AddAndActivateConnection)" "AddAndActivateConnection"

# The secret is typed and hidden: the field shows dots, and the secret is in no tree, no state and no log.
insp click surface="$d1" node=#network-password >/dev/null; settle
insp key surface="$d1" key=a mods=ctrl >/dev/null; settle
insp key surface="$d1" key=BackSpace >/dev/null; settle
insp type surface="$d1" text="$SECRET" >/dev/null; settle
expect_in "the field shows dots, not the secret" "$(insp --json find surface="$d1" id=network-password)" "•"
expect_not_in "the secret is not in the tree" "$(insp --json tree)" "$SECRET"
expect_not_in "the secret is in no state" "$(insp --json state.get path=network)" "$SECRET"
expect_not_in "the secret is in no log of the shell" "$(cat "$LOG")" "$SECRET"

# Return joins: the request carries the password, and nothing else holds it.
insp key surface="$d1" key=Return >/dev/null; settle
expect_in "Return sends the join of the network" "$(fake_log dbus AddAndActivateConnection)" 'AddAndActivateConnection'
expect_not_in "the dialog closes when NetworkManager accepts the join" "$(insp --json find id=network-dialog)" '"id":"network-dialog"'
expect_in "the join carries the password to NetworkManager" "$(fake_log dbus AddAndActivateConnection)" "$SECRET"
expect_not_in "the secret is in no other line of the fake log" "$(grep -v AddAndActivateConnection "$FAKE_LOG")" "$SECRET"
expect_not_in "the secret is in no tree after the join" "$(insp --json tree)" "$SECRET"

# Cancel closes the dialog, and the typed text goes with it.
insp click surface="$s1" node=#network-items-4 >/dev/null; settle
d2=$(surface_of network-dialog)
insp click surface="$d2" node=#network-password >/dev/null; settle
insp type surface="$d2" text=again-secret >/dev/null; settle
insp click surface="$d2" node=#network-cancel >/dev/null; settle
expect_not_in "cancel closes the dialog" "$(insp --json find id=network-dialog)" '"id":"network-dialog"'
expect_not_in "the typed text is gone with the dialog" "$(insp --json state.get path=network)" "again-secret"
# Escape closes it too, by the keys alone.
insp click surface="$s1" node=#network-items-4 >/dev/null; settle
d3=$(surface_of network-dialog)
insp key surface="$d3" key=Escape >/dev/null; settle
expect_not_in "Escape closes the dialog" "$(insp --json find id=network-dialog)" '"id":"network-dialog"'
stop_shell

# A join that ends after its dialog was closed does not touch the dialog of another network: NetworkManager never answers here,
# so the join ends by its timeout. (The joining network moves up in the list, so the same row is then another network.)
python3 -I - "$FAKES/network.json" "$TMP/slow.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1])); s = d["services"]["org.freedesktop.NetworkManager"]["objects"]
s["/org/freedesktop/NetworkManager"]["org.freedesktop.NetworkManager"]["methods"]["AddAndActivateConnection"] = {"hangs": True}
s["/org/freedesktop/NetworkManager/AccessPoint/5"]["org.freedesktop.NetworkManager.AccessPoint"]["properties"].update(WpaFlags={"UInt32": 0}, RsnFlags={"UInt32": 256})
json.dump(d, open(sys.argv[2], "w"))
PY
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$TMP/slow.json" --fake-log="$FAKE_LOG"
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
s1=$(stage_of DP-1)
insp click surface="$s1" node=#network-items-4 >/dev/null; settle
d4=$(surface_of network-dialog)
insp type surface="$d4" text="$SECRET" >/dev/null
insp key surface="$d4" key=Return >/dev/null; settle
insp key surface="$d4" key=Return >/dev/null; settle
expect_no_text "a second Return while it joins is no short password" "$d4" "at least 8 characters"
insp key surface="$d4" key=Escape >/dev/null; settle
insp click surface="$s1" node=#network-items-4 >/dev/null; settle
d5=$(surface_of network-dialog)
expect_text "another network asks for its password" "$d5" "Ent"
insp type surface="$d5" text=half-typed >/dev/null
insp clock.advance by=30000 >/dev/null; settle
expect_in "the first join has ended" "$(insp --json state.get path=network)" '"pending":""'
expect_in "the dialog of the other network is still open" "$(insp --json find id=network-dialog)" '"id":"network-dialog"'
expect_in "and keeps what is typed in it" "$(insp --json find surface="$d5" id=network-password)" "••••••••••"
finish "the password dialog and the secret"
