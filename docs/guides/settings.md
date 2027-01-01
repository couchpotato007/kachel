# Settings

`kachel/settings` keeps the settings of a program in a JSON file of its own, in the configuration directory of the user. It reads
the file when the program starts, follows it while the program runs, checks the values, writes the changes, and keeps the last
good values when the file is broken. The fields, the setters and the windows stay the program's code: the package has no
window and no list of settings of its own.

## A program with a switch

A program says its file, its defaults and the check of its values, in one `Plan`. The check returns the reason of a value that is
not allowed, and names the field.

```kachel check
import "kachel/settings"
import "kachel/shell"

type Demo = {clock: string, toast: int}

fn check_demo(s: Demo): Result[(), string]
  if s.clock == "24h" or s.clock == "12h" then
    Ok(())
  else
    Err("clock must be \"24h\" or \"12h\", not \"{s.clock}\"")
  end
end

let plan = {file = settings.file("demo"), defaults = {clock = "24h", toast = 5}, check = fn(s) check_demo(s) end}

derived now = settings.current(plan)

pub fn main()
  settings.start(plan)
  settings.on_broken(plan, fn(why) print("settings: {why}") end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Panel {})
end

component Panel()
  Text { id = "clock", text = now.clock, on_click = fn() flip() end }
end

fn flip()
  let next = if now.clock == "24h" then "12h" else "24h" end
  match settings.change(plan, {now with clock = next})
    Ok(_) => ()
    Err(why) => print("refused: {why}")
  end
end
```

`settings.file("demo")` is `settings.json` in `demo` under the configuration directory (`$XDG_CONFIG_HOME`, else `~/.config`).
`settings.start(plan)` reads the file now, so the first frame has its values, and follows it from then on. `settings.current(plan)`
is the source of the values in use; `derived now` decodes them once per change, so the bindings read `now`.

## The file

The file is a JSON object. Each field is optional: a field that the file does not have has its default. An unknown field is
ignored when it is read, and it stays in the file when the program writes (see "What a write keeps"). `null` is a value, not the
default: for a field that is not an option it is a mistake.

```json
{
  "clock": "12h"
}
```

A mistake names the field. A wrong type says what was expected and what was found, and a value that the check refuses says the
check's reason:

- `{"toast": "five"}` is `$.toast: expected int, got string`;
- `{"toast": null}` is `$.toast: expected int, got null`;
- `{"clock": "13h"}` is `clock must be "24h" or "12h", not "13h"`;
- a text that is no JSON gives the place of the JSON error, and a text that is not an object says so.

## The sample bar

The sample bar (`examples/bar/settings/settings.kl`) keeps its settings this way: a flat record `Settings` with the
names of its file, its defaults, and one `check` that gives the reasons of the window's values. Its functions are one line each on
the package, so the window reads and sets the values as before. A field that the bar does not know stays in the file.

## A broken file

A file with a mistake is broken. The program keeps the last good values, which are the defaults when the file was never good,
and it is told of the reason once, when the file goes from good to broken. A further broken edit does not tell again; a good
file tells again the next time it breaks. `settings.broken(plan)` says why the file is not used, or `None` when it is good or
missing. A missing file is not a problem: it has the defaults.

While the file is broken, `settings.change` returns `Err` with the reason of the file and writes nothing, so the file stays as
it is. `settings.replace_broken(plan)` is the one action that writes over a broken file: it writes the last good values, and it
does nothing when the file is not broken. A program asks the user first before it replaces the file.

## What a write keeps

`settings.change(plan, next)` checks the values, reads the file fresh, and writes only what changed:

- a field whose value is the same as before stays as the file has it, with its own text (a big number or `1.0` is not rewritten);
- an unknown field stays, at any depth, and so does an edit by hand that the watch has not told yet;
- a changed field equal to its default leaves the file, so the file holds only what the user changed;
- a new field comes last, and the order of the file stays.

`change` returns `Ok` when the write is under way; the values in use change at once. The program's own write does not read back as
an edit by hand: the watch is ignored while a write is under way, and the file is read once after the last one. A failed write
keeps the values in use, and `settings.write_problem(plan)` says why until the next change:

```kachel check
import "kachel/settings"

type Notes = {text: string}

let notes = {file = settings.file("notes"), defaults = {text = ""}, check = fn(s) Ok(()) end}

fn show_problem(): string
  match settings.write_problem(notes)
    Some(why) => "not saved: {why}"
    None => "saved"
  end
end
```

## Two changes, and a reload

Two changes in one handler, or two quick ones before the first write is answered, are both in the file: a change is written
against the text in use when the file still has it (a write of the program that has landed), else against the text last read from
the file, so the second one keeps the first. After a hot reload `settings.start` reads the file again. A good text of the earlier run is
dropped when it no longer fits the type or the check of the program; the defaults hold then.

`start`, `change` and `replace_broken` are actions: they are not allowed in a binding or a `derived` value (E0510). `current`,
`broken` and `write_problem` are sources. `on_broken` is an action too: call it in `main`, after `start`.
