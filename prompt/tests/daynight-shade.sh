#!/usr/bin/env bash
# Light and dark by the day: a hand switch of the mode holds until the next change of the plan, and a restart keeps it; fixed
# times set the mode at their hours. The times are the fake clock's, in UTC; at Hannover the sun sets at 19:47 UTC on 2027-06-21.
source "$(dirname "$0")/lib.sh"

# shade_start START [SETTINGS]: the shell starts at START; with SETTINGS its day file is written first, without it the files of
# the last start stay.
shade_start() {
  local clock="$TMP/clock-$RANDOM.json"
  printf '{"start": "%s", "tz": "UTC", "until": "2028-01-01T00:00:00Z"}\n' "$1" >"$clock"
  if [ -n "${2:-}" ]; then
    mkdir -p "$TMP/config/place" "$TMP/config/daynight"
    printf '{"place": {"name": "here", "latitude": 52.37, "longitude": 9.73}}\n' >"$TMP/config/place/settings.json"
    printf '%s\n' "$2" >"$TMP/config/daynight/settings.json"
  fi
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$clock" --fake nightlight="$FAKES/day-nightlight.json"
  insp wait >/dev/null
}

dark() { insp --json state.get path=themes | grep -oE '"dark":(true|false)' | head -1 | cut -d: -f2; }

# A hand switch to light after the sunset holds: half an hour on, with no change of the plan, the mode stays light.
shade_start 2027-06-21T20:00:00Z '{"shade": "WithSun"}'
expect_eq "after the sunset the schedule makes it dark" "$(dark)" "true"
settings_call theme mode light >/dev/null 2>&1; settle
expect_eq "a hand switch makes it light" "$(dark)" "false"
insp clock.advance by=1800000 >/dev/null; settle; sleep 0.2; settle
expect_eq "half an hour on the hand switch holds" "$(dark)" "false"
stop_shell

# After a restart the hold is kept: the shell does not make it dark again at 20:30 UTC.
shade_start 2027-06-21T20:30:00Z
expect_eq "a restart keeps the hand switch" "$(dark)" "false"
stop_shell

# Fixed times: from 20:00 to 07:00 it is dark, and the change comes at the hour.
shade_start 2027-06-21T21:00:00Z '{"shade": "WithTimes", "shade_from": 1200, "shade_to": 420}'
expect_eq "fixed times make it dark at 21:00 UTC" "$(dark)" "true"
stop_shell
shade_start 2027-06-21T12:00:00Z '{"shade": "WithTimes", "shade_from": 1200, "shade_to": 420}'
expect_eq "at noon the fixed night is over" "$(dark)" "false"
stop_shell

finish "light and dark by a hand switch that holds, a restart that keeps it, and fixed times"
