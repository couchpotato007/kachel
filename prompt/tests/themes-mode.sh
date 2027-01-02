#!/usr/bin/env bash
# Light and dark by hand: the mode row, and `theme mode`. A theme without a light version keeps its dark colors, and the
# page says so. The colors of the shell are those of the mode in use.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state"

colors() { insp --json state.get path=themes; }

# ground_values JSON: the colors that the ground of the window takes over the frames of a recording, in their order.
ground_values() {
  printf '%s' "$1" | grep -oE '"paint\[0\]\.ground":\[[^]]*\]' | head -1 | sed -E 's/^.*:\[//; s/\]$//' | tr ',' '\n' | tr -d '"'
}

settings_start
settings_call settings open themes >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
for _ in 1 2 3 4 5 6 7; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
# The mode is a choice: Enter opens its dropdown, Down moves to light, and Enter chooses it. The change glides: the ground of
# the window goes through colors in between, and ends at the light one (recorded over the key of the dropdown).
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
rec=$(insp --json record do=key surface="$P" key=Return png=false)
vals=$(ground_values "$rec")
expect_eq "the ground starts at the dark colour" "$(printf '%s\n' "$vals" | head -1)" "#221f26ff"
expect_eq "and ends at the light colour" "$(printf '%s\n' "$vals" | tail -1)" "#f6efe7ff"
CHECKS=$((CHECKS + 1))
steps=$(printf '%s\n' "$vals" | sort -u | wc -l | tr -d ' ')
if [ "$steps" -lt 4 ]; then FAILED+=("the change goes through colors in between: $steps distinct colors"); fi
expect_in "Enter on the mode row makes it light" "$(colors)" '"dark":false'
expect_in "the soft light colors are the shell's ground" "$(colors)" '"ground":"#f6efe7ff"'
expect_text "the mode row says light" "$W" "light"

settings_call theme mode dark >/dev/null 2>&1; insp wait >/dev/null
expect_in "theme mode dark makes it dark again" "$(colors)" '"ground":"#221f26ff"'
settings_call theme mode toggle >/dev/null 2>&1; insp wait >/dev/null
expect_in "theme mode toggle goes to light" "$(colors)" '"dark":false'
settings_call theme mode toggle >/dev/null 2>&1; insp wait >/dev/null
expect_in "and back to dark" "$(colors)" '"dark":true'
bad=$(settings_call theme mode grey 2>&1)
expect_in "another mode is refused in words" "$bad" "theme mode is light, dark or toggle"

# Nord has no light version: it keeps its dark colors, and the page says so.
settings_call theme set nord >/dev/null 2>&1; insp wait >/dev/null
settings_call theme mode light >/dev/null 2>&1; insp wait >/dev/null
expect_in "nord in light keeps its dark ground" "$(colors)" '"ground":"#2e3440ff"'
expect_text "and the page says nord has no light version" "$W" "nord has no light version: it keeps its dark colors"

# Gruvbox has one in both modes: light is its own ground.
settings_call theme set gruvbox >/dev/null 2>&1; insp wait >/dev/null
expect_in "gruvbox in light has its light ground" "$(colors)" '"ground":"#fbf1c7ff"'
expect_no_text "and no note says it has no light" "$W" "no light version"

finish "light and dark by hand"
