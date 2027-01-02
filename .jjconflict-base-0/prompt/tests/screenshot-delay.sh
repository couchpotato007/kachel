#!/usr/bin/env bash
# niri answers a shot at once and writes the file later: the shell tells the file only when it is there.
source "$(dirname "$0")/lib.sh"

export HOME="$TMP/home" XDG_PICTURES_DIR="$TMP/pics"
mkdir -p "$HOME"
export PATH="$FAKES/bin:$PATH" STAND_NIRI_LOG="$TMP/niri.log" STAND_XDG_LOG="$TMP/xdg.log" STAND_WL_LOG="$TMP/wl.log"
export STAND_NIRI_DELAY=1
SHOT="$TMP/pics/Screenshots/screenshot-2027-01-02-14-32-00.png"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/screenshot-niri.json"

insp call target=screenshot name=region >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_eq "no notice is sent before the file is there" "$(grep -c 'screenshot saved' "$FAKE_LOG")" "0"
wait_until test -f "$SHOT"
sleep 0.3
insp clock.advance by=10 >/dev/null
settle
expect_in "the notice comes once the file is there" "$(cat "$FAKE_LOG")" '"Str":"screenshot saved"'

finish "a picture that comes later"
