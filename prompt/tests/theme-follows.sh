#!/usr/bin/env bash
# The look is one state: a change of it while the shell runs reaches the bar, with its colours easing to the new ones.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"

before=$(insp --json tree surface=bar-DP-1)
expect_in "the bar starts on the ground of the look" "$before" '"Fill":"#221f26ff"'

# The look as the shell holds it, with the ground changed: the values are those of `state.get path=theme`.
look=$(insp --json state.get path=theme | sed -E 's/.*"state":\{"look":(.*),"bar_bottom".*/\1/')
expect_in "the look was read" "$look" '"colors":{'
changed=$(printf '%s' "$look" | sed 's/"ground":"#221f26ff"/"ground":"#102030ff"/')
expect_in "the ground was changed" "$changed" '"ground":"#102030ff"'

insp state.set path=theme name=look value="$changed" >/dev/null
insp clock.advance settle=true >/dev/null
after=$(insp --json tree surface=bar-DP-1)
expect_in "the bar takes the new ground" "$after" '"Fill":"#102030ff"'
expect_not_in "the old ground is gone from the bar" "$after" '"Fill":"#221f26ff"'

finish
