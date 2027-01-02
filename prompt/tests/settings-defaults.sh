#!/usr/bin/env bash
# The defaults file lies below the file of the user: what the user has not set comes from it, `r` takes the user's value
# away so that the defaults show again, and a later change of the defaults reaches the values the user did not set.
source "$(dirname "$0")/lib.sh"

FILE_DIR="$TMP/config/kachel"
STORE_DIR="$TMP/store"
mkdir -p "$FILE_DIR" "$STORE_DIR"
readonly_input() {
  local name="$1" source="$2" path
  if command -v nix >/dev/null 2>&1 && path=$(nix store add --mode flat --name "$name" "$source" 2>/dev/null); then
    printf '%s' "$path"
  else
    chmod 444 "$source"
    printf '%s' "$source"
  fi
}
printf '{"look": {"corners": 12}}' > "$STORE_DIR/defaults-v1.json"
DEFAULTS_V1_PATH=$(readonly_input defaults-v1.json "$STORE_DIR/defaults-v1.json")
ln -s "$DEFAULTS_V1_PATH" "$FILE_DIR/defaults.json"
DEFAULTS_V1_HASH=$(sha256sum "$DEFAULTS_V1_PATH" | cut -d ' ' -f 1)

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_text "the defaults file gives the corners" "$W" "12 px"
expect_text "the preset row says own: the defaults are not a preset" "$W" "own"
expect_eq "nothing of the user is in the file" "$([ -e "$FILE_DIR/settings.json" ] && echo yes || echo no)" "no"

insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_text "the user sets the corners to 14" "$W" "14 px"

# The defaults change: the value the user set stays, the one he did not set follows the defaults.
printf '{"look": {"corners": 4, "density": "roomy"}}' > "$STORE_DIR/defaults-v2.json"
DEFAULTS_V2_PATH=$(readonly_input defaults-v2.json "$STORE_DIR/defaults-v2.json")
ln -sfn "$DEFAULTS_V2_PATH" "$FILE_DIR/defaults.json"
sleep 1
insp wait >/dev/null
expect_text "a user's value wins over a later change of the defaults" "$W" "14 px"
expect_text "a later change of the defaults reaches the density the user did not set" "$W" "roomy"

insp key surface="$W" key=r >/dev/null; insp wait >/dev/null
expect_text "r takes the user's value away, and the defaults show again" "$W" "4 px"
expect_eq "reset leaves the defaults symlink untouched" "$(readlink "$FILE_DIR/defaults.json")" "$DEFAULTS_V2_PATH"
expect_eq "the original store file stayed unchanged" "$(sha256sum "$DEFAULTS_V1_PATH" | cut -d ' ' -f 1)" "$DEFAULTS_V1_HASH"
expect_eq "reset did not change the current store file" "$(sha256sum "$DEFAULTS_V2_PATH" | cut -d ' ' -f 1)" "$(printf '{\"look\": {\"corners\": 4, \"density\": \"roomy\"}}' | sha256sum | cut -d ' ' -f 1)"
stop_shell

# A broken defaults file is shown, and the values are the built-in ones.
printf '{"look": {"corners": "many"}}' > "$STORE_DIR/defaults-broken.json"
DEFAULTS_BROKEN_PATH=$(readonly_input defaults-broken.json "$STORE_DIR/defaults-broken.json")
ln -sfn "$DEFAULTS_BROKEN_PATH" "$FILE_DIR/defaults.json"
settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_in "a broken defaults file is shown with its reason" "$(insp find surface="$W" id=settings-problem)" "defaults file:"
expect_text "and the built-in corners are in use" "$W" "16 px"
stop_shell

finish "the defaults file lies below the file of the user"
