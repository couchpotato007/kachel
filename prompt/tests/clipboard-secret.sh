#!/usr/bin/env bash
# A secret copy is not kept and not shown: not in the list, not in the history, not in the log. A copy that comes while the
# clipboard is open is listed at once, and the choice stays on its entry.
source "$(dirname "$0")/lib.sh"

clip_surface() { insp --json find id=clipboard | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
# id_of TEXT: the id of the history entry whose text has TEXT.
id_of() { insp --json clipboard.history | sed 's/{"id":/\n{"id":/g' | grep -F -- "$1" | head -1 | grep -oE '"id":[0-9]+' | grep -oE '[0-9]+'; }

cat > "$TMP/clipboard.json" <<'JSON'
{
  "entries": [{"text": "first"}, {"text": "kept"}],
  "events": [
    {"after_ms": 500, "copy": {"text": "hidden pw", "secret": true}},
    {"after_ms": 1000, "copy": {"text": "arrives"}}
  ]
}
JSON

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake clipboard="$TMP/clipboard.json"
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
first=$(id_of "first")
insp key surface="$S" key=Down >/dev/null  # "first" is chosen
insp wait >/dev/null
expect_node "the choice is on the first entry" "$S" "del-$first"

insp clock.advance by=500 >/dev/null  # the secret copy comes
insp wait >/dev/null
expect_no_text "a secret copy is not listed" "$S" "hidden pw"
expect_not_in "not in the tree of the run" "$(insp tree)" "hidden pw"
expect_not_in "not in the history" "$(insp --json clipboard.history)" "hidden pw"
expect_not_in "not in the log of the run" "$(insp logs)" "hidden pw"
expect_not_in "not in the fake log" "$(fake_log clipboard)" "hidden pw"

insp clock.advance by=500 >/dev/null  # a copy comes while the clipboard is open
insp wait >/dev/null
expect_text "a copy that comes while it is open is listed" "$S" "arrives"
expect_node "the choice stays on its entry, and does not move to the new one" "$S" "del-$first"

finish "a secret copy is not kept or shown, and a copy that comes while open is listed"
