#!/usr/bin/env bash
# A palette file: it is read from the path of the page, a change of the file is followed, and a broken or a missing file is
# told on the page with its reason while the last good colors stay. Clearing the path goes back to the table.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state/a-state-directory-with-a-long-name/of-the-user-account/with-the-shell-of-the-test"
PAL="$TMP/pal"
mkdir -p "$PAL"

# palette_json BACKGROUND FOREGROUND: a palette file with the 16 colors, the ground and the text.
palette_json() {
  printf '{"background": "%s", "foreground": "%s"' "$1" "$2"
  local i
  for i in $(seq 0 15); do printf ', "color%d": "#%02x%02x%02x"' "$i" $((i * 16)) $((255 - i * 16)) $((i * 8)); done
  printf '}\n'
}
colors() { insp state.get path=themes; }

palette_json "#101820" "#e0e0e0" >"$PAL/good.json"
settings_start
settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
# The files of the palette and of niri are behind the row "files" of the page: its row is the ninth (six families, mode, accent).
insp click surface="$W" node=#settings-rows-8 >/dev/null; insp wait >/dev/null

settings_call theme palette "$PAL/good.json" >/dev/null 2>&1; insp wait >/dev/null
expect_in "the palette file is read: its ground is in use" "$(colors)" '"ground":"#101820ff"'
expect_in "the palette file is kept in the choice" "$(colors)" "\"palette\":\"$PAL/good.json\""
# The row shows the end of the path, and the field below it the whole path.
expect_in "the page shows the file of the palette" "$(insp find surface="$W" id=theme-palette)" "good.json"

# A change of the file is followed.
palette_json "#202830" "#e0e0e0" >"$PAL/good.json"; sleep 0.5; settle
expect_in "a change of the file is followed" "$(colors)" '"ground":"#202830ff"'

# A broken file is told with its reason, and the last good colors stay.
printf '{"background": "#ffffff"' >"$PAL/good.json"; sleep 0.5; settle
expect_node "the page tells the broken file" "$W" theme-palette-problem
expect_in "the reason is in words" "$(insp find surface="$W" id=theme-palette-problem)" "palette file:"
expect_in "the last good colors stay" "$(colors)" '"ground":"#202830ff"'

# A file that is missing is told too, and the colors stay.
settings_call theme palette "$PAL/missing.json" >/dev/null 2>&1; insp wait >/dev/null
expect_node "a missing file is told on the page" "$W" theme-palette-problem
expect_in "and the last good colors stay for a missing file" "$(colors)" '"ground":"#202830ff"'

# The file is good again: the problem goes and the colors follow.
palette_json "#303840" "#e0e0e0" >"$PAL/good.json"
settings_call theme palette "$PAL/good.json" >/dev/null 2>&1; insp wait >/dev/null
expect_no_node "a good file clears the problem" "$W" theme-palette-problem
expect_in "and its colors are in use" "$(colors)" '"ground":"#303840ff"'

# The field of the page takes the path: a click on it, the path typed, and Enter chooses the file.
insp click surface="$W" node=#theme-palette >/dev/null; insp wait >/dev/null
insp type surface="$W" text="$PAL/good.json" >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "a path typed in the field is the palette file" "$(colors)" "\"palette\":\"$PAL/good.json\""
expect_in "and its colors are in use" "$(colors)" '"ground":"#303840ff"'

# An empty path takes the file away: the table's theme comes back.
settings_call theme palette "" >/dev/null 2>&1; insp wait >/dev/null
expect_in "an empty path goes back to the table" "$(colors)" '"ground":"#221f26ff"'
expect_no_node "and no problem is told" "$W" theme-palette-problem

expect_eq "no text of the page is cut once the file is taken away" "$(insp --json tree surface="$W" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"
finish "a palette file is followed, and a broken one is told"
