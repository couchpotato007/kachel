#!/usr/bin/env bash
# The times of the idle stages survive a restart of the shell: a time changed on the power page is written to the file
# `idle` of the user, and a new run of the shell shows it. The fake file system keeps no writes, so the next run reads
# the text of the last write, as the launcher's test does.
source "$(dirname "$0")/lib.sh"

SETTINGS="$TMP/fs/home/user/.config/idle/settings.json"
mkdir -p "$(dirname "$SETTINGS")"
printf '{}' > "$SETTINGS"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null
insp key surface="$W" key=Return >/dev/null
insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "the changed time is shown" "$(insp find surface="$W" type=Text)" "10 min"
stop_shell

python3 - "$FAKE_LOG" "$SETTINGS" <<'PY'
import json, sys
text = None
for line in open(sys.argv[1]):
    try:
        write = json.loads(line).get("WriteFile")
    except ValueError:
        continue
    if write and write["path"].endswith("idle/settings.json"):
        text = write["text"]
if text is not None:
    open(sys.argv[2], "w").write(text)
PY
expect_in "the run wrote the time to the file of the user" "$(cat "$SETTINGS")" 'mains_dim": 10'

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_in "after a restart the time is still 10 min" "$(insp find surface="$W" type=Text)" "10 min"
stop_shell

finish "the times of the idle stages survive a restart"
