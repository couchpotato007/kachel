#!/usr/bin/env bash
# The search of the settings: `/` opens a field, the letters search every page at once, Enter goes to the setting on its
# page with the focus on it, and Escape leaves the search. A search that finds nothing says so.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

# The field takes the place of the hint: nothing beside it moves when it opens.
hint=$(bounds_of "$W" settings-hint)
pages_before=$(bounds_of "$W" settings-pages)
insp key surface="$W" key=slash >/dev/null
insp wait >/dev/null
expect_eq "the field ends where the hint ends, and its text starts where the hint's text does" \
  "$(bounds_of "$W" settings-search | awk '{ printf "%.1f %.1f", $1 + $3, $1 }')" "$(awk '{ printf "%.1f %.1f", $1 + $3, $1 + 14 }' <<< "$hint")"
expect_eq "the / stays in front of the field, where the hint has it" \
  "$(bounds_of "$W" settings-search-prompt | awk '{ print ($3 >= 7 ? $1 : "squeezed") }')" "$(awk '{ print $1 }' <<< "$hint")"
expect_eq "nothing below the field moves when it opens" "$(bounds_of "$W" settings-pages)" "$pages_before"
insp key surface="$W" key=Escape >/dev/null
insp wait >/dev/null

insp key surface="$W" key=slash >/dev/null
insp wait >/dev/null
expect_node "/ opens the search field" "$W" settings-search
# For "sh" the best match comes first: the preset sharp (a word of its setting starts with it), before the density, whose
# words only hold an s and an h in turn.
insp key surface="$W" key=slash >/dev/null
insp wait >/dev/null
insp type surface="$W" text=sh >/dev/null
insp wait >/dev/null
expect_in "for sh the first result is the preset, sharp" "$(insp --json tree surface="$W")" '"id":"settings-results-0","name":"preset"'
insp key surface="$W" key=Escape >/dev/null
insp wait >/dev/null
insp key surface="$W" key=slash >/dev/null
insp wait >/dev/null
insp type surface="$W" text=transp >/dev/null
insp wait >/dev/null
expect_text "the search finds the transparency on the look page" "$W" "transparency"
insp key surface="$W" key=Return >/dev/null
insp wait >/dev/null
expect_no_node "Enter leaves the search" "$W" settings-search
insp key surface="$W" key=Right >/dev/null
insp wait >/dev/null
expect_text "the focus is on the transparency, and Right raises it" "$W" "5 %"

insp key surface="$W" key=slash >/dev/null
insp wait >/dev/null
insp type surface="$W" text=version >/dev/null
insp wait >/dev/null
expect_text "a search also finds the about page" "$W" "version"
insp key surface="$W" key=Return >/dev/null
insp wait >/dev/null
expect_in "Enter on a result of another page goes to that page" "$(insp find surface="$W" type=Text)" 'text="kachel '

insp key surface="$W" key=slash >/dev/null
insp wait >/dev/null
insp type surface="$W" text=zzqx >/dev/null
insp wait >/dev/null
expect_text "a search with no match says so" "$W" "no setting matches"
insp key surface="$W" key=Escape >/dev/null
insp wait >/dev/null
expect_no_node "Escape leaves the search" "$W" settings-search
expect_text "and the page is there again" "$W" "keys"

finish "the search of the settings"
