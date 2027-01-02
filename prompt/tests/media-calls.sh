#!/usr/bin/env bash
# The calls of the media: `kachel call media play-pause`, `next` and `previous` act on the shown player, and `panels toggle media`
# opens its panel; the calls are listed with the other ones of the shell.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json"
insp wait >/dev/null

listed=$(kachel call --socket "$SOCK" --list 2>&1)
expect_in "the media calls are listed" "$listed" "media play-pause"
expect_in "the next call is listed" "$listed" "media next"
expect_in "the previous call is listed" "$listed" "media previous"

kachel call --socket "$SOCK" media play-pause >/dev/null 2>&1
expect_status "play-pause answers" "$?" "0"
kachel call --socket "$SOCK" media next >/dev/null 2>&1
expect_status "next answers" "$?" "0"
kachel call --socket "$SOCK" media previous >/dev/null 2>&1
expect_status "previous answers" "$?" "0"
sent=$(cat "$FAKE_LOG" 2>/dev/null)
expect_in "play-pause reaches the shown player" "$sent" '"method":"PlayPause"'
expect_in "next reaches the shown player" "$sent" '"method":"Next"'
expect_in "previous reaches the shown player" "$sent" '"method":"Previous"'
# A call goes to the shown player (Spotify) only: none of the three methods reaches another player.
expect_eq "no call goes to another player" \
  "$(printf '%s\n' "$sent" | grep -E '"method":"(PlayPause|Next|Previous)"' | grep -vc spotify)" "0"

kachel call --socket "$SOCK" panels toggle media >/dev/null 2>&1
insp wait >/dev/null
expect_text "panels toggle media opens the media panel" "$(stage_of DP-1)" "Song"

finish "the media calls"
