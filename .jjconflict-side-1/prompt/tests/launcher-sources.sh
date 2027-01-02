#!/usr/bin/env bash
# The launcher emoji, file and command sources: searches are labelled, and the mouse and keyboard copy, open or run results.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs" "$TMP/bin"
export TEST_COPY="$TMP/copied" TEST_OPEN="$TMP/opened" TEST_FIND_OUTPUT="$TMP/find-output"
printf '/home/user/Documents/notes.txt\n' >"$TEST_FIND_OUTPUT"
cat >"$TMP/bin/wl-copy" <<'SH'
#!/usr/bin/env bash
cat >"$TEST_COPY"
SH
cat >"$TMP/bin/xdg-open" <<'SH'
#!/usr/bin/env bash
printf '%s' "$1" >"$TEST_OPEN"
# The program of the file is open for a while, and xdg-open waits for it.
exec sleep 20
SH
cat >"$TMP/bin/find" <<'SH'
#!/usr/bin/env bash
cat "$TEST_FIND_OUTPUT"
SH
chmod +x "$TMP/bin/wl-copy" "$TMP/bin/xdg-open" "$TMP/bin/find"
export PATH="$TMP/bin:$PATH"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake fs="$TMP/fs"
kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
l=$(field_surface)

insp type surface="$l" text=':thumbs' >/dev/null
insp wait >/dev/null
expect_node "emoji search shows a matching row" "$l" "launcher-list-0"
expect_in "the emoji result names its kind" "$(insp --json find surface="$l" id=launcher-list-0-note)" '"text":"emoji"'
expect_in "the emoji kind has a visible sign" "$(insp --json find surface="$l" id=launcher-list-0-sign)" '"text":"👍"'
insp key surface="$l" key=Return >/dev/null
wait_until test -f "$TEST_COPY"
expect_eq "Enter copies the emoji" "$(cat "$TEST_COPY")" "👍"

wait_until bash -c 'test -f "$1"' _ "$TEST_COPY"
kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text='/notes' >/dev/null
files_found() { insp --json find id=launcher-list-0 | grep -q '"matches":\[{'; }
wait_until files_found
expect_in "file search shows its matching row" "$(insp --json find surface="$l" id=launcher-list-0)" '"type":"Row"'
expect_in "the file kind has a visible sign" "$(insp --json find surface="$l" id=launcher-list-0-sign)" '"text":"/"'
insp key surface="$l" key=Return >/dev/null
wait_until test -f "$TEST_OPEN"
expect_eq "Enter opens the chosen file path" "$(cat "$TEST_OPEN")" "/home/user/Documents/notes.txt"
launcher_gone() { ! insp --json find id=launcher-field | grep -q '"surface":"panel'; }
wait_until launcher_gone
expect_eq "the launcher closes while the program of the file is still open" "$(launcher_gone && echo yes)" "yes"

kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text='theme gruvbox' >/dev/null
insp wait >/dev/null
expect_node "command search shows the requested theme command" "$l" "launcher-list-0"
expect_in "the command kind has a visible sign" "$(insp --json find surface="$l" id=launcher-list-0-sign)" '"text":">"'
insp key surface="$l" key=Return >/dev/null
insp wait >/dev/null
expect_in "the theme command writes the chosen theme" "$(fake_log fs)" 'gruvbox'

kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text='> power off' >/dev/null
insp wait >/dev/null
insp key surface="$l" key=Return >/dev/null
insp wait >/dev/null
expect_eq "a command that loses work opens the session menu, which asks" "$([ -n "$(surface_of session-menu)" ] && echo yes || echo no)" "yes"

finish "the launcher emoji, files and commands"