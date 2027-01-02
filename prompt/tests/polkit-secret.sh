#!/usr/bin/env bash
# The typed password is in no output of the shell, and it is forgotten at the end of a question: the next one starts with
# an empty field. Escape refuses the question that is shown.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-two.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)
error_is() { insp find surface="$P" id=polkit-error | grep -q "$1"; }

insp click surface="$P" node=#polkit-field >/dev/null
insp type surface="$P" text=hunter2 >/dev/null
expect_in "the typed text is kept for the question" "$(insp --json state.get path=polkit)" '"typed_for":1'

# Escape refuses the first question: the second one is shown, with an empty field.
insp key surface="$P" key=Escape >/dev/null
insp wait >/dev/null
expect_text "the second question is shown once the first is refused" "$P" "Second"
expect_in "the next question starts with an empty field" "$(insp --json state.get path=polkit)" '"typed":""'
expect_in "and with no question typed for" "$(insp --json state.get path=polkit)" '"typed_for":-1'

insp click surface="$P" node=#polkit-field >/dev/null
insp type surface="$P" text=s3cret-words >/dev/null
expect_in "the field shows one dot for each character while the password is typed" "$(insp --json find id=polkit-field)" '"text":"••••••••••••"'
expect_in "the state keeps the text as a secret" "$(insp --json state.get path=polkit)" '"typed":"<secret text>"'
insp key surface="$P" key=Return >/dev/null
wait_until error_is 'wrong password'

# Every answer of the shell, and the files of the run, are searched for the two texts typed above.
insp tree >"$TMP/all.txt" 2>&1
insp --json tree >>"$TMP/all.txt" 2>&1
insp logs >>"$TMP/all.txt" 2>&1
insp --json logs >>"$TMP/all.txt" 2>&1
insp --json state.get path=polkit >>"$TMP/all.txt" 2>&1
insp state.get path=polkit >>"$TMP/all.txt" 2>&1
insp find type=TextField >>"$TMP/all.txt" 2>&1
insp --json find type=TextField >>"$TMP/all.txt" 2>&1
insp --json find id=polkit-field >>"$TMP/all.txt" 2>&1
insp fake.log service=dbus >>"$TMP/all.txt" 2>&1
insp --json reload.status >>"$TMP/all.txt" 2>&1
cat "$LOG" "$FAKE_LOG" >>"$TMP/all.txt" 2>/dev/null
for secret in hunter2 s3cret-words; do
  expect_not_in "the password $secret is in no answer, log or file" "$(cat "$TMP/all.txt")" "$secret"
done

finish "the typed password is in no output, and the next question starts empty"
