# The prompt shell

`prompt` is the desktop shell of Kachel for niri: a bar on each monitor, with the launcher, the panels, the clipboard, the
session menu, the lock screen and a settings window. The shell offers its actions through `kachel call`; it does not change your
niri configuration. You bind the calls in niri yourself (see "niri").

## The parts

- **Bar**: one per monitor, with the workspaces, the clock and the tray.

  ![The bar](guide/bar.png)
- **Launcher** (`kachel call launcher toggle`): finds a program by its name.

  ![The launcher](guide/launcher.png)
- **Control panel** (`kachel call panels toggle control`): a tile each for Wi-Fi, Bluetooth, flight mode, the night light, keep
  awake and do not disturb, the levels of the volume and the brightness, the power profile, and the way to the settings. What the
  computer does not have is left out.

  ![The control panel](guide/control.png)
- **Settings window** (`kachel call settings open look`): the look, the themes, the wallpaper, the bar, the network, the Bluetooth, the sound, the power, the notifications and the keys. A choice opens its list; a click outside the list closes only the list.

  ![The settings window](guide/settings.png)
- **Lock screen** (`kachel lock`): the clock, the date, the battery and a field for the password. Only the password of the user
  opens the session.

  ![The lock screen](guide/lock.png)
- Also there, without a picture here: the panels for the network, Bluetooth, the sound, the media, the notifications, the
  calendar and the tray (`panels toggle NAME`), the clipboard (`clipboard toggle`), the session menu (`session toggle`), the
  screenshot menu (`screenshot open`), the question of polkit, the wallpaper, and the short display of the volume and the brightness.

A panel has its name in the line of its frame. It hangs on the bar and, at the side of the monitor, merges with the edge; with
"floating" it has a gap and a frame of its own.

## Start it without Nix

Run the folder of the shell with the Kachel command. The command stays in the terminal until it ends:

    kachel run --no-reload /path/to/prompt

`--no-reload` keeps the shell from reloading when its files change. Without it, a change of a file of the folder is shown at
once, which is what you want while you work on the shell.

## Home Manager

The module `nix/home-manager.nix` runs the shell as a user service and installs the defaults that you give it. Add it to your
Home Manager configuration, with the Kachel command as `package`:

```nix
programs.prompt = {
  enable = true;
  package = kachel.packages.${pkgs.system}.kachel; # the Kachel command
  # source = ./prompt;                 # the folder of the shell; the default is the folder of the module
  settings.look = {
    corners = 12;                      # a default: the user's own choice in the settings window wins
    density = "roomy";
  };
  palette = ./palette.json;            # optional, see "Palette file"
  lock.enable = true;                  # adds the command `kachel-lock`, see "niri"
};
```

The service is `kachel.service` of `systemd --user`. It is wanted by `graphical-session.target` and stops with it. It runs
`kachel run --no-reload` on the folder, and starts it again one second after a crash. A clean end is not restarted, and
systemd allows five starts in a minute at most. The shell finds niri and the bus through the environment of the session.

The module writes `~/.config/kachel/defaults.json` (the settings you give) and `~/.config/kachel/palette.json` (if you give a
palette) as links to the read-only Nix store. It changes nothing else of your configuration. A setting that you do not give is
not written. A name that the shell does not know, or a value of the wrong type, stops the evaluation of your configuration with
the reason in words, for example `programs.prompt.settings.look.cornrs' does not exist`.

## NixOS

The lock checks the password with PAM as the service `kachel`; without a file for it, `login` is used. On NixOS add:

```nix
security.pam.services.kachel = {};
```

Run `kachel lock` once by hand before you rely on it. When the password cannot be checked, it does not lock.

## niri

The keys are bindings of niri. Copy this block into `binds` of your niri configuration and change the keys to yours:

```kdl
binds {
    Mod+D { spawn "kachel" "call" "launcher" "toggle"; }
    Mod+O { spawn "kachel" "call" "overview" "toggle"; }
    Mod+Shift+S { spawn "kachel" "call" "session" "toggle"; }
    Mod+Alt+L allow-when-locked=true { spawn "kachel" "lock"; }
    XF86AudioRaiseVolume allow-when-locked=true { spawn "kachel" "call" "volume" "up"; }
    XF86AudioLowerVolume allow-when-locked=true { spawn "kachel" "call" "volume" "down"; }
    XF86AudioMute allow-when-locked=true { spawn "kachel" "call" "volume" "mute"; }
    XF86MonBrightnessUp allow-when-locked=true { spawn "kachel" "call" "brightness" "up"; }
    XF86MonBrightnessDown allow-when-locked=true { spawn "kachel" "call" "brightness" "down"; }
    XF86AudioPlay allow-when-locked=true { spawn "kachel" "call" "media" "play-pause"; }
    XF86AudioNext allow-when-locked=true { spawn "kachel" "call" "media" "next"; }
    XF86AudioPrev allow-when-locked=true { spawn "kachel" "call" "media" "previous"; }
    Print { spawn "kachel" "call" "screenshot" "region"; }
    Ctrl+Print { spawn "kachel" "call" "screenshot" "window"; }
    Alt+Print { spawn "kachel" "call" "screenshot" "monitor"; }
}
```

`Mod+Alt+L` uses `allow-when-locked`, so the key still works when the shell is not running. With `lock.enable = true`,
`spawn "kachel-lock"` locks with the lock screen of the shell instead of the built-in fallback.

The shell writes its colours for niri to `~/.local/state/prompt/niri-colors.kdl` whenever they change. Include the file with this
line, which the themes page shows too:

    include "~/.local/state/prompt/niri-colors.kdl"

## Calls

A running shell answers `kachel call TARGET NAME [ARGS]`. `kachel call --list` lists all of them.

| Call | What it does |
|------|--------------|
| `settings open NAME` | opens the settings window on a page: `look`, `bar`, `themes`, `notifications`, `power`, `network`, `bluetooth`, `sound`, `about` or `wallpaper` |
| `settings toggle` | opens the settings window, or closes it when it is open |
| `settings close` | closes the settings window |
| `theme set NAME` | chooses a colour family |
| `theme mode MODE` | chooses `light`, `dark` or `toggle` |
| `theme accent N` | chooses the accent: a colour slot from 0 to 15 |
| `theme palette PATH` | uses a palette file; `""` takes it away |
| `theme reset` | takes the colour choice of the user away |
| `volume up` | raises the volume of the default output by 5 % |
| `volume down` | lowers the volume of the default output by 5 % |
| `volume mute` | mutes or unmutes the default output |
| `brightness up` | raises the brightness by 5 % |
| `brightness down` | lowers the brightness by 5 % |
| `session toggle` | opens the session menu, or closes it |
| `session lock` | locks the session |
| `session suspend` | suspends the computer |
| `polkit refuse` | refuses the question of polkit that is shown |
| `workspaces focus N` | focuses the workspace N |
| `workspaces next` | focuses the next workspace |
| `workspaces previous` | focuses the previous workspace |
| `panels toggle NAME` | opens the panel NAME, or closes it when it is open: `control`, `network`, `bluetooth`, `sound`, `media`, `notifications`, `calendar` or `tray` |
| `panels close` | closes the open panel |
| `clipboard toggle` | opens the clipboard history, or closes it |
| `tray focus` | focuses the tray |
| `tray open NAME` | opens the menu of the tray item NAME |
| `media play-pause` | plays or pauses the player that is shown |
| `media next` | the next track of the player that is shown |
| `media previous` | the previous track of the player that is shown |
| `control toggle NAME` | presses a tile: `wifi`, `bluetooth`, `flight`, `night-light`, `keep-awake` or `do-not-disturb` |
| `network connect NAME`, `bluetooth connect NAME` | connects to a network that is saved, or to a paired device |
| `sound output NAME` | chooses the output |
| `idle awake MODE` | keeps the session awake: `on`, `off` or `toggle` |
| `notifications dnd MODE` | do not disturb: `on`, `off` or `toggle` |
| `wallpaper next` | the next picture of the folder |
| `bar toggle` | shows a bar that hides itself and keeps it, until the next call |
| `launcher toggle` | opens the launcher, or closes it |
| `launcher open` | opens the launcher |
| `launcher close` | closes the launcher |
| `screenshot open` | opens the screenshot menu on the focused monitor, or closes it |
| `screenshot region` | takes a region that niri lets you pick, into a file of the pictures |
| `screenshot window` | takes the focused window, into a file (an error when no window has the focus) |
| `screenshot monitor` | takes the focused screen, into a file |
| `overview toggle` | opens the overview of the workspaces and windows, or closes it |
| `overview open` | opens the overview |
| `overview close` | closes the overview |

The pictures go to `Screenshots` in the pictures folder of the user: `XDG_PICTURES_DIR` when it is set, else the folder that
`user-dirs.dirs` of the configuration names (on a German system `~/Bilder`), else `~/Pictures`.

## Keys

No surface writes its keys; the settings window and every panel list all of theirs with `?`.

| Surface | Key | What it does |
|---------|-----|--------------|
| settings window | `Up Down` | moves; also `k` and `j` |
| settings window | `Enter` | opens a page, presses a setting, or opens the list of a choice |
| settings window | `Left Right` | turns a switch, moves a level; also `h` and `l` |
| settings window, in a list | `Up Down Home End` | moves the cursor of the list; `Enter` or `Space` chooses, `Esc` closes; type to filter a list of more than eight |
| settings window | `Tab` | moves between the pages and the settings |
| settings window | `r` | takes the user's value of the setting away |
| settings window | `/` | searches all the settings |
| settings window | `Esc` | goes back, then closes |
| overview | `Left Right Up Down` | moves the cursor over the windows and the lines |
| overview | `Enter` | goes to the window or the workspace |
| overview | `x` | closes the window |
| overview | `Shift Up Down` | moves the window to the line beside it |
| overview | `/` | searches windows and workspaces |
| launcher | `Up Down` | moves the choice |
| launcher | `Enter` | starts the chosen program |
| launcher | `Esc` | closes |
| control panel | `Up Down` | moves; also `k`, `j` and `Tab` |
| control panel | `Left Right` | moves across a row, or changes a slider; also `h` and `l` |
| control panel | `Enter Space` | presses a tile, chooses a profile, opens the settings |
| control panel | `Esc` | closes |

## Settings

The settings window writes what you change to `~/.config/kachel/settings.json`, and only what differs from the defaults. A value
that you do not set comes from `~/.config/kachel/defaults.json`, and then from the built-in value below. `r` in the window takes
your value away.

| Setting | Key in the file | Built-in | Values |
|---------|-----------------|----------|--------|
| floating | `look.floating` | `false` | `true`: the panels float; `false`: they hang on the bar |
| corners | `look.corners` | `16` | the corner radius in px |
| density | `look.density` | `normal` | `compact`, `normal` or `roomy` |
| transparency | `look.transparency` | `0` | the transparency of the panels, in percent |
| font | `look.font` | `Cascadia Mono` | `Cascadia Mono` or `DejaVu Sans` |
| font size | `look.font_size` | `13` | the font size in px |

A defaults file has the same shape, for example `{"look": {"corners": 12}}`. A broken file is shown on the settings page with
its reason, and the last good values stay in use.

## Files

| File | Written by | What it is |
|------|------------|------------|
| `~/.config/kachel/settings.json` | the settings window | your look |
| `~/.config/kachel/defaults.json` | the module, read-only | the defaults of the look |
| `~/.config/kachel/palette.json` | the module, read-only | the default palette, when given |
| `~/.config/themes/settings.json` | the themes page | your colour choice |
| `~/.local/state/prompt/niri-colors.kdl` | the shell | the colours for niri |

## Palette file

The themes of the shell are in `theme/palettes.kl`. A palette file gives the colors of the shell instead: choose it on the
themes page (the field under the rows, or `kachel call theme palette PATH`), and the shell follows it from then on. An empty
path takes it away and the table's theme comes back. `kachel call theme palette ""` does the same. The module can install a
read-only default palette at `kachel/palette.json`; the user's saved palette choice takes precedence.

The file is a JSON object. It needs these keys, each a color as `#rrggbb` or `#rrggbbaa`:

- `color0` to `color15`: the 16 terminal colors;
- `background`: the ground of the shell;
- `foreground`: the text.

`accent` is optional: the accent of the shell. Without it the accent is `color4`, unless the user picked another slot on the
themes page (`kachel call theme accent N`, from 0 to 15), which then wins.

```json
{
  "background": "#1b1d2b", "foreground": "#d9e0ee",
  "color0": "#1b1d2b", "color1": "#e27878", "color2": "#b4be82", "color3": "#e2a478", "color4": "#84a0c6",
  "color5": "#a093c7", "color6": "#89b8c2", "color7": "#c6c8d1", "color8": "#6b7089", "color9": "#e98a8a",
  "color10": "#c0ca92", "color11": "#e8b58a", "color12": "#9cb4d8", "color13": "#b3a4d6", "color14": "#a0c8d2",
  "color15": "#d9e0ee"
}
```

- A change of the file is followed while the shell runs.
- A file that is broken or missing is told on the themes page with its reason, and the last good colors stay. A file that
  is good again clears the message.
- The colors of the shell are made from `background`, `foreground` and the accent, by `theme.colors_of` (`theme/colors.kl`):
  text, dim text, accent and line are moved away from the ground where they do not read (contrast 4.5, 3, 4.5 and 1.5).

## When something is missing

- **`kachel call` says E0011**: no shell runs. Start one with `kachel run` (above) or with the service.
- **`kachel call` says E0012**: several shells run. Name one with `--pid PID` or `--shell PATH`.
- **`kachel call` says E0048 with "there is no panel" or "not"**: the name is wrong. The message lists the names that are allowed.
- **The settings page says the file is broken**: the reason is on the page. Fix the file; the last good values stay until then.
- **The themes page says the palette is broken or missing**: the reason is on the page. A good file clears the message.
- **The lock says E0519**: the password cannot be checked. Check the PAM service (see "NixOS"); the session stays unlocked.
- **The bar shows no window list or the launcher finds no window**: niri is not running, or the shell runs without it. The shell
  goes on and shows what it has.

## Measure

`measure.sh` measures the CPU and the memory of the shell in three windows: at rest after 5 s of settling (20 s), while a
panel moves (the calendar is opened and closed every 500 ms, 20 s), and at rest again (10 s). The whole run takes about a minute.

    bash measure.sh                   # headless: starts a shell of its own with the fakes, measures it and ends it
    bash measure.sh --session [PID]   # the running shell of the session; without PID the one `kachel run` of a prompt folder

A headless run draws its frames only when the script advances the fake clock, so its rest rows leave out the timers of the real
clock, and its moving row is the cost of the frames asked for on a software renderer. These are not the figures of a session.
The session mode only reads `/proc` and opens and closes the calendar with `kachel call`; it stops nothing. Without a PID it
measures the one `kachel run` of this user whose folder is `prompt` or its copy in the Nix store
(the service); with none or several it says so and ends with status 1.

CPU is utime and stime of all threads, in per cent of one core. PSS and RSS come from `smaps_rollup`, in MiB. The times are the
variables `MEASURE_SETTLE`, `MEASURE_REST`, `MEASURE_MOVE`, `MEASURE_AFTER` (seconds) and `MEASURE_PERIOD` (ms). `tests/measure.sh`
and `tests/measure-session.sh` run with short times.

First numbers, one run each, headless, on an AMD Ryzen 7 7800X3D with kachel 0.1.0 and the software Vulkan driver (lavapipe):

```
measure of the shell (version: kachel 0.1.0)
shell: PID 3231336
renderer: headless, offscreen (VK_ICD_FILENAMES: /nix/store/xq7vx5p6n47gg3w1xl40933ki5pg0jzp-mesa-26.3.2/share/vulkan/icd.d/lvp_icd.x86_64.json)
machine: AMD Ryzen 7 7800X3D 8-Core Processor
clock ticks: 100 per second

what                                                                        CPU %   PSS MiB   RSS MiB
at rest, after 5 s of settling, over 20 s                                     0.0      87.5     112.7
while a panel moves (open and close every 500 ms), over 20 s                  9.8      95.7     120.8
at rest again, over 10 s                                                      0.0      95.7     120.8

frames drawn while moving: 5418
```

PSS was 95.7 MiB at the end of the moving window and 95.7 MiB at the end of the rest again.
