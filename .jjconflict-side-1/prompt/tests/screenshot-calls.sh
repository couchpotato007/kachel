#!/usr/bin/env bash
# The calls of the screenshots: `kachel call screenshot monitor` takes the screen at once; `window` answers an error when no
# window has the focus, and takes the focused window otherwise. Two shots in the same second get two different files.
source "$(dirname "$0")/lib.sh"

export HOME="$TMP/home" XDG_PICTURES_DIR="$TMP/pics"
mkdir -p "$HOME"
export PATH="$FAKES/bin:$PATH" STAND_NIRI_LOG="$TMP/niri.log" STAND_XDG_LOG="$TMP/xdg.log" STAND_WL_LOG="$TMP/wl.log"

start_shell "$ROOT" --fake niri="$FAKES/niri-unfocused.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/screenshot-niri.json"

answer=$(insp call target=screenshot name=window 2>&1)
expect_in "a window shot without a focused window is refused with the reason" "$answer" "no window has the focus"
expect_eq "nothing is asked of niri for it" "$(cat "$STAND_NIRI_LOG" 2>/dev/null)" ""

insp call target=screenshot name=monitor >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "the monitor is taken with niri's screen action, into a file" "$(cat "$STAND_NIRI_LOG")" \
  "msg action screenshot-screen --write-to-disk true --path $TMP/pics/Screenshots/screenshot-2027-01-02-14-32-00.png"

# Two shots in the same second: the second is a new file, and the first is not written over.
insp call target=screenshot name=monitor >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "the second shot in the same second gets its own name" "$(cat "$STAND_NIRI_LOG")" \
  "screenshot-2027-01-02-14-32-00-2.png"
expect_eq "the two shots are two files" "$(ls "$TMP/pics/Screenshots" | wc -l)" "2"

# The call of the menu does not leave it open.
insp call target=screenshot name=open >/dev/null
settle
expect_text "the call open shows the menu" "$(surface_of screenshot-menu)" "window"

finish "the calls of the screenshots"
