#!/usr/bin/env bash
# The language and keyboard page: the language and the formats are choices of the locales the computer has (a stand-in of
# `locale -a`); the language is set with locale1, with the note "after the next login". The keyboard layouts of niri are one
# line each, the one in use is marked, and a click on another one switches to it.
source "$(dirname "$0")/lib.sh"

export PATH="$FAKES/bin:$PATH"
start_shell "$ROOT" --fake niri="$FAKES/niri-keys.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/timedate-berlin.json" --fake fs="$FAKES/region-root"
settings_call settings open language >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
T() { insp find surface="$W" type=Text; }
expect_in "the language is the one of the computer" "$(T)" "de_DE.UTF-8"
expect_in "the note says that a language is set after the next login" "$(T)" "after the next login"
expect_in "the keyboard layouts are listed by name" "$(T)" "German"
expect_in "the layout in use is marked" "$(T)" "in use"
expect_in "a layout cannot be added here: the line closes behind add a layout" "$(T)" "add a layout"
expect_not_in "the configuration line is closed at first" "$(T)" "xkb"

insp click surface="$W" node=#lang.add-fold >/dev/null; insp wait >/dev/null
expect_in "opened, it shows the line for niri" "$(T)" "xkb"
insp click surface="$W" node=#lang.add-fold >/dev/null; insp wait >/dev/null

insp click surface="$W" node=#lang.language-choice >/dev/null; insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
expect_in "the list of the locales shows the one after the language in use" "$(insp find surface="$P" type=Text)" "en_US.UTF-8"
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "a new language is set with locale1, with the locale of the list" "$(fake_log dbus SetLocale)" '"LANG=en_US.UTF-8"'
# By keyboard alone: Tab gives the keys to the page, three Downs reach the German layout, and Enter switches to it.
insp key surface="$W" key=Tab >/dev/null; insp wait >/dev/null
for _ in 1 2 3; do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_in "Enter on the German layout switches niri to it" "$(fake_log niri)" '{"Index":1}'

# The formats are a choice of the same locales: the first one of the list sets the categories of the numbers, dates and paper.
insp click surface="$W" node=#lang.formats-choice >/dev/null; insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "the formats are set with locale1, all the categories of numbers, dates and paper" "$(fake_log dbus SetLocale)" '"LC_TIME='
stop_shell

finish "the language and the keyboard layouts are shown, and a language is set with locale1"
