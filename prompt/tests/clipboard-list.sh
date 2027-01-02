#!/usr/bin/env bash
# The clipboard by keyboard: `kachel call clipboard toggle` opens the history under the bar of the focused monitor, with its
# entries newest first, each text as its first line and each picture as its thumbnail and size. Typing searches, the arrows
# choose, the pill glides to the chosen row, Enter copies the chosen entry and closes, and Escape empties the search and then
# closes. A secret copy is not shown.
source "$(dirname "$0")/lib.sh"

clip_surface() { insp --json find id=clipboard | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
# line_of SURFACE TEXT: the line of the tree where a text node shows TEXT (empty when none does).
line_of() { insp tree surface="$1" | grep -nF "text=\"$2\"" | head -1 | cut -d: -f1; }
# id_of TEXT: the id of the history entry whose text has TEXT (the entries are one to a line of the JSON).
id_of() { insp --json clipboard.history | sed 's/{"id":/\n{"id":/g' | grep -F -- "$1" | head -1 | grep -oE '"id":[0-9]+' | grep -oE '[0-9]+'; }

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake clipboard="$FAKES/clipboard.json"

expect_eq "the clipboard is closed at the start" "$(clip_surface)" ""
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
expect_in "the clipboard opens as a panel" "$S" "panel-"
expect_text "the clipboard has its title" "$S" "clipboard"

# The entries, newest first: the text by its first line with the spaces at its start taken away, the picture by its size.
expect_text "the newest text is listed" "$S" "last copy"
expect_text "a text shows its first line, not its lines" "$S" "indented first"
expect_no_text "and not its second line" "$S" "second line"
expect_text "a picture shows its size" "$S" "1920 × 1080"
expect_text "the oldest text is listed" "$S" "oldest"
a=$(line_of "$S" "last copy"); b=$(line_of "$S" "indented first"); c=$(line_of "$S" "1920 × 1080"); d=$(line_of "$S" "oldest")
expect_eq "the entries are newest first" "$([ "$a" -lt "$b" ] && [ "$b" -lt "$c" ] && [ "$c" -lt "$d" ] && echo yes)" "yes"
expect_text "a text of more than one line has its line count as its note" "$S" "3 lines"
expect_text "a text of one line has the time since its copy" "$S" "now"
expect_in "the thumbnail of the picture is 48 px high, 85 px wide at its proportions" \
  "$(insp tree surface="$S")" "85.0x48.0"
expect_no_text "the secret copy is not listed" "$S" "pw"

# The chosen row is the newest, with its buttons; the pill is on it.
expect_node "the chosen row has its pin button" "$S" "pin-$(id_of "last copy")"
expect_node "the chosen row has its delete button" "$S" "del-$(id_of "last copy")"

# Typing searches: the letters are text in the field, and only the matching rows stay.
insp type surface="$S" text=indent >/dev/null
insp wait >/dev/null
expect_in "the search field shows the letters" "$(insp tree surface="$S")" 'text="indent"'
expect_text "the matching row stays" "$S" "indented first"
expect_no_text "the others go" "$S" "oldest"
insp type surface="$S" text=zzz >/dev/null
insp wait >/dev/null
expect_text "a search with no match says so" "$S" "no match"
insp key surface="$S" key=Escape >/dev/null
insp wait >/dev/null
expect_text "the first Escape empties the search" "$S" "oldest"
expect_text "and the list is back" "$S" "last copy"
expect_node "the clipboard is still open" "$S" "clip-search"

# The arrows choose: the buttons go to the row under the choice, and the pill glides to it.
insp key surface="$S" key=Down >/dev/null
insp wait >/dev/null
expect_node "Down chooses the next row, which has the buttons" "$S" "pin-$(id_of "indented first" | head -1)"
expect_no_node "and the first row has none" "$S" "pin-$(id_of "last copy")"
pill=$(painted_of "$S" clip-cursor)
row=$(bounds_of "$S" "row-$(id_of "indented first")")
expect_num "the pill is on the chosen row, once it has glided" "$(echo "$pill" | awk '{print $2}')" "$(echo "$row" | awk '{print $2}')"

# Enter copies the chosen entry, and closes the clipboard.
insp key surface="$S" key=Return >/dev/null
insp wait >/dev/null
expect_eq "Enter copies the chosen entry" "$(fake_log clipboard)" \
  "{\"Clipboard\":{\"op\":\"put\",\"id\":$(id_of "indented first"),\"kind\":\"text\"}}"
expect_eq "and closes the clipboard" "$(clip_surface)" ""

# Opened again, the time since the copies is a minute or more later: the note counts it.
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
insp clock.advance by=120000 >/dev/null
insp wait >/dev/null
expect_text "the note counts the minutes since the copy" "$(clip_surface)" "2 min"

finish "the clipboard by keyboard: listed, searched, chosen, copied"
