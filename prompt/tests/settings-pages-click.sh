#!/usr/bin/env bash
# A click on a page always shows that page: while the search is open, while the keys are shown (`?`), and on the grid of
# the wallpapers. The click leaves the search and its field, the keys and the grid, and the page is there with its title.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

# A search open with a text that the page does not hold: the click on a page leaves it and shows the page.
insp key surface="$W" key=slash >/dev/null
insp wait >/dev/null
insp type surface="$W" text=zzqx >/dev/null
insp wait >/dev/null
expect_node "the search is open before the click" "$W" settings-search
insp click surface="$W" node=#settings-pages-6 >/dev/null
insp wait >/dev/null
expect_no_node "a click on a page leaves the search" "$W" settings-search
expect_no_text "and the no-match line is gone" "$W" "no setting matches"
expect_in "the title of the clicked page is the one of its page" "$(insp --json find surface="$W" id=settings-title)" '"text":"sound"'

# The keys are shown: a click on a page shows the page, not the keys.
insp key surface="$W" key=question >/dev/null
insp wait >/dev/null
expect_node "? shows the keys" "$W" settings-help-title
insp click surface="$W" node=#settings-pages-3 >/dev/null
insp wait >/dev/null
expect_no_node "a click on a page leaves the keys" "$W" settings-help-title
expect_in "and shows the page" "$(insp --json find surface="$W" id=settings-title)" '"text":"bar"'

# The grid of the wallpapers takes the keys: a click on a page leaves it.
insp click surface="$W" node=#settings-pages-2 >/dev/null
insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null
insp key surface="$W" key=Down >/dev/null
insp key surface="$W" key=Down >/dev/null
insp key surface="$W" key=Return >/dev/null
insp wait >/dev/null
expect_node "Enter on the picture row opens the grid" "$W" wallpaper-grid
insp click surface="$W" node=#settings-pages-3 >/dev/null
insp wait >/dev/null
expect_in "a click on a page after the grid shows that page" "$(insp --json find surface="$W" id=settings-title)" '"text":"bar"'

finish "a click on a page shows that page"
