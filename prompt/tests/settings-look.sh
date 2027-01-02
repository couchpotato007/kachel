#!/usr/bin/env bash
# The look page changes the shell at once: floating puts the panels of the bar a gap under it, and a preset sets the look as
# a whole, the four values of its record; a value changed after a preset says "changed from" its name.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

# pick_down N: opens the dropdown of the row in focus (Enter), moves its cursor down N entries and chooses (Enter).
pick_down() {
  insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
  local P n
  P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
  for n in $(seq "$1"); do insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null; done
  insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
}

# The title of the calendar stands on the bottom line of its frame: its painted height tells where the frame is.
title_y() {
  insp --json tree surface="$1" | sed 's/{"type":/\n/g' | grep -F '"text":"calendar"' | head -1 \
    | grep -o '"painted":{[^}]*}' | sed -E 's/.*"y":([-0-9.]+).*/\1/'
}

# A panel of the bar is attached at the start, and its bottom line lies 8 px lower when the panels float.
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)
attached_y=$(title_y "$s1")
expect_in "the calendar is open" "$(insp find surface="$s1" text=calendar)" "calendar"
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null

insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
pick_down 1
expect_text "the floating choice turns to floating" "$W" "floating"
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)
expect_text "the calendar is still on the stage" "$s1" "january 2027"
expect_num "floating, the frame lies 8 px lower than attached" "$(title_y "$s1")" "$(awk -v a="$attached_y" 'BEGIN { print a + 8 }')"
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null

# The preset row is the first row: the list opens on the first preset, and one step down is sharp, square and compact.
insp key surface="$W" key=Up >/dev/null; insp wait >/dev/null
pick_down 1
expect_text "the sharp preset sets the corners to 0" "$W" "0 px"
expect_text "and the density to compact" "$W" "compact"
expect_text "the preset row names the preset" "$W" "sharp"
expect_in "the file holds the preset's values" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"density": "compact"'
expect_eq "the sharp preset keeps no glow, which is the default" "$(value_of theme glow)" '0'
expect_eq "the sharp preset turns CRT decoration off" "$(value_of theme crt)" 'false'
# Density scales the sizes of the rows, gaps and paddings alike: a compact row is 0.8 of a normal one (32 px, so 25.6 px,
# which the layout takes as whole pixels: 26 px).
expect_in "the compact density makes the rows 0.8 of the normal height" \
  "$(bounds_of "$W" settings-rows-0 | awk '{ printf "%.1f", $4 }')" "26.0"

# A value changed by hand after the preset makes the preset row say own: the corners are a level, Right raises them by two.
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_text "a value changed after a preset makes the preset row say own" "$W" "own"

# The font: a choice between the two fonts; the font size is a level that steps by one pixel. Both are written to the file.
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
pick_down 1
expect_text "the font row turns to the DejaVu Sans" "$W" "DejaVu Sans"
expect_in "the font is written to the file" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"font": "DejaVu Sans"'
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_text "the font size steps up to 14 px" "$W" "14 px"
expect_in "the font size is written to the file" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"font_size": 14'

stop_shell

# After a restart the preset row shows the preset that the look has, and one step down from it is the next preset.
printf '{"look": {"corners": 0, "density": "compact"}}' > "$TMP/config/kachel/settings.json"
settings_start
settings_call settings open look >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_text "the preset row shows sharp, the preset of the file" "$W" "sharp"
insp key surface="$W" key=Up >/dev/null; insp wait >/dev/null
pick_down 1
expect_in "the preset after sharp is float" "$(cat "$TMP/config/kachel/settings.json")" '"corners": 20'

finish "the look page changes the shell"
