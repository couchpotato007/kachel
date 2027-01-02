#!/usr/bin/env bash
# The CRT flicker is a shader that reads the time: a frame that shows it presents new frames while the clock runs on. It
# runs only with the CRT on, the full motion and mains; on battery, with less or none motion, with nothing open and with
# the default look it stands still.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"

seed_look() {
  mkdir -p "$TMP/config/kachel"
  printf '%s\n' "$1" >"$TMP/config/kachel/settings.json"
}

# busy: the launcher's surface presents new frames while the fake clock runs on.
busy() {
  local s before after
  s=$(surface_of launcher-field)
  before=$(frames_of "$s")
  insp clock.advance by=500 >/dev/null
  after=$(frames_of "$s")
  [ "$after" -gt "$before" ]
}

# scene POWER_FAKE: starts the shell with the given power fake and opens the launcher (a frame), then lets it settle.
scene() {
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$1"
  kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
  settle
}

seed_look '{"look":{"crt":true,"motion":"full"}}'
scene "$FAKES/session.json"
expect_eq "CRT on a frame on mains: the flicker redraws" "$(busy && echo busy || echo idle)" "busy"
stop_shell

seed_look '{"look":{"crt":true,"motion":"full"}}'
scene "$FAKES/on-battery.json"
expect_eq "CRT on a frame on battery: the flicker stands still" "$(busy && echo busy || echo idle)" "idle"
stop_shell

seed_look '{"look":{"crt":true,"motion":"less"}}'
scene "$FAKES/session.json"
expect_eq "less motion: no flicker" "$(busy && echo busy || echo idle)" "idle"
stop_shell

seed_look '{"look":{"crt":true,"motion":"none"}}'
scene "$FAKES/session.json"
expect_eq "none motion: no flicker" "$(busy && echo busy || echo idle)" "idle"
stop_shell

seed_look '{"look":{"crt":true,"motion":"full"}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
settle
expect_eq "CRT on with nothing open: there is no frame to flicker" "$(surface_of launcher-field)" ""
stop_shell

seed_look '{}'
scene "$FAKES/session.json"
expect_eq "the default look on a frame: at rest" "$(busy && echo busy || echo idle)" "idle"
stop_shell

finish "the CRT flicker runs only on mains, with the full motion and the CRT, and while a frame is open"
