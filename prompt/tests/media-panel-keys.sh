#!/usr/bin/env bash
# The media panel by keyboard alone: the arrows move the focus over the buttons, the place and the rows; Enter presses; Left and
# Right jump 5 s on the place; a track without a length has no place to focus; Escape closes the panel.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json"
insp wait >/dev/null

s1=$(stage_of DP-1)
insp click surface=bar-DP-1 node=#media-pill >/dev/null
insp wait >/dev/null
press() { insp key surface="$s1" key="$1" "${@:2}"; }
focus() { insp --json state.get path=media | grep -oE '"focus":[0-9]+' | grep -oE '[0-9]+$'; }
sent() { cat "$FAKE_LOG" 2>/dev/null; }
# The place of the last SetPosition, in microseconds; empty when none was sent.
last_place() { sent | grep -F '"method":"SetPosition"' | tail -1 | grep -oE 'Int64":[0-9]+' | grep -oE '[0-9]+$'; }
# row_of NAME: the index of the row of the list with this name, found by the name, since the players come in the order they came.
row_of() {
  local i
  for i in 0 1 2; do
    if insp --json find surface="$s1" id="media-players-$i-name" | grep -qF "\"text\":\"$1\""; then echo "$i"; return; fi
  done
}

expect_eq "the previous button has the focus when the panel opens" "$(focus)" "0"
press Down >/dev/null
expect_eq "Down moves the focus to the play button" "$(focus)" "1"
press Return >/dev/null
expect_in "Enter on the play button sends PlayPause" "$(sent)" '"method":"PlayPause"'
press j >/dev/null; press Return >/dev/null
expect_in "j moves on, and Enter sends Next" "$(sent)" '"method":"Next"'

# The place: Down reaches it, Right jumps 5 s on, Left jumps back from there.
press Down >/dev/null
expect_eq "Down moves the focus to the place" "$(focus)" "3"
press Right >/dev/null
forward=$(last_place)
expect_eq "Right sends a place of 47 s or more, and of less than 50 s" \
  "$([ "$forward" -ge 47000000 ] && [ "$forward" -lt 50000000 ] && echo yes)" "yes"
press Left >/dev/null
back=$(last_place)
# The fake sends no Seeked signal, so the place is read again from the last one the player gave: Left goes back from that.
expect_eq "Left sends a place before the one Right sent" "$([ "$back" -lt "$forward" ] && echo yes)" "yes"

# Along the buttons Right moves the focus, Home and End go to the first and the last item.
press Up >/dev/null
expect_eq "Up moves the focus back to the play button" "$(focus)" "2"
press Right >/dev/null
expect_eq "Right on the last button keeps the focus on it" "$(focus)" "2"
press Home >/dev/null
expect_eq "Home goes to the previous button" "$(focus)" "0"
press End >/dev/null
expect_eq "End goes to the last row of the list" "$(focus)" "6"
press Home >/dev/null

# A row is chosen by Enter: the row of the radio is 4 plus its index down from the previous button.
for n in $(seq 1 $((4 + $(row_of radio)))); do press Down >/dev/null; done
press Return >/dev/null
expect_in "Enter on a row chooses its player" "$(insp --json state.get path=media)" '"chosen":"org.mpris.MediaPlayer2.radio"'
expect_text "the chosen track is shown" "$s1" "radio"
expect_text "a track without a length shows live" "$s1" "live"
press Home >/dev/null
press Down >/dev/null; press Down >/dev/null
expect_eq "two Downs from the previous button reach the next one" "$(focus)" "2"
press Down >/dev/null
expect_eq "Down from the next button skips the place of a live track" "$(focus)" "4"

# ? shows the keys; the first Escape goes back out of them, the second closes the panel.
press question >/dev/null
expect_text "? shows the keys of the media panel" "$s1" "keys"
press Escape >/dev/null
insp wait >/dev/null
expect_text "the first Escape goes back to the content" "$s1" "radio"
press Escape >/dev/null
insp wait >/dev/null
expect_no_node "the second Escape closes the panel" "$s1" media-panel
expect_in "the stage is click-through again" "$(insp --json tree surface="$s1")" '"click_through":true'

finish "the media panel by keyboard alone"
