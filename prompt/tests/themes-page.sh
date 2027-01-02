#!/usr/bin/env bash
# The themes page chooses a theme by the mouse, by the keyboard and by a call, the choice is kept over a restart, and
# the reset goes back to soft. The colors of the shell follow the choice: the state of the theme shows them.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state"

colors() { insp --json state.get path=themes; }

settings_start
settings_call settings open themes >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_eq "the page cuts no text at the default size" "$(insp --json tree surface="$W" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"
expect_text "the page shows the family in use" "$W" "in use"

# The dots of the six families start at one x: their swatches (`{row}-colors`) share the right edge of the rows.
dot_xs=$(for i in 0 1 2 3 4 5; do bounds_of "$W" theme.family.$i-colors | awk '{ print $1 }'; done | sort -u | wc -l | tr -d ' ')
expect_eq "the dots of the six families start at one x" "$dot_xs" "1"

# A click on dot 9 of the accent row (16 dots, each a target of 14 px) chooses slot 9, and does not step the row.
read -r dx dy dw dh <<< "$(bounds_of "$W" theme.accent-colors)"
insp click surface="$W" x="$(awk -v x="$dx" 'BEGIN { print int(x + 9 * 14 + 7) }')" y="$(awk -v y="$dy" -v h="$dh" 'BEGIN { print int(y + h / 2) }')" >/dev/null
insp wait >/dev/null
expect_in "a click on dot 9 chooses slot 9" "$(colors)" '"accent":9'
# A click on the name of the accent row does nothing: a row of dots is changed by its dots, or by the keys Left and Right.
read -r nx ny nw nh <<< "$(bounds_of "$W" theme.accent-name)"
insp click surface="$W" x="$(awk -v x="$nx" -v w="$nw" 'BEGIN { print int(x + w / 2) }')" y="$(awk -v y="$ny" -v h="$nh" 'BEGIN { print int(y + h / 2) }')" >/dev/null; insp wait >/dev/null
expect_in "a click on the name of the accent row keeps slot 9" "$(colors)" '"accent":9'
expect_in "soft is the first theme in use" "$(colors)" '"name":"soft"'

# The mouse: a click on the catppuccin row chooses it.
read -r sx sy sw sh <<< "$(bounds_of "$W" theme.family.1-colors)"
insp click surface="$W" x="$(awk -v x="$sx" 'BEGIN { print int(x + 7) }')" y="$(awk -v y="$sy" 'BEGIN { print int(y + 7) }')" >/dev/null; insp wait >/dev/null
expect_in "a click chooses catppuccin" "$(colors)" '"name":"catppuccin"'
expect_in "and its background is the shell's ground" "$(colors)" '"ground":"#1e1e2eff"'
expect_in "the choice is written to the file of the themes" "$(cat "$XDG_CONFIG_HOME/themes/settings.json")" '"name": "catppuccin"'

# The keyboard: Return goes into the settings, Down moves to gruvbox, Return chooses it.
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "Enter chooses gruvbox" "$(colors)" '"name":"gruvbox"'
expect_in "the ground of gruvbox is its background" "$(colors)" '"ground":"#282828ff"'

# The choice survives a restart.
stop_shell
settings_start
expect_in "after a restart gruvbox is still in use" "$(colors)" '"name":"gruvbox"'

# A call chooses a theme; an unknown name is refused in words.
settings_call theme set "tokyo night" >/dev/null 2>&1; insp wait >/dev/null
expect_in "theme set chooses tokyo night" "$(colors)" '"name":"tokyo night"'
refused=$(settings_call theme set nope 2>&1)
expect_in "an unknown theme is refused with the names" "$refused" "theme must be one of soft, catppuccin"
expect_in "and the choice stays" "$(colors)" '"name":"tokyo night"'

# The reset: `theme reset` and the `r` key on a row both go back to soft.
settings_call theme reset >/dev/null 2>&1; insp wait >/dev/null
expect_in "theme reset goes back to soft" "$(colors)" '"name":"soft"'
expect_in "soft's ground is the shell's own" "$(colors)" '"ground":"#221f26ff"'

settings_call theme set gruvbox >/dev/null 2>&1; insp wait >/dev/null
settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=r >/dev/null; insp wait >/dev/null
expect_in "r on a family row goes back to soft" "$(colors)" '"name":"soft"'

finish "the themes page chooses, keeps and resets a theme"
