#!/usr/bin/env bash
# Keep awake over a restart of logind: the inhibitor goes with the service, and it is asked for again when logind is back, as the
# tile still says on.
source "$(dirname "$0")/lib.sh"

python3 - "$FAKES/control-dbus.json" "$TMP/login.json" <<'PY'
import json, sys
fake = json.load(open(sys.argv[1]))
fake["events"] = [{"after_ms": 2000, "stop": "org.freedesktop.login1"}, {"after_ms": 4000, "start": "org.freedesktop.login1"}]
json.dump(fake, open(sys.argv[2], "w"))
PY
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$TMP/login.json"
insp wait >/dev/null
settings_call control toggle keep-awake >/dev/null; settle
expect_eq "logind is asked once" "$(fake_log dbus Inhibit | grep -c '"Str":"idle"')" "1"
insp clock.advance by=2500 >/dev/null; settle
insp clock.advance by=2500 >/dev/null; settle
expect_eq "logind is asked again when it is back" "$(fake_log dbus Inhibit | grep -c '"Str":"idle"')" "2"
expect_in "keep awake is still on" "$(insp --json state.get path=idle)" '"awake":true'

finish "keep awake over a restart of logind"
