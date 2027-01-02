#!/usr/bin/env bash
# Every panel, the session menu and every page of the settings on a computer where no service answers: each one opens, says
# something, has its texts inside, and the shell writes no error.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/no-services.json" \
  --fake audio="$FAKES/sound-none.json"
for panel in calendar control media network bluetooth notifications sound tray; do
  out=$(kachel call --socket "$SOCK" panels toggle "$panel" 2>&1); settle
  s=$(surface_of "panel-title-$panel")
  if [ -z "$s" ]; then
    expect_eq "the $panel panel says why it does not open" "$([ -n "$out" ] && echo yes)" "yes"
    continue
  fi
  expect_eq "the texts of the $panel panel are inside without a service" "$(texts_outside "$s" 8)" "0"
  expect_eq "the $panel panel is not empty without a service" "$([ "$(text_count "$s")" -gt 1 ] && echo yes)" "yes"
  kachel call --socket "$SOCK" panels close >/dev/null; settle
done

kachel call --socket "$SOCK" session toggle >/dev/null; settle
m=$(surface_of session-menu)
expect_text "the session menu can lock without logind" "$m" "lock"
expect_no_text "and does not offer what nobody can do" "$m" "suspend"
insp key surface="$m" key=Escape >/dev/null; settle

for page in look bar themes wallpaper power network bluetooth sound notifications about; do
  kachel call --socket "$SOCK" settings open "$page" >/dev/null; settle
  expect_eq "the $page page is not empty without a service" "$([ "$(text_count "$(settings_window)")" -gt 12 ] && echo yes)" "yes"
done
expect_not_in "no part panics without a service" "$(cat "$LOG")" "error[E05"
finish "every part without its service"
