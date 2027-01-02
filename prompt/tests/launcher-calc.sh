#!/usr/bin/env bash
# The launcher calculator: a complete expression shows its value, Enter copies it, and an incomplete expression shows no row.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs" "$TMP/bin"
export TEST_COPY="$TMP/copied"
cat >"$TMP/bin/wl-copy" <<'SH'
#!/usr/bin/env bash
text=$(cat)
if [ "$text" = "42" ]; then
  echo "clipboard unavailable" >&2
  exit 1
fi
printf '%s' "$text" >"$TEST_COPY"
SH
chmod +x "$TMP/bin/wl-copy"
export PATH="$TMP/bin:$PATH"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"
kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
l=$(field_surface)

insp type surface="$l" text='= 2 + 3 * 4' >/dev/null
insp wait >/dev/null
expect_in "a calculation shows the whole result" "$(insp --json find surface="$l" id=launcher-list-0-name)" '"text":"2 + 3 * 4 = 14"'
insp key surface="$l" key=Return >/dev/null
wait_until test -f "$TEST_COPY"
expect_eq "Enter copies the calculated value" "$(cat "$TEST_COPY")" "14"

export TEST_FAIL_COPY=yes
kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text='= 6 * 7' >/dev/null
insp wait >/dev/null
insp key surface="$l" key=Return >/dev/null
# The program runs beside the shell, and its end is not the work that `wait` waits for.
notice_shown() { insp --json find surface="$l" id=launcher-notice | grep -q launcher-notice; }
wait_until notice_shown
expect_node "a failed clipboard command is shown instead of silently closing" "$l" "launcher-notice"
expect_in "the clipboard failure explains the reason" "$(insp --json find surface="$l" id=launcher-notice)" 'clipboard unavailable'

kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text='= 2 +' >/dev/null
insp wait >/dev/null
expect_text "an incomplete calculation says nothing was found" "$l" "nothing found"
expect_no_node "an incomplete calculation has no junk result row" "$l" "launcher-list-0"

finish "the launcher calculator"