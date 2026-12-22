# shell

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| bar_unknown_output | `shell.bar` for output `DP-9`, which the fake niri file does not list (only DP-1 and HDMI-A-1); stderr has warning W0007 with the known outputs and says the bar is not opened; exit 0. | | |
| bar_zero_height | `shell.bar` with `height = 0px` in headless mode: stderr has warning W0009 "height 0px is less than 1px; the bar is not opened"; exit 0. | | |
| both_headless_snapshot | Same program as headless_snapshot run with `--backend=both`: both backends agree (exit 0) and two PNG+JSON pairs are written for DP-1 and HDMI-A-1. Differs from headless_snapshot only by the backend flag. | | |
| both_mismatch | Env `KACHEL_JIT_FAULT=print_plus_one` makes the JIT print 4 where the interpreter prints 3; `--backend=both` fails with E0018 "the interpreter and the JIT differ on stdout at line 1" with notes interp 3 and jit 4; exit 1. | | |
| each_output_no_backend | Without WAYLAND_DISPLAY, `shell.each_output` runs its callback once per fake output (stdout DP-1, HDMI-A-1); each bar gives E0016 "no Wayland display"; unknown output NOPE gives W0007; exit 1. | | |
| headless_snapshot | Headless `shell.each_output` bars: DP-1 is 1920x30 at scale 1.0 with name text and markers `*` and `-` for its two workspaces; HDMI-A-1 is 2560x30 at scale 2.0 with marker `-`; PNG and JSON per output. Fake time and niri files. | | |
| snapshot_needs_headless | `run --snapshot out` without `--headless` on stdout gives E0010 "`--snapshot` needs `--headless`"; exit 1. Uses the niri fake and main.kl of headless_snapshot by relative path. | | |
| text_size_zero | Headless bar with `Text { size = 0px }`: only exit 0 is checked. The comment says text is laid out and painted at 1px (ADR 0023), but no JSON or PNG is stored, so the 1px size is not verified. | | |
