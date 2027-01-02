#!/usr/bin/env bash
# The launcher stays quick when a file query returns 50 000 paths, and builds only its visible rows.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs" "$TMP/bin"
export TEST_FIND_OUTPUT="$TMP/find-output"
for i in $(seq -w 1 50000); do printf '/home/user/Documents/bulk-%s.txt\n' "$i"; done >"$TEST_FIND_OUTPUT"
cat >"$TMP/bin/find" <<'SH'
#!/usr/bin/env bash
cat "$TEST_FIND_OUTPUT"
SH
chmod +x "$TMP/bin/find"
export PATH="$TMP/bin:$PATH"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake fs="$TMP/fs"
kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
l=$(field_surface)
started=$(date +%s%3N)
insp type surface="$l" text='/bulk' >/dev/null
files_ready() { insp --json find id=launcher-list-0-note | grep -q 'Documents'; }
wait_until files_ready
finished=$(date +%s%3N)
elapsed=$((finished - started))
expect_eq "50 000 file results finish in under two seconds, including the debounce" "$([ "$elapsed" -lt 2000 ] && echo yes || echo no)" "yes"
expect_node "the first result is shown" "$l" "launcher-list-0"
expect_node "the eighth visible result is shown" "$l" "launcher-list-7"
expect_no_node "rows past the visible page are not built" "$l" "launcher-list-8"

finish "the launcher with many files"