#!/usr/bin/env bash
# The Home Manager module (`nix/home-manager.nix`), evaluated with stand-ins for Home Manager's options (`nix/test-home-manager.nix`):
# the unit and its start line, the defaults and palette files in the store, the lock command, the errors of a mistake. The start
# line of the unit runs a headless shell; its settings come from the read-only defaults file, the user's own changes go to
# the user's file, and a reset shows the defaults again.
source "$(dirname "$0")/lib.sh"

NIXF="$ROOT/nix/test-home-manager.nix"
NP=$(nix flake prefetch --json nixpkgs 2>/dev/null | jq -r .storePath)
if [ -z "$NP" ]; then
  FAILED+=("nix cannot fetch nixpkgs: the module cannot be evaluated")
  finish_now "module-home-manager"
fi

# ev ATTR: the value of ATTR of the test, as JSON (nothing is built).
ev() { nix-instantiate --eval --strict --json --argstr nixpkgs "$NP" "$NIXF" -A "$1" 2>/dev/null; }
# built ATTR: builds the package ATTR of the test and prints its store path.
built() { nix-build --no-out-link --argstr nixpkgs "$NP" "$NIXF" -A "$1" 2>/dev/null; }

UNIT=$(ev unit)
expect_eq "the unit restarts after a crash" "$(jq -r .Service.Restart <<<"$UNIT")" "on-failure"
expect_eq "the restart comes one second after the crash" "$(jq -r .Service.RestartSec <<<"$UNIT")" "1"
expect_eq "at most five starts in a minute" "$(jq -r '"\(.Unit.StartLimitBurst) \(.Unit.StartLimitIntervalSec)"' <<<"$UNIT")" "5 60"
expect_eq "the unit is part of the graphical session" "$(jq -r '"\(.Unit.PartOf[0]) \(.Unit.After[0]) \(.Install.WantedBy[0])"' <<<"$UNIT")" "graphical-session.target graphical-session.target graphical-session.target"
expect_in "the start line runs the shell without a reload" "$(jq -r .Service.ExecStart <<<"$UNIT")" "/bin/kachel run --no-reload /nix/store/"

# The configuration of the test gives every setting the look has, in the defaults file, and nothing else.
DEFAULTS=$(built defaultsJson)
expect_eq "the defaults file holds the settings of the configuration" \
  "$(jq -S -c . "$DEFAULTS")" \
  '{"look":{"corners":12,"density":"roomy","floating":true,"font":"DejaVu Sans","font_size":14,"transparency":25}}'
expect_eq "a configuration without settings installs no defaults file" "$(ev bareFiles)" "[]"
expect_eq "the palette file is installed as it is" "$(cat "$(built paletteFile)")" '{"background": "#101820"}'
expect_eq "the defaults file is in the store, and read-only" "$([ -w "$DEFAULTS" ] && echo writable || echo read-only)" "read-only"

# A name or a value the shell does not know stops the evaluation, with the reason in words.
ERR=$(nix-instantiate --eval --strict --argstr nixpkgs "$NP" --argstr wrong name "$NIXF" -A mistake 2>&1)
expect_eq "a wrong name stops the evaluation" "$?" "1"
expect_in "a wrong name is told in words" "$ERR" "programs.prompt.settings.look.cornrs' does not exist"
ERR=$(nix-instantiate --eval --strict --argstr nixpkgs "$NP" --argstr wrong type "$NIXF" -A mistake 2>&1)
expect_in "a wrong type is told in words" "$ERR" "programs.prompt.settings.look.corners' is not of type"

# The names the module accepts are the names of the shell's look settings (`look/look.kl`, the type `Own`): no name is kept twice
# without a test. The shell cannot list them itself, as a value that is not set is not printed.
SHELL_NAMES=$(awk '/^pub type Own/ {on = 1} on {print} on && /}/ {exit}' "$ROOT/look/look.kl" | grep -oE '[a-z_]+: Option' | sed 's/: Option//' | sort)
MODULE_NAMES=$(ev lookNames | jq -r '.[]' | sort)
expect_eq "the module accepts exactly the look settings of the shell" "$MODULE_NAMES" "$SHELL_NAMES"

# The module off: nothing of it is set.
expect_eq "the module off sets no service" "$(ev disabledServices)" "{}"
expect_eq "the module off sets no file" "$(ev disabledFiles)" "{}"
expect_eq "the module off installs no package" "$(ev disabledPackages)" "[]"

# The lock command: it exists when the lock is enabled, and it runs the lock screen of the shell's folder.
expect_in "the lock command is a package of its own" "$(ev packageNames)" '"kachel-lock"'
expect_eq "without the lock enabled there is no lock command" "$(ev barePackageNames)" '["kachel"]'
LOCKBIN=$(built kachelLock)/bin/kachel-lock
expect_in "the lock command runs the lock folder of the shell" "$(cat "$LOCKBIN")" '/bin/kachel lock /nix/store/'
expect_in "the lock command passes its arguments on" "$(cat "$LOCKBIN")" '/lock "$@"'

# The start line of the unit, run as it is (with --headless and the socket of the test added), starts the shell.
STANDIN=$(built standIn)
EXEC=$(jq -r .Service.ExecStart <<<"$UNIT")
expect_eq "the start line runs the package that the test builds" "${EXEC%% run *}" "$STANDIN/bin/kachel"
export KACHEL_BIN=$(command -v kachel)
export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/kachel"
# As the module does it: a link to the read-only defaults file in the store.
ln -s "$DEFAULTS" "$XDG_CONFIG_HOME/kachel/defaults.json"
DEFAULTS_HASH=$(sha256sum "$DEFAULTS" | cut -d ' ' -f 1)

$EXEC --headless --inspect-socket "$SOCK" >"$LOG" 2>&1 &
PID=$!
for i in $(seq 1 200); do
  if [ -S "$SOCK" ] && insp tree >/dev/null 2>&1; then break; fi
  if ! kill -0 "$PID" 2>/dev/null; then break; fi
  sleep 0.05
done
if ! insp tree >/dev/null 2>&1; then
  FAILED+=("the start line did not start the shell: $(head -c 400 "$LOG")")
  finish_now "module-home-manager"
fi

settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_text "the unit's shell shows the corners of the defaults file" "$W" "12 px"

insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_text "the user sets the corners to 14" "$W" "14 px"
expect_eq "the user's change goes to the user's file" "$(jq -c . "$XDG_CONFIG_HOME/kachel/settings.json" | jq -c '.look.corners')" "14"
expect_eq "the defaults file is not written by the change" "$(readlink "$XDG_CONFIG_HOME/kachel/defaults.json")" "$DEFAULTS"
expect_eq "the store file is unchanged" "$(sha256sum "$DEFAULTS" | cut -d ' ' -f 1)" "$DEFAULTS_HASH"

insp key surface="$W" key=r >/dev/null; insp wait >/dev/null
expect_text "r takes the user's value away, and the defaults show again" "$W" "12 px"
expect_eq "the user's file holds no corners after the reset" "$(jq -c '.look // {} | has("corners")' "$XDG_CONFIG_HOME/kachel/settings.json")" "false"
stop_shell

# The lock command starts the lock screen of the shell: a headless lock with the fakes of a session.
export XDG_CONFIG_HOME="$TMP/config"
"$LOCKBIN" --headless --inspect-socket "$SOCK" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake lock="$FAKES/lock.json" >"$LOG" 2>&1 &
PID=$!
for i in $(seq 1 200); do
  if [ -S "$SOCK" ] && insp tree >/dev/null 2>&1; then break; fi
  if ! kill -0 "$PID" 2>/dev/null; then break; fi
  sleep 0.05
done
expect_in "the lock command shows the lock screen" "$(insp find surface=lock-DP-1 type=TextField 2>/dev/null)" "TextField"
stop_shell

finish "the Home Manager module starts the shell and the lock, and its defaults stay read-only"
