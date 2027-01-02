#!/usr/bin/env bash
# The screenshot menu by keyboard and by mouse: `kachel call screenshot open` opens it with its rows; the arrows and Enter
# take a window shot of the window that had the focus before it opened; `c` switches where the pictures go, and the
# region then says that it still saves a file; a click on the monitor row takes a shot that only goes to the clipboard.
# The menu has left the screen before niri is asked for the shot: niri is not asked within the first 100 ms.
source "$(dirname "$0")/lib.sh"

export HOME="$TMP/home" XDG_PICTURES_DIR="$TMP/pics"
mkdir -p "$HOME"
export PATH="$FAKES/bin:$PATH" STAND_NIRI_LOG="$TMP/niri.log" STAND_XDG_LOG="$TMP/xdg.log" STAND_WL_LOG="$TMP/wl.log"

start_shell "$ROOT" --fake niri="$FAKES/niri-focus.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/screenshot-niri.json"

menu() { surface_of screenshot-menu; }
expect_eq "the menu is closed at the start" "$(menu)" ""

insp call target=screenshot name=open >/dev/null
settle
M=$(menu)
expect_in "the call opens the menu as a floating surface" "$M" "panel-"
expect_text "the menu has the title screenshot" "$M" "screenshot"
for row in region window monitor "file and clipboard"; do
  expect_text "the menu has the row $row" "$M" "$row"
done
expect_eq "the menu has no words under the rows at the start" "$(insp find surface="$M" id=screenshot-note)" ""

# The keys: Down moves to the window row, Enter takes it. The window is the one that had the focus before the menu opened.
insp key surface="$M" key=Down >/dev/null
insp key surface="$M" key=Return >/dev/null
insp clock.advance by=100 >/dev/null
expect_eq "niri is not asked while the menu is leaving" "$(cat "$STAND_NIRI_LOG" 2>/dev/null)" ""
insp clock.advance by=200 >/dev/null
settle
expect_eq "the menu has left the screen when niri is asked" "$(menu)" ""
expect_in "Enter on the window row takes the window that had the focus, into a file" "$(cat "$STAND_NIRI_LOG")" \
  "msg action screenshot-window --id 2 --write-to-disk true --path $TMP/pics/Screenshots/"

# The letter c switches where the pictures go; the region then says that it still saves a file.
insp call target=screenshot name=open >/dev/null
settle
M=$(menu)
insp key surface="$M" key=c >/dev/null
settle
expect_text "the row of the choice now says clipboard only" "$(surface_of screenshot-menu)" "clipboard only"
expect_text "the region still saves a file, in the words under the rows" "$(surface_of screenshot-menu)" "the region still saves a file"
expect_eq "the menu stays open after the choice" "$(menu)" "$M"
expect_eq "the choice is kept in the file of the screenshots" "$(cat "$TMP/config/screenshot/settings.json" 2>/dev/null | tr -d ' \n')" '{"clipboard_only":true}'

# A click on the monitor row takes the whole screen into the clipboard: niri writes no file.
insp click surface="$M" node=#screenshot-list-2 >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "a monitor shot in clipboard only is taken without a file" "$(cat "$STAND_NIRI_LOG")" \
  "msg action screenshot-screen --write-to-disk false"
expect_eq "the menu is closed after the click" "$(menu)" ""
expect_in "the shell tells that the screenshot is copied" "$(cat "$FAKE_LOG")" '"Str":"screenshot copied"'

# The letter r takes the region, which saves a file even in clipboard only.
insp call target=screenshot name=open >/dev/null
settle
M=$(menu)
insp key surface="$M" key=r >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "the region keeps its file in clipboard only" "$(cat "$STAND_NIRI_LOG")" "msg action screenshot --path $TMP/pics/Screenshots/"

# Escape closes the menu.
insp call target=screenshot name=open >/dev/null
settle
M=$(menu)
insp key surface="$M" key=Escape >/dev/null
settle
expect_eq "Escape closes the menu" "$(menu)" ""

finish "the screenshot menu by keyboard and mouse"
