#!/usr/bin/env bash
# The power profile of the settings: a click opens the choice, the keys move to another profile and Enter chooses it, and the
# service is asked to set it (the fake logs the Set). A refusal of the service is shown in the row, in words.
source "$(dirname "$0")/lib.sh"

popup() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/power-laptop.json"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#power.profile-choice >/dev/null; insp wait >/dev/null
P=$(popup)
expect_eq "a click on the profile opens its list" "$([ -n "$P" ] && echo yes)" "yes"
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "Down and Enter choose the next profile, performance" "$(fake_log dbus Set)" "performance"
stop_shell

# The service refuses: the answer is the row's note, in words; the profile in use stays.
REFUSED="$TMP/power-profile-refused.json"
python3 - "$FAKES/power-laptop.json" "$REFUSED" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["services"]["org.freedesktop.UPower.PowerProfiles"]["objects"]["/org/freedesktop/UPower/PowerProfiles"]["org.freedesktop.DBus.Properties"] = {
  "methods": {"Set": {"error": {"name": "org.freedesktop.UPower.Error.Failed", "message": "the profiles service refused the change"}}}}
json.dump(d, open(sys.argv[2], "w"))
PY
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$REFUSED"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#power.profile-choice >/dev/null; insp wait >/dev/null
P=$(popup)
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "the refusal is shown in the row of the profile" "$(insp find surface="$W" type=Text)" "the profiles service refused the change"
stop_shell

finish "the profile is chosen by the keys and the service; a refusal is shown in its row"
