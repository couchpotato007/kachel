#!/usr/bin/env bash
# The amount of motion: full keeps the springs of a panel, less keeps only fades (no spring, no slide), none makes every
# change at once. The drawn-in line of the panel runs only with full motion.
source "$(dirname "$0")/lib.sh"

# node_chunk_of FILE ID: the JSON of the node with this id in a saved tree.
node_chunk_of() { sed 's/{"type":/\n/g' "$1" | grep -F "\"id\":\"$2\"" | head -1; }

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

# The surfaces of the shell follow the amount of motion too: the launcher's card, its cursor pill and the volume card.
export KACHEL_APP_DIRS="$FAKES/apps"
# surface_moves MOTION KIND: what the launcher's card and its cursor do after the opening and after a step down, as the tree
# gives them: the animation kinds of the card and of the cursor.
launcher_after_step() {
  local l
  seed_look "{\"look\":{\"drawn\":true,\"glow\":60,\"crt\":true,\"motion\":\"$1\"}}"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
  kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
  insp clock.advance by=60 >/dev/null
  l=$(surface_of launcher-field)
  insp --json tree surface="$l" > "$TMP/card-$1.json"
  insp key surface="$l" key=Down >/dev/null
  insp clock.advance by=60 >/dev/null
  insp --json tree surface="$l" > "$TMP/cursor-$1.json"
  stop_shell
}

launcher_after_step full
expect_in "full: the card slides in" "$(cat "$TMP/card-full.json")" '"property":"translate_y"'
expect_in "full: the cursor pill glides by a spring" "$(node_chunk_of "$TMP/cursor-full.json" launcher-list-cursor)" '"kind":"spring"'

launcher_after_step less
expect_not_in "less: the card does not slide" "$(cat "$TMP/card-less.json")" '"property":"translate_y"'
expect_in "less: the card still fades" "$(cat "$TMP/card-less.json")" '"property":"opacity"'
expect_in "less: the cursor pill fades to the next row" "$(node_chunk_of "$TMP/cursor-less.json" launcher-list-cursor)" '"kind":"tween"'
expect_not_in "less: the cursor pill has no spring" "$(node_chunk_of "$TMP/cursor-less.json" launcher-list-cursor)" '"kind":"spring"'

launcher_after_step none
expect_not_in "none: the card does not move after the opening" "$(cat "$TMP/card-none.json")" '"animations"'
expect_not_in "none: the cursor pill jumps to the next row" "$(node_chunk_of "$TMP/cursor-none.json" launcher-list-cursor)" '"animations"'

# The volume card: less fades it without a scale, none shows it at once.
volume_card() {
  seed_look "{\"look\":{\"motion\":\"$1\"}}"
  start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"
  kachel call --socket "$SOCK" volume up >/dev/null 2>&1
  insp clock.advance by=60 >/dev/null
  insp --json tree surface="$(card_of DP-1)" > "$TMP/volume-$1.json"
  stop_shell
}
volume_card less
expect_not_in "less: the volume card has no spring" "$(cat "$TMP/volume-less.json")" '"kind":"spring"'
expect_in "less: the volume card fades" "$(cat "$TMP/volume-less.json")" '"kind":"tween"'
volume_card none
expect_not_in "none: the volume card does not move" "$(cat "$TMP/volume-none.json")" '"animations"'

# A toast comes in as a floating card: full motion zooms and slides it, less only fades it, none shows it at once.
toast_card() {
  seed_look "{\"look\":{\"motion\":\"$1\"}}"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
  insp clock.advance by=900 >/dev/null
  insp clock.advance by=40 >/dev/null
  insp --json tree surface="$(surface_of toasts)" > "$TMP/toast-$1.json"
  stop_shell
}
toast_card full
expect_in "full: the toast zooms in" "$(cat "$TMP/toast-full.json")" '"property":"scale"'
toast_card less
expect_not_in "less: the toast does not zoom" "$(cat "$TMP/toast-less.json")" '"property":"scale"'
expect_not_in "less: the toast does not slide" "$(cat "$TMP/toast-less.json")" '"property":"translate_y"'
toast_card none
expect_not_in "none: the toast is shown at once" "$(cat "$TMP/toast-none.json")" '"animations"'

finish "the amount of motion"
