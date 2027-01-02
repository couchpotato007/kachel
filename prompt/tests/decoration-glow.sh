#!/usr/bin/env bash
# The glow is a soft light in the accent round the workspace mark and the cursor pill of a list, as round the frame line.
# The default look has none (its shadow is transparent); a glow of 60 per cent gives 12 % of the accent; less and none
# motion stop the glow with the rest of the decoration.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"

seed_look() {
  mkdir -p "$TMP/config/kachel"
  printf '%s\n' "$1" >"$TMP/config/kachel/settings.json"
}

# glow_alpha TEXT: the alpha byte (two hex digits) of the first shadow in a node's JSON chunk.
glow_alpha() { printf '%s' "$1" | grep -oE '"Shadow":\{[^}]*"color":"#[0-9a-fA-F]{8}"' | head -1 | grep -oE '[0-9a-fA-F]{2}"$' | tr -d '"'; }

# The mark of the active workspace and the cursor of the launcher's list, as the tree gives them.
mark_alpha()   { glow_alpha "$(node_chunk bar-DP-1 ws-1)"; }
cursor_alpha() { glow_alpha "$(node_chunk "$(surface_of launcher-field)" launcher-list-cursor)"; }

seed_look '{"look":{"glow":0}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
settle
expect_eq "the default look has no glow on the mark" "$(mark_alpha)" "00"
expect_eq "the default look has no glow on the cursor" "$(cursor_alpha)" "00"
stop_shell

seed_look '{"look":{"glow":60,"motion":"full"}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
settle
expect_eq "a glow of 60 per cent gives 12 % of the accent on the mark" "$(mark_alpha)" "1f"
expect_eq "and on the cursor pill" "$(cursor_alpha)" "1f"
stop_shell

seed_look '{"look":{"glow":60,"motion":"less"}}'
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
settle
expect_eq "less motion stops the glow on the mark" "$(mark_alpha)" "00"
expect_eq "and on the cursor pill" "$(cursor_alpha)" "00"
stop_shell

finish "the glow on the marks and the cursor pill"
