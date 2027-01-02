#!/usr/bin/env bash
# A made-up password is typed in each place that takes a secret: the Wi-Fi password in the panel's dialog, the password of a
# hidden network on the settings page, the password of polkit, the password of the lock screen, and the PIN and the passkey of
# a pairing. After each, no output of the shell holds it: the inspector's tree, state and logs, the shell's stdout and stderr,
# and no file below the configuration, state and cache folders. The log of the fakes may hold it only in the call that carries
# it on: AddAndActivateConnection for a Wi-Fi join (NetworkManager), and the reply of BlueZ's agent for a PIN or a passkey
# (RequestPinCode, RequestPasskey). Polkit's helper gets its password on its standard input, which no fake records; the lock
# checks its password with its own fake and keeps it nowhere.
source "$(dirname "$0")/lib.sh"

WIFI="wifi-Pw-4471"
HIDDEN="hidden-Pw-5520"
POLKIT="polkit-Pw-8813"
LOCKPW="lock-Pw-9927"
PIN="7391508"
PASSKEY="482910"

# The folders of the shell live below the test's own folder, so that a file of the user is never read or written.
export HOME="$TMP/home"
export XDG_STATE_HOME="$TMP/state"
export XDG_CACHE_HOME="$TMP/cache"

# fresh: a run starts with no files of the one before.
fresh() {
  rm -rf "$TMP/config" "$TMP/state" "$TMP/cache" "$HOME" "$FAKE_LOG" "$LOG" "$SOCK"
  mkdir -p "$HOME"
}

# checks PLACE SECRET ALLOWED STATE...: searches every output of the running shell, its files and the fake log for SECRET.
# ALLOWED is the pattern of the fake's lines that may hold it; those lines are left out of the search. STATE... are the paths
# of the states of the place, which the inspector answers for.
checks() {
  local place="$1" secret="$2" allowed="$3" out p
  shift 3
  out=$(
    insp tree
    insp --json tree
    insp logs
    insp --json logs
    for p in "$@"; do
      insp state.get path="$p"
      insp --json state.get path="$p"
    done
    cat "$LOG"
    grep -v -E "$allowed" "$FAKE_LOG" 2>/dev/null
    find "$TMP/config" "$TMP/state" "$TMP/cache" "$HOME" -type f -exec cat {} + 2>/dev/null
  )
  expect_not_in "$place: the secret is in no output, state, log or file" "$out" "$secret"
}

# wifi: the password of a secured network that is not saved, typed in the dialog of the panel; Return joins with it.
place_wifi() {
  fresh
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
  insp wait >/dev/null
  insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
  local s1 d1
  s1=$(stage_of DP-1)
  insp click surface="$s1" node=#network-items-4 >/dev/null; settle
  d1=$(surface_of network-dialog)
  insp click surface="$d1" node=#network-password >/dev/null; settle
  insp type surface="$d1" text="$WIFI" >/dev/null; settle
  checks "the Wi-Fi password while it is typed" "$WIFI" "AddAndActivateConnection" network
  insp key surface="$d1" key=Return >/dev/null; settle
  expect_in "the Wi-Fi join carries the password to NetworkManager" "$(cat "$FAKE_LOG")" "$WIFI"
  checks "the Wi-Fi password after the join" "$WIFI" "AddAndActivateConnection" network
  stop_shell
}

# hidden: the password of a hidden network, typed on the settings page of the network; Return joins with it.
place_hidden() {
  fresh
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
  insp wait >/dev/null
  settings_call settings open network >/dev/null 2>&1; insp wait >/dev/null
  local w
  w=$(settings_window)
  insp click surface="$w" node=#network.hidden-fold >/dev/null; settle
  insp click surface="$w" node=#hidden-name-value >/dev/null; settle
  insp type surface="$w" text=Cabin >/dev/null; settle
  insp click surface="$w" node=#hidden-password-value >/dev/null; settle
  insp type surface="$w" text="$HIDDEN" >/dev/null; settle
  checks "the hidden network's password while it is typed" "$HIDDEN" "AddAndActivateConnection" network settings
  insp key surface="$w" key=Return >/dev/null; settle
  expect_in "the hidden join carries the password to NetworkManager" "$(cat "$FAKE_LOG")" "$HIDDEN"
  checks "the hidden network's password after the join" "$HIDDEN" "AddAndActivateConnection" network settings
  stop_shell
}

# polkit: the password of an administrator question, typed in its field; Return answers it (a wrong one is refused in words).
place_polkit() {
  fresh
  export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1
  start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-two.json" --fake-log="$FAKE_LOG"
  insp clock.advance by=1500 >/dev/null
  local dialog_shown P
  dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
  wait_until dialog_shown
  insp wait >/dev/null
  P=$(surface_of polkit-dialog)
  insp click surface="$P" node=#polkit-field >/dev/null
  insp type surface="$P" text="$POLKIT" >/dev/null
  checks "the polkit password while it is typed" "$POLKIT" "NO_FAKE_LINE_HOLDS_IT" polkit
  insp key surface="$P" key=Return >/dev/null
  insp wait >/dev/null
  sleep 1; insp wait >/dev/null
  checks "the polkit password after the answer" "$POLKIT" "NO_FAKE_LINE_HOLDS_IT" polkit
  stop_shell
}

# lock: the password of the lock screen, typed in its field and checked (it is wrong for the fake, so the lock stays).
place_lock() {
  fresh
  start_lock "$ROOT/lock" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake lock="$FAKES/lock.json"
  insp type surface=lock-DP-1 text="$LOCKPW" >/dev/null
  checks "the lock password while it is typed" "$LOCKPW" "NO_FAKE_LINE_HOLDS_IT" main
  insp key surface=lock-DP-1 key=Return >/dev/null 2>&1
  insp wait >/dev/null
  checks "the lock password after the check" "$LOCKPW" "NO_FAKE_LINE_HOLDS_IT" main
  stop_shell
}

# pairing KIND SECRET: a pairing that asks for a code of KIND (pin or passkey), the code typed in its field and sent by Return.
place_pairing() {
  local kind="$1" secret="$2" Q
  fresh
  start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-$kind.json" --fake-log="$FAKE_LOG"
  insp wait >/dev/null
  settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
  local w i
  w=$(settings_window)
  insp key surface="$w" key=Return >/dev/null; insp wait >/dev/null
  for i in 1 2; do insp key surface="$w" key=Down >/dev/null; insp wait >/dev/null; done
  insp key surface="$w" key=Return >/dev/null; insp wait >/dev/null
  insp clock.advance by=4000 >/dev/null 2>&1; insp wait >/dev/null
  wait_until sh -c "insp --json find id=bluetooth-code | grep -q panel-" 2>/dev/null
  Q=$(surface_of bluetooth-code)
  insp click surface="$Q" node=#bluetooth-code >/dev/null; settle
  insp type surface="$Q" text="$secret" >/dev/null; settle
  checks "the $kind while it is typed" "$secret" "Request(PinCode|Passkey)" bluetooth settings
  insp key surface="$Q" key=Return >/dev/null; settle
  expect_in "the $kind goes back to BlueZ" "$(cat "$FAKE_LOG")" "$secret"
  checks "the $kind after it went back" "$secret" "Request(PinCode|Passkey)" bluetooth settings
  stop_shell
}

place_wifi
place_hidden
place_polkit
place_lock
place_pairing pin "$PIN"
place_pairing passkey "$PASSKEY"

finish "the secrets of the Wi-Fi, the hidden network, polkit, the lock, the PIN and the passkey are in no output"
