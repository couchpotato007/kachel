#!/usr/bin/env bash
# The media panel by mouse: a click on the module opens the panel with the cover, the track, the place and the buttons; the
# buttons send their calls to the player; a click on a row of the list chooses that player and keeps it while it is listed.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json"
insp wait >/dev/null

s1=$(stage_of DP-1)

# The row of the list with this name: the players are listed in the order they came, so a row is found by its name.
row_of() {
  local i
  for i in 0 1 2; do
    if insp --json find surface="$s1" id="media-players-$i-name" | grep -qF "\"text\":\"$1\""; then echo "$i"; return; fi
  done
}
insp click surface=bar-DP-1 node=#media-pill >/dev/null
insp wait >/dev/null
expect_text "the panel shows the title of the shown player" "$s1" "Song"
# The length is drawn up to the right edge of the content, and the track ends before the length starts.
len_box=$(bounds_of "$s1" media-length)
track=$(bounds_of "$s1" media-slider)
insp screenshot surface="$s1" node=#media-length --out "$TMP/length.png" >/dev/null
expect_num "the length is drawn up to the right edge of its box" "$(ink_gap "$TMP/length.png")" 0
expect_eq "the track ends before the length starts" "$(awk -v t="$(echo "$track" | awk '{print $1 + $3}')" -v l="$(echo "$len_box" | awk '{print $1}')" 'BEGIN { print (t != "" && l != "" && t <= l) ? "yes" : "no" }')" "yes"
expect_text "the artist under it" "$s1" "Band"
expect_text "the album under it" "$s1" "Record"
expect_text "the length of the track is at the end of the place" "$s1" "3:20"
expect_node "the cover is there" "$s1" media-cover
expect_in "the cover is a picture that is ready" "$(node_chunk "$s1" media-cover)" '"state":"ready"'
expect_node "the previous button is there" "$s1" media-previous
expect_node "the play button is there" "$s1" media-play
expect_node "the next button is there" "$s1" media-next
expect_node "a playing player shows the pause sign on its button" "$s1" media-play-pause
expect_node "the list of players shows for three players" "$s1" media-players-0
expect_eq "the list has a row for each of the three players" \
  "$(for n in Spotify mpv radio; do [ -n "$(row_of $n)" ] && printf y; done)" "yyy"

# The buttons send the calls to the player: play or pause, next and previous.
insp click surface="$s1" node=#media-play >/dev/null
insp click surface="$s1" node=#media-next >/dev/null
insp click surface="$s1" node=#media-previous >/dev/null
sent=$(cat "$FAKE_LOG" 2>/dev/null)
expect_in "the play button sends PlayPause" "$sent" '"method":"PlayPause"'
expect_in "the next button sends Next" "$sent" '"method":"Next"'
expect_in "the previous button sends Previous" "$sent" '"method":"Previous"'

# The place: a drag on the slider jumps the track to the place under the pointer. The pointer is steered by nodes: it presses
# the slider, moves to the length beside it (to the right end), and then to the time beside it (to the left end).
insp click surface="$s1" node=#media-players-$(row_of Spotify) >/dev/null
insp wait >/dev/null
seeks() { grep '"method":"SetPosition"' "$FAKE_LOG" 2>/dev/null | grep -oE 'Int64":[0-9]+' | grep -oE '[0-9]+$'; }
before=$(seeks | wc -l)
insp pointer surface="$s1" node=#media-slider action=down >/dev/null
insp pointer surface="$s1" node=#media-length action=move >/dev/null
insp pointer surface="$s1" node=#media-length action=up >/dev/null
right=$(seeks | tail -1)
expect_eq "a drag on the place sends a seek" "$([ "$(seeks | wc -l)" -gt "$before" ] && echo yes)" "yes"
expect_eq "a drag to the right end of the track sends the end of it" "$([ "$right" -ge 190000000 ] && echo yes)" "yes"
insp pointer surface="$s1" node=#media-slider action=down >/dev/null
insp pointer surface="$s1" node=#media-now action=move >/dev/null
insp pointer surface="$s1" node=#media-now action=up >/dev/null
left=$(seeks | tail -1)
expect_eq "a drag to the left sends a place at the start of the track" "$([ "$left" -lt 10000000 ] && echo yes)" "yes"
expect_node "the panel stays open after the drags" "$s1" media-panel

# The list: a row chooses its player. The mpv has a title too long for the bar and a cover that cannot be read.
insp click surface="$s1" node=#media-players-$(row_of mpv) >/dev/null
insp wait >/dev/null
expect_text "a click on the row shows its track" "$s1" "A very long title of a video that goes on and on past the end of the bar and the panel"
expect_text "a cover that cannot be read shows the first letter" "$s1" "M"
expect_text "the module shows the chosen player too" bar-DP-1 "A very long title of a video that goes on and on past the end of the bar and the panel"
expect_eq "the label of a long title is cut with an ellipsis" "$(node_chunk bar-DP-1 media-text | grep -c '"ellipsis":true')" "1"
expect_text "a player that is paused shows the play sign" "$s1" "▶"
expect_no_node "and no pause sign" "$s1" media-play-pause
expect_node "the module of a paused player shows the pause sign" bar-DP-1 media-mark-left
expect_node "with its two bars" bar-DP-1 media-mark-right


# The radio has no title and no track length: its name stands for the title, and its place is live.
insp click surface="$s1" node=#media-players-$(row_of radio) >/dev/null
insp wait >/dev/null
expect_text "a player with no title shows its name" "$s1" "radio"
expect_text "a player with no cover shows its first letter" "$s1" "R"
expect_text "a track without a length shows live" "$s1" "live"
expect_no_node "and no slider" "$s1" media-slider

# The choice stays while the player is listed: Spotify goes away after 20 s, the radio is still the shown one.
insp clock.advance by=20000 >/dev/null
insp wait >/dev/null
expect_text "the chosen player stays shown while another one goes" "$s1" "radio"
expect_node "the module is still in the bar" bar-DP-1 media-pill

finish "the media panel by mouse"
