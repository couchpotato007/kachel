#!/usr/bin/env bash
# The page "power" of the settings: eight times, mains and battery, each with a value in minutes or "never". Enter goes into the
# page, Enter on a time opens its dropdown (Down and Home move, Enter chooses), and the change is written to the file `idle` of the user. A time that
# comes after a later stage is shown with a hint, and is kept. A broken file is shown with its reason.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_lock": 20}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_node "the page opens" "$W" settings-title
expect_in "the row of the mains dim shows its time" "$(insp find surface="$W" type=Text)" "5 min"
expect_in "a time the file has is shown" "$(insp find surface="$W" type=Text)" "20 min"
expect_in "the hint says the screens come before the lock" "$(insp find surface="$W" type=Text)" "mains: screens off"

key() { insp key surface="$W" key="$1" >/dev/null; insp wait >/dev/null; }
popup() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }
pkey() { insp key surface="$P" key="$1" >/dev/null; insp wait >/dev/null; }
# The page starts with the battery rows: the row of the mains dim is focused by a click on its name, and its dropdown is opened by a
# click on its value, as a mouse does it.
insp click surface="$W" node=#power.mains.dim-name >/dev/null; insp wait >/dev/null
insp click surface="$W" node=#power.mains.dim-choice >/dev/null; insp wait >/dev/null
P=$(popup)
pkey Down
pkey Return
expect_in "Down and Enter in the dropdown move the mains dim to 10 min" "$(insp find surface="$W" type=Text)" "10 min"
expect_in "the change is written to the file of the user" "$(fake_log fs)" 'mains_dim\": 10'
insp click surface="$W" node=#power.mains.dim-choice >/dev/null; insp wait >/dev/null
P=$(popup)
pkey Home
pkey Return
expect_in "Home goes to the first choice, never" "$(insp find surface="$W" type=Text)" "never"
key r
expect_in "r takes the user's time away" "$(insp find surface="$W" type=Text)" "5 min"
stop_shell

# A broken file: the reason is shown on the page, and the stages use the last good values (the defaults).
printf '{"mains_dim": 61}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_in "the reason of a broken file is shown" "$(insp find surface="$W" type=Text)" "idle.mains_dim must be 0 to 60 minutes, 0 is never, not 61"
expect_in "the shell runs on with the default time" "$(insp find surface="$W" type=Text)" "5 min"
stop_shell

finish "the power page sets the times, shows the hints and the broken file"
