#!/usr/bin/env bash
# The power page of the settings on a laptop (fake UPower, PowerProfiles and logind): the battery with its time left, its
# details closed and opened by a click, the mouse with its level, the charge limit switched by a click, and a refusal of the
# limit shown in its row. The lid is a choice of its own (kept in its file, see power-buttons.sh), the power key is niri's.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/power-laptop.json"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
T() { insp find surface="$W" type=Text; }
expect_in "the battery shows its percent and its time left" "$(T)" "64 %, 3 h 10 min left"
expect_in "the details are closed at first" "$(T)" "details"
expect_not_in "the health is not shown while the details are closed" "$(T)" "health 92 %"
expect_in "the mouse is listed with its level" "$(T)" "Wireless mouse"
expect_in "the level of the mouse is its percent" "$(T)" "62 %"
expect_in "the profile shows the one in use" "$(T)" "balanced"
expect_in "the power key is niri's" "$(T)" "set by niri"
expect_in "the lid is a choice of its own" "$(T)" "lid"
expect_in "the program that keeps the machine awake is named" "$(T)" "Firefox"
expect_in "and its reason is shown" "$(T)" "playing a video"

insp click surface="$W" node=#power.details-fold >/dev/null; insp wait >/dev/null
expect_in "a click on the details shows the health" "$(T)" "health 92 %"
expect_in "the cycles are shown" "$(T)" "312 cycles"
expect_in "the power in watts is shown" "$(T)" "7.4 W"

insp click surface="$W" node=#power.limit-0-switch >/dev/null; insp wait >/dev/null
expect_in "a click on the limit switch asks UPower to switch the limit on" "$(fake_log dbus EnableChargeThreshold)" "EnableChargeThreshold"
expect_in "the limit row shows the threshold it stops at" "$(T)" "up to 80 %"
stop_shell

# A refusal of UPower is shown in the row of the limit, in words, and the switch keeps the value that UPower reports.
REFUSED="$TMP/power-refused.json"
python3 - "$FAKES/power-laptop.json" "$REFUSED" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["services"]["org.freedesktop.UPower"]["objects"]["/org/freedesktop/UPower/devices/battery_BAT0"]["org.freedesktop.UPower.Device"]["methods"]["EnableChargeThreshold"] = {
  "error": {"name": "org.freedesktop.UPower.Error.Failed", "message": "the battery refused the limit"}}
json.dump(d, open(sys.argv[2], "w"))
PY
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$REFUSED"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#power.limit-0-switch >/dev/null; insp wait >/dev/null
expect_in "the refusal is shown in the row of the limit" "$(insp find surface="$W" type=Text)" "the battery refused the limit"
stop_shell

finish "the power page shows the battery, the devices, the limit, the profile and the blockers on a laptop"
