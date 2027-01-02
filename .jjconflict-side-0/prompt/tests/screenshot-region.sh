#!/usr/bin/env bash
# The region by call: `kachel call screenshot region` has niri take the picture with its own selection into a new file
# of the pictures folder, and the shell asks its notification service for a notice that says where it is. niri's own
# notice of the same shot is dropped. The notice's actions (open, copy path, delete) are the shell's; the headless fake
# does not answer the shell's own calls, so a toast and a click are checked on a real session (FINDINGS 391).
source "$(dirname "$0")/lib.sh"

export HOME="$TMP/home" XDG_PICTURES_DIR="$TMP/pics"
mkdir -p "$HOME"
export PATH="$FAKES/bin:$PATH" STAND_NIRI_LOG="$TMP/niri.log" STAND_XDG_LOG="$TMP/xdg.log" STAND_WL_LOG="$TMP/wl.log"
SHOT="$TMP/pics/Screenshots/screenshot-2027-01-02-14-32-00.png"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/screenshot-niri.json"

insp call target=screenshot name=region >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "niri takes the region with its own selection, into the file of the pictures folder" "$(cat "$STAND_NIRI_LOG" 2>/dev/null)" \
  "msg action screenshot --path $SHOT"
expect_eq "the folder of the pictures is made" "$([ -d "$TMP/pics/Screenshots" ] && echo yes)" "yes"
wait_until test -f "$SHOT"
expect_eq "the picture is saved as a file" "$([ -f "$SHOT" ] && echo yes)" "yes"
settle
expect_in "the shell asks for a notice that the screenshot is saved, with the file as its preview" "$(cat "$FAKE_LOG")" \
  '"Str":"screenshot saved"},{"Str":"screenshot-2027-01-02-14-32-00.png"}'
expect_in "the notice has its picture as the hint image-path" "$(cat "$FAKE_LOG")" '"image-path"'

# niri's own notice of the shot comes 3 s after the start of the run: it is dropped, and does not show.
insp clock.advance by=3000 >/dev/null
settle
expect_eq "the deadline of niri's notice is used up by its drop" "$(value_of screenshot expected)" "[]"
expect_eq "niri's own notice of the shot is not shown a second time" "$(insp find type=Text | grep -c "Screenshot captured")" "0"

finish "the region by call"
