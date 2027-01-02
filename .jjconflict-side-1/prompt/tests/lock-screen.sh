#!/usr/bin/env bash
# The lock screen: every monitor shows the clock, the date and the battery of the computer; the field with the prompt is on
# the focused monitor only. A refused password gives its reason under the field in words and shakes the field once; three
# refusals in a row make the field wait 3 s. A right password opens the session (the program ends with 0).
source "$(dirname "$0")/lib.sh"

# A see-through look: behind a lock screen there is only black, so its ground stays solid (checked below).
mkdir -p "$TMP/config/kachel"
printf '{"look": {"transparency": 40}}' > "$TMP/config/kachel/settings.json"
start_lock "$ROOT/lock" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json" --fake lock="$FAKES/lock.json"

expect_text "the first monitor shows the clock" lock-DP-1 "14:32"
expect_text "the second monitor shows the clock too" lock-DP-2 "14:32"
expect_text "the date is below it, in lower case" lock-DP-1 "saturday 02 january"
expect_text "the battery is at the bottom right, where the computer has one" lock-DP-1 "84 %"
expect_node "the field is on the focused monitor" lock-DP-1 password
expect_no_node "the field is not on the other monitor" lock-DP-2 password
expect_text "the prompt stands in front of the field" lock-DP-1 "❯"
expect_eq "the ground of the lock screen is solid in a see-through look" "$(insp --json tree surface=lock-DP-1 | grep -oE '"Fill":"#[0-9a-f]{8}"' | head -1)" '"Fill":"#221f26ff"'
expect_in "the clock is 72 px" "$(insp --json tree surface=lock-DP-1)" '"size":72.0'
expect_in "the clock is in a light weight" "$(insp --json tree surface=lock-DP-1)" '"weight":300'
expect_in "the clock is in the font of the shell, as the bar is" "$(insp --json tree surface=lock-DP-1)" '"font":"Cascadia Mono"'
clock=$(bounds_of lock-DP-1 lock-clock); date=$(bounds_of lock-DP-1 lock-date); pill=$(bounds_of lock-DP-1 password-pill)
expect_num "the date stands 10 px below the clock" "$(awk -v a="$clock" -v b="$date" 'BEGIN { split(a, c, " "); split(b, d, " "); print d[2] - (c[2] + c[4]) }')" "10"
expect_num "the field stands 32 px below the date" "$(awk -v a="$date" -v b="$pill" 'BEGIN { split(a, c, " "); split(b, d, " "); print d[2] - (c[2] + c[4]) }')" "32"
expect_num "the field pill is 300 px wide, with its prompt" "$(bounds_of lock-DP-1 password-pill | awk '{ print $3 }')" "300"

insp type surface=lock-DP-1 text=wrong >/dev/null
insp key surface=lock-DP-1 key=Return >/dev/null
insp clock.advance by=100 >/dev/null
expect_in "while the check runs the prompt breathes (its opacity moves)" "$(insp --json tree surface=lock-DP-1)" '"property":"opacity"'
insp clock.advance by=300 >/dev/null
expect_text "a wrong password gives its reason under the field" lock-DP-1 "wrong password"
expect_eq "the field is empty again for the next try" "$(insp --json find surface=lock-DP-1 id=password | grep -oE '"text":"[^"]*"' | head -1)" '"text":""'
insp clock.advance by=50 >/dev/null
expect_in "the refusal shakes the field" "$(insp --json tree surface=lock-DP-1)" '"property":"translate_x"'
insp clock.advance by=1000 >/dev/null
expect_no_text "the shake is over after its time" lock-DP-1 "Checking..."

for n in 2 3; do
  insp type surface=lock-DP-1 text=x$n >/dev/null
  insp key surface=lock-DP-1 key=Return >/dev/null
  insp clock.advance by=300 >/dev/null
done
expect_text "three refusals in a row make the field wait" lock-DP-1 "wait 3 s"
insp type surface=lock-DP-1 text=hunter2 >/dev/null
insp key surface=lock-DP-1 key=Return >/dev/null
insp clock.advance by=300 >/dev/null
expect_text "while it waits a right password is not checked" lock-DP-1 "wait 3 s"
insp clock.advance by=3000 >/dev/null
expect_no_text "after 3 s the field takes the password again" lock-DP-1 "wait 3 s"
expect_in "the field has the focus again after the wait, without a click" "$(insp --json tree surface=lock-DP-1)" '"id":"password","focused":true'

insp type surface=lock-DP-1 text=hunter2 >/dev/null
insp key surface=lock-DP-1 key=Return >/dev/null
insp clock.advance by=2000 >/dev/null 2>&1
wait_exit
expect_status "the right password opens the session, and the program ends with 0" "$?" "0"
PID=""

finish "the lock screen"
