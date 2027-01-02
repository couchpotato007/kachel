#!/usr/bin/env bash
# The decoration draws only while something moves: a drawn-in frame runs its line once and then stands still, on mains
# and on battery alike, and a panel that is closed draws nothing. The default look draws nothing at rest either.
source "$(dirname "$0")/lib.sh"

seed_look() {
  mkdir -p "$TMP/config/kachel"
  printf '%s\n' "$1" >"$TMP/config/kachel/settings.json"
}

# The frames of the open panel stop once its drawing in is done, and a closed panel draws no frame at all.
rest_after_drawing() {
  local s before
  settings_call panels toggle control >/dev/null 2>&1
  insp clock.advance settle=true >/dev/null
  s=$(stage_of DP-1)
  expect_in "the open panel carries its drawn frame line" "$(insp --json tree surface="$s")" "\"progress\":"
  before=$(frames_of "$s")
  insp clock.advance by=500 >/dev/null
  expect_eq "$1: an open panel at rest draws no frames" "$(frames_of "$s")" "$before"
  settings_call panels close >/dev/null 2>&1
  insp clock.advance settle=true >/dev/null
  before=$(frames_of "$s")
  insp clock.advance by=500 >/dev/null
  expect_eq "$1: a closed panel draws no frames" "$(frames_of "$s")" "$before"
}

# On mains, the tube look draws its line once.
seed_look '{"look":{"crt":true,"glow":60,"drawn":true,"motion":"full"}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
rest_after_drawing "mains"
stop_shell

# On battery the same look stops as well: its line is drawn, and then nothing moves.
seed_look '{"look":{"crt":true,"glow":60,"drawn":true,"motion":"full"}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/on-battery.json"
rest_after_drawing "battery"
stop_shell

# The default look draws nothing at rest.
seed_look '{}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
rest_after_drawing "default look"
stop_shell

finish "decorations stop when hidden and on battery"
