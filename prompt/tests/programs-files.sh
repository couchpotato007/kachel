#!/usr/bin/env bash
# The colour files of the terminals and of GTK: a switch of the themes page writes the file of its program in the state directory of
# the shell, with the line that includes it on the page; a switch that is off writes nothing and keeps its file; copy puts the line
# on the clipboard; a change of the theme in quick succession leaves the colours of the last one.
source "$(dirname "$0")/lib.sh"
# A state directory with a space in its name: the lines hold it as it is, and GTK's URL holds it with %20.
export XDG_STATE_HOME="$TMP/state with a space"
STATE="$XDG_STATE_HOME/prompt"
STATE_URL="${STATE// /%20}"
# The stand-ins: wl-copy logs its input, and gsettings is not run by this test.
export PATH="$FAKES/bin:$PATH"
export STAND_WL_LOG="$TMP/wl-copy.log" STAND_GSETTINGS_LOG="$TMP/gsettings.log"
: >"$STAND_WL_LOG"

settings_start
# Niri is on as it has been; no other program writes a file while its switch is off.
expect_eq "the niri file is written at the start" "$(test -e "$STATE/niri-colors.kdl" && echo yes)" "yes"
expect_eq "foot writes nothing while it is off" "$(ls "$STATE" 2>/dev/null | grep -c '^foot-')" "0"

settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
# The rows under the fold: niri, foot, kitty, ghostty, alacritty, GTK and gsettings. Their switches are clicked by the row.
insp click surface="$W" node=#settings-rows-9 >/dev/null; insp wait >/dev/null
for n in 11 12 13 14 15; do insp click surface="$W" node=#settings-rows-$n >/dev/null; insp wait >/dev/null; done

# Each file holds the colours of the dark soft theme of the table, and the page shows the line that includes it.
expect_in "foot's file has its ground" "$(cat "$STATE/foot-colors.ini")" "background=221f26"
expect_in "foot's file has its cursor and its accent" "$(cat "$STATE/foot-colors.ini")" "cursor=221f26 f2b394"
expect_in "foot's file has colour 1" "$(cat "$STATE/foot-colors.ini")" "regular1=d98b7b"
expect_eq "the page shows the line that includes foot's file" "$(joined_texts "$W" theme-foot-line)" "include=$STATE/foot-colors.ini"
expect_in "kitty's file has colour 1" "$(cat "$STATE/kitty-colors.conf")" "color1 #d98b7b"
expect_eq "the page shows the line that includes kitty's file" "$(joined_texts "$W" theme-kitty-line)" "include $STATE/kitty-colors.conf"
expect_in "ghostty's file has colour 1" "$(cat "$STATE/ghostty-colors")" "palette = 1=#d98b7b"
expect_eq "the page shows the line that includes ghostty's file" "$(joined_texts "$W" theme-ghostty-line)" "config-file = $STATE/ghostty-colors"
expect_in "alacritty's file has colour 1" "$(cat "$STATE/alacritty-colors.toml")" 'red = "#d98b7b"'
expect_eq "the page shows the line that includes alacritty's file" "$(joined_texts "$W" theme-alacritty-line)" "general.import = [\"$STATE/alacritty-colors.toml\"]"
expect_in "GTK's file has the accent as a named colour" "$(cat "$STATE/gtk-colors.css")" "@define-color accent_color #f2b394;"
expect_eq "the page shows the GTK line with the space of the path encoded" "$(joined_texts "$W" theme-gtk-line)" "@import url(\"file://$STATE_URL/gtk-colors.css\");"
expect_eq "the page shows the line of niri" "$(joined_texts "$W" theme-niri-line)" "include \"$STATE/niri-colors.kdl\""
expect_eq "no text of the page is cut" "$(insp --json tree surface="$W" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"

# Copy puts the line on the clipboard, on the user's press only.
expect_eq "nothing is copied before the press" "$(cat "$STAND_WL_LOG")" ""
insp click surface="$W" node=#theme.program.foot-1-press >/dev/null; insp wait >/dev/null; sleep 0.2
expect_in "copy puts the line of foot on the clipboard" "$(cat "$STAND_WL_LOG")" "include=$STATE/foot-colors.ini"

# A switch that is off keeps its file as it is, while the ones that are on follow the colours.
foot_before=$(stat -c '%.9Y' "$STATE/foot-colors.ini")
insp click surface="$W" node=#settings-rows-11 >/dev/null; insp wait >/dev/null
settings_call theme set gruvbox >/dev/null 2>&1; settle
expect_eq "foot's file is not written after its switch is off" "$(stat -c '%.9Y' "$STATE/foot-colors.ini")" "$foot_before"
expect_in "foot's file keeps the colours it had" "$(cat "$STATE/foot-colors.ini")" "background=221f26"
expect_in "kitty, which is on, follows the theme" "$(cat "$STATE/kitty-colors.conf")" "color1 #cc241d"
expect_in "niri follows the theme too" "$(cat "$STATE/niri-colors.kdl")" 'active-color "#fabd2f"'
expect_eq "the page has no line for foot while it is off" "$(insp --json find surface="$W" id=theme-foot-line | grep -c '"matches":\[{')" "0"

# Themes in quick succession: the file of kitty holds the colours of the last one, and no half of another.
settings_call theme set catppuccin >/dev/null 2>&1; settings_call theme set gruvbox >/dev/null 2>&1
settings_call theme set catppuccin >/dev/null 2>&1; settle
expect_in "after quick changes kitty's file holds the last colours" "$(cat "$STATE/kitty-colors.conf")" "color15 #a6adc8"
expect_eq "and it holds no colour of an earlier theme" "$(grep -c 'cc241d' "$STATE/kitty-colors.conf")" "0"
expect_eq "no panic in the run" "$(grep -c 'panic\[' "$LOG")" "0"
finish "the colour files of the programs, their lines, copy and off"
