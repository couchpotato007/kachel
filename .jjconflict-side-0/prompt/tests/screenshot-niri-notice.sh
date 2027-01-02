#!/usr/bin/env bash
# niri's own notice of a shot that the shell did not ask for stays as it is: it is shown as a toast.
source "$(dirname "$0")/lib.sh"

export HOME="$TMP/home" XDG_PICTURES_DIR="$TMP/pics"
mkdir -p "$HOME"
export PATH="$FAKES/bin:$PATH" STAND_NIRI_LOG="$TMP/niri.log" STAND_XDG_LOG="$TMP/xdg.log" STAND_WL_LOG="$TMP/wl.log"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/screenshot-niri.json"
insp clock.advance by=3000 >/dev/null
settle
expect_text "a shot that the shell did not ask for is shown by niri's notice" "$(surface_of toasts)" "Screenshot captured"
expect_eq "nothing is asked of niri" "$(cat "$STAND_NIRI_LOG" 2>/dev/null)" ""

finish "niri's notice of a shot that was not asked for"
