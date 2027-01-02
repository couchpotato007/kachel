#!/usr/bin/env bash
# The guide `README.md` of the shell: every call in its tables and in the niri block is offered by the running shell, every key
# of its keys table is on the status line of its surface, the defaults of its settings table are the values in use, the files
# it names are written, and its pictures exist.
source "$(dirname "$0")/lib.sh"

README="$ROOT/README.md"
# The section of the README between two headings, for example `section "## Calls" "## Keys"`.
section() { awk -v a="$1" -v b="$2" 'index($0, a) == 1 {on = 1; next} on && index($0, b) == 1 {exit} on' "$README"; }

export XDG_CONFIG_HOME="$TMP/config"
export XDG_STATE_HOME="$TMP/state"
mkdir -p "$XDG_CONFIG_HOME/kachel"
settings_start

CALLS=$(kachel call --socket "$SOCK" --list)

# Calls: the table, and the calls of the niri block (`spawn "kachel" "call" TARGET NAME`).
while IFS= read -r call; do
  [ -z "$call" ] && continue
  target=${call%% *}; rest=${call#* }; name=${rest%% *}
  expect_eq "the call $target $name is offered" "$(printf '%s\n' "$CALLS" | grep -cE "^$target $name([(: ]|\$)")" "1"
done < <(section "## Calls" "## Keys" | grep '^| `' | sed -E 's/^\| `([^`]*)`.*/\1/')

while IFS= read -r line; do
  words=$(printf '%s' "$line" | sed -E 's/.*spawn "kachel" "call" ([^{;]*).*/\1/' | tr -d '"')
  target=${words%% *}; rest=${words#* }; name=${rest%% *}
  expect_eq "the niri key calls $target $name" "$(printf '%s\n' "$CALLS" | grep -cE "^$target $name([(: ]|\$)")" "1"
done < <(section '```kdl' '```' | grep 'spawn "kachel" "call"')

# Keys: each key of a surface is on its status line while the surface is open.
keys_of() { section "## Keys" "## Settings" | grep "^| $1 |" | sed -E 's/^\| [^|]*\| `([^`]*)`.*/\1/'; }
check_keys() {
  local surface="$1" texts="$2" key
  for key in $(keys_of "$surface" | tr ' ' '_'); do
    key=${key//_/ }
    expect_in "the $surface shows the key $key on its status line" "$texts" "text=\"$key\""
  done
}

settings_call settings open look >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
# The keys of the page pane, then of the content pane (Return moves into the page).
SETTINGS_TEXTS=$(insp find surface="$W" type=Text)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
SETTINGS_TEXTS="$SETTINGS_TEXTS
$(insp find surface="$W" type=Text)"
check_keys "settings window" "$SETTINGS_TEXTS"
settings_call settings close >/dev/null 2>&1; insp wait >/dev/null

settings_call launcher open >/dev/null 2>&1; insp wait >/dev/null
LAUNCHER=$(insp --json find id=launcher | grep -oE '"surface":"panel-[0-9]+"' | grep -oE 'panel-[0-9]+' | head -1)
check_keys "launcher" "$(insp find surface="$LAUNCHER" type=Text)"
settings_call launcher close >/dev/null 2>&1; insp wait >/dev/null

settings_call panels toggle control >/dev/null 2>&1; insp wait >/dev/null
CONTROL=$(insp --json find id=tile-do-not-disturb | grep -oE '"surface":"panel-[0-9]+"' | grep -oE 'panel-[0-9]+' | head -1)
check_keys "control panel" "$(insp find surface="$CONTROL" type=Text)"
settings_call panels close >/dev/null 2>&1; insp wait >/dev/null

# The defaults: the settings table gives the values in use when nothing is set.
IN_USE=$(insp state.get path=settings | grep 'derived look_now' | sed -E 's/^derived look_now = //')
while IFS='|' read -r _ name key default _; do
  key=$(printf '%s' "$key" | tr -d ' `'); default=$(printf '%s' "$default" | sed -E 's/^ *`?//; s/`? *$//')
  case "$key" in look.*) ;; *) continue ;; esac
  field=${key#look.}
  expect_eq "the built-in $field is the table's default" "$(jq -r --arg f "$field" '.[$f] | tostring' <<<"$IN_USE")" "$default"
done < <(section "## Settings" "## Files" | grep '^| [a-z]' | grep -v '^| Setting')

# The files the table names are written by the shell.
theme_file="$XDG_CONFIG_HOME/themes/settings.json"
settings_call theme set gruvbox >/dev/null 2>&1; insp wait >/dev/null; sleep 0.3
expect_eq "the themes file is written by a choice of the colours" "$([ -f "$theme_file" ] && echo yes || echo no)" "yes"
settings_call settings open look >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_eq "the settings file is written by a change in the window" "$([ -f "$XDG_CONFIG_HOME/kachel/settings.json" ] && echo yes || echo no)" "yes"
expect_eq "the colour file for niri is in the state folder" "$([ -f "$XDG_STATE_HOME/prompt/niri-colors.kdl" ] && echo yes || echo no)" "yes"

# The pictures that the guide shows exist.
while IFS= read -r picture; do
  expect_eq "the picture $picture exists" "$([ -f "$ROOT/$picture" ] && echo yes || echo no)" "yes"
done < <(grep -oE '\(guide/[^)]*\.png\)' "$README" | tr -d '()')

stop_shell
finish "the guide's calls, keys, defaults, files and pictures are the shell's"
