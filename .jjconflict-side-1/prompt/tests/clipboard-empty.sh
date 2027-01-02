#!/usr/bin/env bash
# The clipboard with no entries: it says so, and a search with no match says that too.
source "$(dirname "$0")/lib.sh"

clip_surface() { insp --json find id=clipboard | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

printf '{"entries": [], "events": []}' > "$TMP/clipboard.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake clipboard="$TMP/clipboard.json"
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
expect_text "an empty history says so" "$S" "nothing copied yet"
insp click surface="$S" node=#clip-search >/dev/null
insp type surface="$S" text=abc >/dev/null
insp wait >/dev/null
expect_text "a search with nothing to match says no match" "$S" "no match"
expect_no_text "and does not say nothing copied" "$S" "nothing copied yet"

finish "an empty history says so"
