#!/usr/bin/env bash
# The folder of the pictures without the environment variable: the user-dirs file of the configuration folder gives it
# (a German system has ~/Bilder), and niri writes the region there.
source "$(dirname "$0")/lib.sh"

export HOME="$TMP/home"
unset XDG_PICTURES_DIR
mkdir -p "$HOME" "$TMP/config"
printf '# user directories\nXDG_DESKTOP_DIR="$HOME/Schreibtisch"\nXDG_PICTURES_DIR="$HOME/Bilder/"\n' > "$TMP/config/user-dirs.dirs"
export PATH="$FAKES/bin:$PATH" STAND_NIRI_LOG="$TMP/niri.log" STAND_XDG_LOG="$TMP/xdg.log" STAND_WL_LOG="$TMP/wl.log"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/screenshot-niri.json"

insp call target=screenshot name=region >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "the region is written to the German folder of the pictures" "$(cat "$STAND_NIRI_LOG" 2>/dev/null)" \
  "msg action screenshot --path $HOME/Bilder/Screenshots/screenshot-2027-01-02-14-32-00.png"

finish "the folder of the pictures from the user-dirs file"
