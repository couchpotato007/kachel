# Calls (`kachel call`)

A running shell offers functions to other programs (ADR 0111, SPEC 11.9). `calls.offer` from `kachel/calls` names one under
a target and a name, and `kachel call TARGET FUNCTION [ARGS...]` runs it from a terminal, a key binding of niri or a
script. The way is the inspector's socket (`kachel inspect`, see the guide `inspector`), so a headless shell answers too.

## Offering a function

```kachel check
import "kachel/shell"
import "kachel/calls"

state open = false

fn toggle()
  open = not open
end

pub fn main()
  calls.offer("launcher", "toggle", toggle)
end
```

- `calls.offer(target, name, f)` is an action: it is called in `main` or in a handler, never in a binding or a derived value
  (E0510). It must be called directly, and the type of `f` must be known from the program.
- The parameters of `f` are `string`, `int`, `float` or `bool`. The result is `()`, one of these four, or `Result[r, string]`
  with `r` one of the five. Another type is E0349, and `calls.offer` used as a value is E0350.
- The target and the name are not empty, have no white space and do not start with `-`: otherwise the shell panics with
  E0517. A second offer of the same target and name panics with E0516.
- The parameter names come from the named function, or from a lambda written there; they are shown by `--list`.

```kachel error=E0349
import "kachel/calls"

pub fn main()
  calls.offer("kachel", "move", fn(p: Vec2) end)
end
```

```kachel error=E0350
import "kachel/calls"

pub fn main()
  let offer = calls.offer
end
```

## Arguments

Each argument is a string as typed in a shell, read as the parameter's type:

| Type     | Accepts                                                                           |
|----------|-----------------------------------------------------------------------------------|
| `int`    | an optional `+` or `-` and digits; out of range is E0047                          |
| `float`  | also a fraction and an exponent (`2.5`, `-0.5`, `1e3`); no `inf` or `nan` (E0047) |
| `bool`   | `true` or `false`                                                                 |
| `string` | the text itself                                                                   |

A value with a sign (`-5`, `+5`) needs no `--`. A text that starts with `-` comes after `--`: `kachel call kachel greet -- -x`.
The inspector's `call` also takes JSON values of the type, with an int accepted for a float.

## Calling

```sh
kachel call launcher toggle
kachel call audio volume +5
kachel call kachel greet -- -x
```

- The result `()` prints nothing, and so does `Ok(())`. A string is printed as it is; other values as Kachel prints them
  (`5`, `1.5`, `true`), each with a line end. A non-finite float is a JSON null, so it is printed as `null`.
- `--json` prints `{"result": VALUE}` on stdout, or `{"error": {"code", "message"}}` for an error.
- Without `--json`, an error is `error[CODE]: MESSAGE` on stderr.
- Exit code 0 when the call answered, 1 for an error, 2 for a usage error (as the other commands).
- The options go before or after the words: `kachel call launcher toggle --json` is the same as `--json launcher toggle`.

## Listing

```sh
kachel call --list
```

prints one line per function: `TARGET NAME(PARAM: TYPE, ...): RESULT`, the parameter name left out when the function has none,
and `: RESULT` left out for `()`. A function without parameters has no parentheses:

```
launcher toggle
audio volume(step: int): float
```

`kachel call --list --json` prints the answer of the inspector's `call.list`: the pid, the program and the functions with
their parameters and result types.

## Choosing the shell

- One shell is running: that one answers, without a question.
- Several are running: E0012. The message lists the pid and the program of each. Name one with `--shell PATH`, the path of
  its program or the directory of its project (as `kachel run DIR` reads it), or with `--pid PID`, or with `--socket PATH`.
- None is running: E0011, with the way to start one.

`--shell` never guesses: if no shell runs that program, E0011 lists the shells that run; if two run it, E0012 asks for `--pid`.

## Errors

| Code  | When                                                                          |
|-------|-------------------------------------------------------------------------------|
| E0011 | no shell runs, or `--shell` names no running program                          |
| E0012 | several shells run and none is named, or `--shell` names two of them          |
| E0046 | the target or the function is not offered; the message lists what is         |
| E0047 | the number or the type of an argument is wrong; the message gives the signature |
| E0048 | the function answered `Err(text)`; the text is the message, and the shell goes on |
| E0049 | the function did not answer within 5 s: it may still be running              |
| E0502 | the function panicked; the answer is the panic's code and message, and the shell goes on |

## From a niri key binding

A niri binding can only start a program, so it starts `kachel call`. With one shell running, no option is needed:

```kdl
binds {
    Mod+D { spawn "kachel" "call" "launcher" "toggle"; }
}
```

With several shells, add `"--shell" "/home/me/shell/bar"` after `"call"`. The binding runs while the key is pressed, so the
function must answer quickly: E0049 is what a call that waits too long gives.

## In scripts

```sh
if kachel call --json audio volume +5 >answer.json; then
  cat answer.json
else
  echo "the call failed with status $?"
fi
```

The exit code tells whether the call answered; `--json` gives the answer or the error with its code.

## Reloads and time

A call that arrives while the program is reloaded is answered by the new program: the offers belong to the generation that
runs (ADR 0034, ADR 0110). A call that was waiting when the reload began is carried to the new generation.

`kachel call` starts without the renderer and without the compiler, because a key waits for it. Its time is recorded in
ADR 0111.
