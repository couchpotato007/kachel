#!/usr/bin/env bash
# The search of a panel: `/` opens a field that has the focus, the letters are text in it, and the first Escape leaves the
# field, while the window stays open.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT/gallery"

expect_no_node "there is no search field at the start" window-1 search
insp key surface=window-1 key=slash >/dev/null
insp wait >/dev/null
expect_node "/ opens the search field" window-1 search
insp type surface=window-1 text=cal >/dev/null
expect_text "the letters go into the search field" window-1 "search cal"
expect_text "the list shows the rows that match" window-1 "Calculator"
expect_no_text "and not the others" window-1 "Notes"
insp key surface=window-1 key=Escape >/dev/null
insp wait >/dev/null
expect_no_node "the first Escape leaves the search" window-1 search
expect_text "the gallery is still there" window-1 "list: Up, Down, Home and End choose a row; a click chooses too"

finish "the search of the gallery"
