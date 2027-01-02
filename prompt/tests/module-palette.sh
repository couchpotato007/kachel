#!/usr/bin/env bash
# A Home Manager palette is the initial choice only: it is read from its read-only config file, and the user's own choice wins.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state"

FILE="$TMP/config/kachel/palette.json"
mkdir -p "$(dirname "$FILE")"
readonly_input() {
  local name="$1" source="$2" path
  if command -v nix >/dev/null 2>&1 && path=$(nix store add --mode flat --name "$name" "$source" 2>/dev/null); then
    printf '%s' "$path"
  else
    chmod 444 "$source"
    printf '%s' "$source"
  fi
}
printf '{"background":"#101820","foreground":"#e0e0e0","color0":"#101820","color1":"#e0e0e0","color2":"#e0e0e0","color3":"#e0e0e0","color4":"#e0e0e0","color5":"#e0e0e0","color6":"#e0e0e0","color7":"#e0e0e0","color8":"#101820","color9":"#e0e0e0","color10":"#e0e0e0","color11":"#e0e0e0","color12":"#e0e0e0","color13":"#e0e0e0","color14":"#e0e0e0","color15":"#e0e0e0"}' > "$TMP/palette-source.json"
PALETTE_STORE_PATH=$(readonly_input palette.json "$TMP/palette-source.json")
ln -s "$PALETTE_STORE_PATH" "$FILE"
PALETTE_HASH=$(sha256sum "$PALETTE_STORE_PATH" | cut -d ' ' -f 1)

settings_start
colors() { insp state.get path=themes; }
expect_in "the read-only palette is the default at start" "$(colors)" '"ground":"#101820ff"'
expect_eq "the module palette does not create a user theme settings file" "$([ -e "$XDG_CONFIG_HOME/themes/settings.json" ] && echo yes || echo no)" "no"
expect_eq "the config palette remains a symlink to its store source" "$(readlink "$FILE")" "$PALETTE_STORE_PATH"

sed 's/#101820/#303840/g' "$PALETTE_STORE_PATH" > "$TMP/user-palette.json"
settings_call theme palette "$TMP/user-palette.json" >/dev/null 2>&1
insp wait >/dev/null
expect_in "the user's explicit palette takes precedence" "$(colors)" '"ground":"#303840ff"'
stop_shell
settings_start
expect_in "the user's explicit palette survives a restart" "$(colors)" '"ground":"#303840ff"'

settings_call theme palette "" >/dev/null 2>&1
insp wait >/dev/null
expect_in "clearing the palette returns to the built-in theme" "$(colors)" '"ground":"#221f26ff"'
stop_shell
settings_start
expect_in "an explicit empty palette stays cleared after restart" "$(colors)" '"ground":"#221f26ff"'
settings_call theme reset >/dev/null 2>&1
insp wait >/dev/null
expect_in "theme reset restores the module palette default" "$(colors)" '"ground":"#101820ff"'
expect_eq "changing the theme does not edit the read-only palette" "$(sha256sum "$PALETTE_STORE_PATH" | cut -d ' ' -f 1)" "$PALETTE_HASH"

finish "the module palette is a read-only default"
