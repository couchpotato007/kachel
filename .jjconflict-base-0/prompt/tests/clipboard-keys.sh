#!/usr/bin/env bash
# The clipboard's keys that change the history: Ctrl-p pins the chosen entry (a pinned one is listed first), Ctrl-d deletes it,
# Delete deletes it too when the search field does not have the focus, and Ctrl-Shift-d asks before it deletes every entry
# that is not pinned: Return answers the question with delete, Escape keeps the entries. Escape empties the search, then closes.
source "$(dirname "$0")/lib.sh"

clip_surface() { insp --json find id=clipboard | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
# line_of SURFACE TEXT: the line of the tree where a text node shows TEXT.
line_of() { insp tree surface="$1" | grep -nF "text=\"$2\"" | head -1 | cut -d: -f1; }
# id_of TEXT: the id of the history entry whose text has TEXT.
id_of() { insp --json clipboard.history | sed 's/{"id":/\n{"id":/g' | grep -F -- "$1" | head -1 | grep -oE '"id":[0-9]+' | grep -oE '[0-9]+'; }
# removed ID: the log has the deletion of the entry ID.
removed() { fake_log clipboard | grep -qF "{\"Clipboard\":{\"op\":\"remove\",\"id\":$1}}" && echo yes || echo no; }

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake clipboard="$FAKES/clipboard.json"
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
oldest=$(id_of "oldest"); last=$(id_of "last copy"); indented=$(id_of "indented first"); picture=$(id_of "1920")

# Ctrl-p pins the chosen entry: it shows the accent mark (10 by 3.5 px), and it is listed above the rest.
insp key surface="$S" key=Down >/dev/null; insp key surface="$S" key=Down >/dev/null; insp key surface="$S" key=Down >/dev/null
insp wait >/dev/null
expect_node "the oldest entry is chosen" "$S" "pin-$oldest"
insp key surface="$S" key=p mods=ctrl >/dev/null
insp wait >/dev/null
expect_text "the pin button says unpin" "$S" "unpin"
expect_in "the pinned entry has the accent mark" "$(insp tree surface="$S")" "10.0x3.0"
expect_eq "a pinned entry is listed above the others" \
  "$([ "$(line_of "$S" "oldest")" -lt "$(line_of "$S" "last copy")" ] && echo yes)" "yes"

# Ctrl-p again unpins it, and it goes back to the bottom.
insp key surface="$S" key=p mods=ctrl >/dev/null
insp wait >/dev/null
expect_no_text "a second Ctrl-p unpins it" "$S" "unpin"
expect_eq "and it is the last again" "$([ "$(line_of "$S" "oldest")" -gt "$(line_of "$S" "last copy")" ] && echo yes)" "yes"

# Ctrl-d deletes the chosen entry, from the history and from the list.
insp key surface="$S" key=d mods=ctrl >/dev/null
insp wait >/dev/null
expect_eq "Ctrl-d deletes the chosen entry" "$(removed "$oldest")" "yes"
expect_no_text "and the entry is gone from the list" "$S" "oldest"

# Delete deletes the chosen entry when the search field does not have the focus: a click on the prompt sign gives
# the focus to the body, which takes the keys of the list.
insp click surface="$S" node=#clip-search-prompt >/dev/null
insp wait >/dev/null
insp key surface="$S" key=Home >/dev/null
insp key surface="$S" key=Delete >/dev/null
insp wait >/dev/null
expect_eq "Delete deletes the chosen entry" "$(removed "$last")" "yes"
expect_no_text "and it is gone from the list" "$S" "last copy"

# Ctrl-Shift-d asks. Escape keeps the entries and takes the question back.
insp key surface="$S" key=D mods=ctrl,shift >/dev/null
insp wait >/dev/null
expect_text "Ctrl-Shift-d asks about the rest" "$S" "pinned? "
insp key surface="$S" key=Escape >/dev/null
insp wait >/dev/null
expect_no_text "Escape takes the question back" "$S" "pinned? "
expect_text "and keeps the entries" "$S" "indented first"

# Pin the chosen entry, then ask again: Return answers delete, and the pinned entry stays while the rest goes.
insp key surface="$S" key=p mods=ctrl >/dev/null
insp wait >/dev/null
insp key surface="$S" key=D mods=ctrl,shift >/dev/null
insp wait >/dev/null
insp key surface="$S" key=Return >/dev/null
insp wait >/dev/null
expect_eq "Return answers the question with delete" "$(removed "$picture")" "yes"
expect_eq "the pinned entry is kept" "$(removed "$indented")" "no"
expect_no_text "the clipboard is still open, with the pinned entry" "$S" "no match"
expect_text "the pinned entry is listed" "$S" "indented first"
expect_no_text "and the question is gone" "$S" "pinned? "

# Escape empties the search, and a second Escape closes the clipboard.
insp click surface="$S" node=#clip-search >/dev/null  # the field takes the focus back
insp type surface="$S" text=ind >/dev/null
insp wait >/dev/null
insp key surface="$S" key=Escape >/dev/null
insp wait >/dev/null
expect_eq "the first Escape empties the search" "$(clip_surface)" "$S"
expect_text "and keeps the clipboard open" "$S" "indented first"
insp key surface="$S" key=Escape >/dev/null
insp wait >/dev/null
expect_eq "the second Escape closes it" "$(clip_surface)" ""

stop_shell

# The choice goes to the row that takes the place of the deleted one, not back to the top.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake clipboard="$FAKES/clipboard.json"
kachel call --socket "$SOCK" clipboard toggle >/dev/null
insp wait >/dev/null
S=$(clip_surface)
# chosen: the id of the chosen entry, which is the one with the pin button.
chosen() { insp tree surface="$S" | grep -oE 'pin-[0-9]+' | head -1; }
insp key surface="$S" key=Down >/dev/null; insp key surface="$S" key=Down >/dev/null; insp wait >/dev/null
third=$(chosen)
insp key surface="$S" key=Up >/dev/null; insp wait >/dev/null
insp key surface="$S" key=d mods=ctrl >/dev/null; insp wait >/dev/null
expect_eq "after the second entry is deleted the third one is chosen" "$(chosen)" "$third"

finish "the clipboard's keys: pin, delete, ask, and Escape"
