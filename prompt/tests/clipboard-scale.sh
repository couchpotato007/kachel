#!/usr/bin/env bash
# The clipboard with many entries: the history keeps 200 entries, the list shows a window of them that follows the choice, and
# a text of 10 000 characters is one line cut with an ellipsis.
source "$(dirname "$0")/lib.sh"

clip_surface() { insp --json find id=clipboard | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
# id_of TEXT: the id of the history entry whose text has TEXT.
id_of() { insp --json clipboard.history | sed 's/{"id":/\n{"id":/g' | grep -F -- "$1" | head -1 | grep -oE '"id":[0-9]+' | grep -oE '[0-9]+'; }

# The package keeps 100 entries by default, and records the entries of a fake before the shell sets its own limit, so the
# fake starts with 100: the oldest a text of 10 000 `x`, then 99 copies. Its events copy 101 more and then a text of 10 000
# `y`, which makes 202 and pushes the two oldest out, so 200 are kept and the `y` text is the newest.
xs=$(printf 'x%.0s' $(seq 1 10000))
ys=$(printf 'y%.0s' $(seq 1 10000))
{
  printf '{"entries": [{"text": "%s"}' "$xs"
  for i in $(seq 1 99); do printf ', {"text": "copy %03d"}' "$i"; done
  printf '], "events": ['
  for i in $(seq 100 200); do
    printf '{"after_ms": %d, "copy": {"text": "copy %03d"}}, ' "$((i - 99))" "$i"
  done
  printf '{"after_ms": 110, "copy": {"text": "%s"}}]}' "$ys"
} > "$TMP/clipboard.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake clipboard="$TMP/clipboard.json"
insp clock.advance by=2000 >/dev/null  # the events copy
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
expect_eq "the history keeps 200 entries" "$(insp --json clipboard.history | grep -o '"id":' | wc -l)" "200"
expect_eq "the oldest text is pushed out" "$(insp --json clipboard.history | grep -c 'xxxxxxxxxx')" "0"
expect_in "a text of 10 000 characters is one line cut with an ellipsis" "$(insp --json tree surface="$S")" '"ellipsis":true'
expect_in "the newest, the long text, is listed first" "$(insp tree surface="$S")" 'text="yyyyyyyyyy'
expect_text "the copy before it is listed after it" "$S" "copy 200"
expect_no_text "the list shows a window, not all of them" "$S" "copy 150"

# Down moves the choice past the first window: the window follows it, and the chosen row has its buttons. The search field
# keeps Home and End for its text, so only the arrows move the choice.
for i in $(seq 1 120); do insp key surface="$S" key=Down >/dev/null; done
insp wait >/dev/null
expect_text "the 121st entry is chosen and shown" "$S" "copy 081"
expect_no_text "the newest copies are out of the window now" "$S" "copy 200"
expect_node "the chosen row has its buttons" "$S" "del-$(id_of "copy 081")"

finish "200 entries, a window that follows the choice"
