#!/usr/bin/env bash
# The family "from the wallpaper" on the themes page: its row takes the family by a real pointer click at its painted place and by
# the keys alone, its note says that its colours come from the focused monitor, and the accent dots choose a colour of its 16.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state"
mkdir -p "$TMP/pics" "$TMP/config/wallpaper"
cp "$FAKES/wallpapers/sea.png" "$TMP/pics/"
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/sea.png" >"$TMP/config/wallpaper/settings.json"
colors() { insp --json state.get path=themes; }
choice_name() { value_of themes choice | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["name"])'; }

settings_start
settings_call settings open themes >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_text "the family from the wallpaper has a row" "$W" "from the wallpaper"
expect_text "its note says the colours come from the focused monitor" "$W" "focused monitor"

# A real pointer click on the dots of the row (the empty part of a row takes no click): move, press, release.
read -r px py <<< "$(centre_of "$W" theme.family.6-colors)"
insp pointer surface="$W" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$px" y="$py" action=down >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$px" y="$py" action=up >/dev/null; insp wait >/dev/null; sleep 0.5; insp wait >/dev/null
expect_eq "a pointer click on the row takes the family from the wallpaper" "$(choice_name)" "wallpaper"
expect_text "and the page shows it in use" "$W" "in use"

expect_eq "without a choice the accent is the picture's main colour, and no dot is marked" "$(value_of themes accent_slot)" "-1"
expect_text "and the page says so" "$W" "its own"

# The accent dots: a click on dot 9 chooses slot 9 of the family's 16 colours.
read -r dx dy dw dh <<< "$(bounds_of "$W" theme.accent-colors)"
insp click surface="$W" x="$(awk -v x="$dx" 'BEGIN { print int(x + 9 * 14 + 7) }')" y="$(awk -v y="$dy" -v h="$dh" 'BEGIN { print int(y + h / 2) }')" >/dev/null
insp wait >/dev/null
expect_in "a click on accent dot 9 chooses slot 9" "$(colors)" '"accent":9'
expect_eq "the accent of the family is that colour" "$(value_of theme colors | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["accent"])')" "$(value_of themes in_theme | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["palette"]["color9"])')"

stop_shell

# By the keys alone: the family of the table first (soft), then the row from the wallpaper by Tab and the Down keys.
settings_start
settings_call theme set soft >/dev/null 2>&1
settings_call settings open themes >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_eq "the keys start on soft" "$(choice_name)" "soft"
insp key surface="$W" key=Tab >/dev/null; insp wait >/dev/null
for _ in 1 2 3 4 5 6; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
sleep 0.5; insp wait >/dev/null
expect_eq "Enter on the row from the wallpaper takes it, by the keys alone" "$(choice_name)" "wallpaper"
for _ in 1 2; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=r >/dev/null; insp wait >/dev/null
expect_eq "r on the accent gives it back to the picture" "$(value_of themes accent_slot)" "-1"
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_eq "Right on the accent without a marked dot marks the first" "$(value_of themes accent_slot)" "0"
stop_shell

finish "the family from the wallpaper: its row by a pointer click and by the keys, its note, and its accent"
