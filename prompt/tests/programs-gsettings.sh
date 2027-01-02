#!/usr/bin/env bash
# The light or dark mode for the programs: with its switch on, a change of the mode runs gsettings, and with the switch off nothing
# runs. A gsettings that fails is told on its row with its reason. The stand-in of gsettings is on the PATH, never the real one.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state"
export PATH="$FAKES/bin:$PATH"
export STAND_GSETTINGS_LOG="$TMP/gsettings.log"
: >"$STAND_GSETTINGS_LOG"
settings_start
settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#settings-rows-9 >/dev/null; insp wait >/dev/null
settings_call theme mode light >/dev/null 2>&1; settle
expect_eq "with the switch off a change of the mode runs nothing" "$(cat "$STAND_GSETTINGS_LOG")" ""
insp click surface="$W" node=#settings-rows-16 >/dev/null; insp wait >/dev/null; settle
expect_eq "turning the switch on sets the mode of now, once" "$(cat "$STAND_GSETTINGS_LOG")" "set org.gnome.desktop.interface color-scheme prefer-light"
: >"$STAND_GSETTINGS_LOG"
settings_call theme mode dark >/dev/null 2>&1; settle
expect_eq "a change to dark runs gsettings with prefer-dark" "$(cat "$STAND_GSETTINGS_LOG")" "set org.gnome.desktop.interface color-scheme prefer-dark"
stop_shell

# A gsettings that fails: the page says why, under its rows.
export STAND_GSETTINGS_MODE=fail
: >"$STAND_GSETTINGS_LOG"
# The switch of the first run is kept in the test's configuration: this run starts from the defaults, with the switch off again.
rm -f "$TMP/config/programs/settings.json"
settings_start
settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#settings-rows-9 >/dev/null; insp wait >/dev/null
insp click surface="$W" node=#settings-rows-16 >/dev/null; insp wait >/dev/null
settings_call theme mode light >/dev/null 2>&1; settle
# The answer of gsettings comes in real time: the page shows it after a moment.
schema_shown() { insp wait >/dev/null; reason_of "$W" theme-problem-gsettings | grep -qF "No schema"; }
wait_until schema_shown
expect_eq "the page shows why gsettings failed, whole" "$(reason_of "$W" theme-problem-gsettings)" "gsettings: No schema named org.gnome.desktop.interface "
finish "the light or dark mode for the programs through gsettings"
