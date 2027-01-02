#!/usr/bin/env bash
# The amount of motion: full keeps the springs of a panel, less keeps only fades (no spring, no slide), none makes every
# change at once. The drawn-in line of the panel runs only with full motion.
source "$(dirname "$0")/lib.sh"

seed_look() {
  mkdir -p "$TMP/config/kachel"
  printf '%s\n' "$1" >"$TMP/config/kachel/settings.json"
}

# Opens the control panel and looks at the animations of its stage a little after the opening.
open_and_look() {
  local s
  settings_call panels toggle control >/dev/null 2>&1
  insp clock.advance by=60 >/dev/null
  s=$(stage_of DP-1)
  insp --json tree surface="$s" > "$TMP/$1.json"
}

seed_look '{"look":{"drawn":true,"glow":60,"crt":true,"motion":"full"}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
open_and_look full
expect_in "full motion: the panel moves by springs" "$(cat "$TMP/full.json")" '"kind":"spring"'
expect_in "full motion: the drawn-in line runs" "$(cat "$TMP/full.json")" '"property":"paint[0].progress"'
stop_shell

seed_look '{"look":{"drawn":true,"glow":60,"crt":true,"motion":"less"}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
open_and_look less
expect_not_in "less motion: no spring" "$(cat "$TMP/less.json")" '"kind":"spring"'
expect_not_in "less motion: no drawing in" "$(cat "$TMP/less.json")" '"property":"paint[0].progress"'
expect_in "less motion: the panel still fades" "$(cat "$TMP/less.json")" '"kind":"tween"'
stop_shell

seed_look '{"look":{"drawn":true,"glow":60,"crt":true,"motion":"none"}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
open_and_look none
expect_not_in "none: nothing moves after the opening" "$(cat "$TMP/none.json")" '"animations"'
stop_shell

finish "the amount of motion"
