# Installed programs (`kachel/apps`)

`kachel/apps` lists the programs that are installed, from their desktop files, and starts them (ADR 0112, #285). A launcher
is a list, a search over it (`std/fuzzy`, `kachel doc guide fuzzy`) and a start. The list is kept up to date while the shell
runs: a file that is added, changed or removed is seen soon after it was written.

## The list

```kachel check
import "kachel/apps"
import "std/array"

pub fn main()
  for a in apps.list() do
    print("{a.id}: {a.name} ({a.generic_name})")
  end
end
```

- `list()` is a source: it gives the programs that are shown, sorted by their name in lowercase, then by id. A program has
  `id` (its desktop file without `.desktop`, which is the window's app id for most windows), `name` and `generic_name` in
  the language of the user, `comment`, `keywords` and `categories`, `icon` (a name or a path, for `icons.find`), `terminal`,
  `wm_class` and `actions`. A missing text is `""`, a missing list is empty.
- An action is `{id, name, icon}`, such as "New Window". Without an icon of its own it has the icon of its program.
- The list is empty until the first reading ends. A headless run (`--headless`) waits for that reading, so its list is
  the same on every run.
- A program is left out when it is `Hidden` or `NoDisplay`, when its `TryExec` is not found, when `OnlyShowIn` does not
  name the desktop of the session (`XDG_CURRENT_DESKTOP`) or `NotShowIn` does, when it has no `Exec` and is not D-Bus
  activatable, or when its desktop file has no `[Desktop Entry]` group. A file of an id that is already taken by an
  earlier directory is not read at all: the first file of an id counts.

## Search

```kachel check
import "kachel/apps"
import "std/array"
import "std/fuzzy"

-- The programs that match `query`, best match first. The name, the generic name and the keywords are searched.
fn matching(query: string): [apps.App]
  let found = fuzzy.search(apps.list(), query, fn(a) array.concat([a.name, a.generic_name], a.keywords) end)
  found |> array.map(fn(m) m.item end)
end
```

- The texts are searched in the order that `texts` gives them: here the name first. An empty query gives the whole list.
- `search` ignores case and accents, so `strasse` finds `Straße`. The positions of the match (`Match.positions`) mark the
  letters of the name in the list.

## The icon

```kachel check
import "kachel/apps"
import "kachel/icons"
import "std/option"

-- The file of the icon of a program at 24 pixels, or "" when the theme has none: the program shows its own text then.
fn icon_file(a: apps.App): string
  match icons.find(a.icon, 24, 1.0)
    Some(path) => path
    None => ""
  end
end
```

## Starting a program

`start(id, terminal)` starts the program, and `start_action(id, action, terminal)` one of its actions. Both are actions:
call them in a handler, not in a binding or a `derived` value (E0510). The result is `Ok(())`, or an `Err` that says why
nothing was started: the id is not listed, the action does not exist, the program runs in a terminal and no terminal was
given, its `Exec` cannot be read, or there is no niri to start it.

```kachel check
import "kachel/apps"

-- The text of a start for a button: "started", or the reason it was refused.
fn start_text(id: string): string
  match apps.start(id, ["foot"])
    Ok(_) => "started"
    Err(reason) => reason
  end
end
```

- A start goes through `niri.spawn` (ADR 0082): the program is a child of niri, so it keeps running when the shell is stopped
  or reloaded. The argument list is the `Exec` of the desktop file with its field codes filled in (`%c` the name, `%i` the
  icon as `--icon ICON`, `%k` the file; `%f`, `%u` and the other file and URL codes are removed) and its quotes read as the
  Desktop Entry Specification says. No shell is used: `sh -c` is needed for a shell command. Without niri (`NIRI_SOCKET` is
  not set) the start is an `Err`; a headless run has a built-in fake niri, which takes the start and runs nothing. An error that niri gives later, after the
  start has answered `Ok`, is a warning in the program log.
- The `terminal` is the argv that goes before a program that has `Terminal=true`: `["foot"]`, `["kitty"]`,
  `["alacritty", "-e"]` or `["ghostty", "-e"]`. A program without `Terminal=true` ignores it.
- A program that is activated over D-Bus and has no `Exec` is called over the session bus (`Activate`, or
  `ActivateAction` for an action). Its errors are written to the program log.
- A start before the first reading has ended is refused, because the program is not listed yet. A shell that starts a
  program at once waits until `list()` has it.

## A launcher

`examples/bar/launcher.kl` is the launcher of the sample bar (#286, ADR 0112): a panel with a search field over the programs
of `apps.list()` and the open windows of niri. The ranking is the fuzzy search of `std/fuzzy` with the points of each entry
(`examples/bar/uses/uses.kl` counts how often an entry was chosen, and the counts are kept in a file). Enter starts the chosen
entry, Tab shows its actions, Escape closes it. A niri key opens and closes it, with the binding in the niri config:

```
Mod+D { spawn "kachel" "call" "launcher" "toggle"; }
```

With several shells, add `"--shell" "/home/me/shell/bar"` after `"call"` (see `kachel doc guide calls`, "Choosing the shell").
The header of `launcher.kl` names the binding too. A third source of entries is a list of its own, added in `entries()`.

## Headless runs and tests

`KACHEL_APP_DIRS` is used whenever it is set, headless or not: a list separated by `:`, each entry one directory of desktop
files, and it replaces the user's and the system's directories. Without it a headless run has no programs, and a run that is
not headless reads the user's directories. A case of a test sets its own directory this way:

```
KACHEL_APP_DIRS=apps:apps2
LC_ALL=de_DE.UTF-8
```

The language of the names is that of `LC_ALL`, else `LC_MESSAGES`, else `LANG`: `Name[de]` is used for `de_DE`, then `de`.
Outside a headless run the directories are the user's `applications` directories (`$XDG_DATA_HOME`, default
`~/.local/share`, then each of `$XDG_DATA_DIRS`, default `/usr/local/share:/usr/share`), in that order.
