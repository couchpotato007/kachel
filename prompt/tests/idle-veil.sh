#!/usr/bin/env bash
# A display without a backlight gets a dark surface over its output while the dim is due: it takes no input, and it is
# gone at once when the user is active again.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 1, "mains_lock": 0, "mains_screens": 0, "mains_suspend": 0}' > "$TMP/fs/home/user/.config/idle/settings.json"
mkdir -p "$TMP/fs/home/user/.config/kachel" "$TMP/config/kachel"
printf '{"look": {"transparency": 40}}' | tee "$TMP/fs/home/user/.config/kachel/settings.json" > "$TMP/config/kachel/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-back.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs" --fake brightness="$FAKES/brightness-nobus.json"
insp clock.advance by=30000 >/dev/null
settle
expect_no_node "no veil before the dim time" "$(surface_of veil-DP-1)" veil-DP-1

insp clock.advance by=31500 >/dev/null
settle
expect_node "the veil covers the output without a backlight" "$(surface_of veil-DP-1)" veil-DP-1
expect_in "the veil is black in every look: the ground of the look would make a dark picture grey" "$(insp --json tree surface="$(surface_of veil-DP-1)" | grep -oE '"Fill":"#[0-9a-f]{8}"' | head -1)" '"Fill":"#000000ff"'
expect_in "the veil takes no input" "$(insp --json tree surface="$(surface_of veil-DP-1)")" '"click_through":true'

insp clock.advance by=8000 >/dev/null
settle
expect_no_node "the veil is gone at once after the activity" "$(surface_of veil-DP-1)" veil-DP-1
settings_call settings open power >/dev/null
settle
expect_text "the power page says why the monitor only gets a veil" "$(settings_window)" "no i2c device: monitors get a dark veil"
stop_shell

finish "a display without a backlight is veiled while the dim is due"
