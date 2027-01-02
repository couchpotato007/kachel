//! The registry of diagnostic codes. Every code has a title and an explain text (`kachel explain CODE`).

/// What the registry knows about one diagnostic code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeInfo {
    pub code: &'static str,
    pub title: &'static str,
    pub explain: &'static str,
}

/// Codes that were released and are gone: never used again (SPEC 11.1).
pub const RETIRED: &[&str] = &["E0328", "E0514", "E0515", "W0008"];

/// All codes defined so far. Codes are stable once released; a ticket adds the codes it introduces.
pub const CODES: &[CodeInfo] = &[
    CodeInfo {
        code: "E0001",
        title: "file not found",
        explain: "\
E0001: file not found

kachel reads each path given on the command line. A path that does not exist gives this error,
for example because the file name is misspelled or the command runs in the wrong directory.

Wrong: the file is called empty.kl, not empty.kel.

    kachel check empty.kel

Corrected:

    kachel check empty.kl
",
    },
    CodeInfo {
        code: "E0002",
        title: "no pub fn main()",
        explain: "\
E0002: no `pub fn main()` in the program

`kachel run` starts the program at `pub fn main()` with no parameters. Without it there is nothing to
run. `kachel check` does not need a `main`.

Wrong: `main` is not `pub`, so it is not the entry point.

    fn main()
      print(1)
    end

Corrected:

    pub fn main()
      print(1)
    end
",
    },
    CodeInfo {
        code: "E0003",
        title: "position outside the file",
        explain: "\
E0003: position outside the file

`kachel query` takes a position as FILE:LINE:COL. The line must exist in the file (lines are counted from 1,
and a file that ends with a line break has no line after it). The column must be at most one more than the
number of characters on its line, so that a position at the end of a line is valid. The message says how many
lines the file has, or how many characters the line has.

Wrong: the file has 2 lines, so line 99 does not exist.

    kachel query type-at main.kl:99:1

Corrected: a line of the file.

    kachel query type-at main.kl:2:1
",
    },
    CodeInfo {
        code: "E0004",
        title: "malformed position argument",
        explain: "\
E0004: malformed position argument

A position argument of `kachel query` has the form FILE:LINE:COL, where the line and the column are positive
whole numbers. The file name is everything before the last two colons. A missing number, a zero, a letter or
a missing colon gives this error.

Wrong: the column is missing.

    kachel query defs main.kl:4

Corrected:

    kachel query defs main.kl:4:1
",
    },
    CodeInfo {
        code: "E0005",
        title: "cannot read source file",
        explain: "\
E0005: cannot read source file

kachel reads every `.kl` file as UTF-8 text. A file whose bytes are not valid UTF-8, or that the system cannot
read, gives this error at 1:1 of the file. The other files are still loaded. The package of the file is not
type-checked, because the file is missing from it.

Wrong: the file is saved in Latin-1, where the `ü` of a string is the single byte 0xFC, which is not valid UTF-8.

Corrected: save the file as UTF-8, which is the default of most editors.
",
    },
    CodeInfo {
        code: "E0006",
        title: "props do not fit the props type",
        explain: "\
E0006: `--props` does not fit the props of the component

`kachel render --props JSON` decodes the props of the component with the mapping of std/json (ADR 0020): the
JSON must be an object, each prop that is given must hold a value of its type, and a prop without a default must be
given. The message gives the JSON path of the first mismatch (`$` is the object). Invalid JSON is E0006 too.
A `--state` value is decoded the same way, with the JSON of the state's type; the message names the state (ADR 0024).

Wrong: `name` is a string, but the JSON gives a number.

    kachel render main.kl --component Greeting --props '{\"name\":3}' --size 200x40 --out x.png

Corrected: give a string.

    kachel render main.kl --component Greeting --props '{\"name\":\"world\"}' --size 200x40 --out x.png
",
    },
    CodeInfo {
        code: "E0007",
        title: "no such component in the root package",
        explain: "\
E0007: no component `Nope` in the root package

`kachel render` renders one component of the root package, whether it is `pub` or not. The name must be declared
with `component` in that package; a function or a component of an imported package is not found.

Wrong: the program declares `Greeting`, not `Nope`.

    kachel render main.kl --component Nope --size 200x40 --out x.png

Corrected: name the component.

    kachel render main.kl --component Greeting --size 200x40 --out x.png
",
    },
    CodeInfo {
        code: "E0008",
        title: "no such state, or a state without a JSON form",
        explain: "\
E0008: no `state` `total` in `Counter`

`kachel render --state PATH.NAME=JSON` sets a `state` of the instance at PATH: the root component's name, then the
names of the child instances (`Counter/Badge[0]`, SPEC 10.2). NAME must be a `state` declared in the body of that
component; a `derived` value cannot be set. A `state` whose type has a variable or no JSON form cannot be set from the
command line (ADR 0024).

Wrong: `Counter` has no state `total`.

    kachel render main.kl --component Counter --state Counter.total=5 --size 200x40 --out x.png

Corrected: name a state of the component.

    kachel render main.kl --component Counter --state Counter.count=5 --size 200x40 --out x.png
",
    },
    CodeInfo {
        code: "E0009",
        title: "fake time file cannot be read or parsed",
        explain: "\
E0009: the fake time file cannot be read or parsed

`kachel run` and `kachel render` take `--fake time=FILE`: a JSON file with the start of the clock as an RFC 3339 time,
an optional zone (an IANA name, UTC by default), an optional end, `until` (default: start plus 60s), and `events`: a list of
changes of the clock at `after_ms` from the start, each with `to` (an RFC 3339 time: the wall clock jumps to it) or `tz` (an IANA name:
the zone changes), or both. A file that cannot be read, is not JSON, has another field, or has a time or a zone that is not valid, or
an event with a negative `after_ms` or with neither `to` nor `tz`, gives this error, and names the place (`events[1].tz`).

Wrong: `start` is not an RFC 3339 time.

    {\"start\": \"19.12.2026 12:34\"}

Corrected: write the time as RFC 3339, with a zone.

    {\"start\": \"2026-12-19T12:34:00Z\", \"tz\": \"Europe/Berlin\"}
",
    },
    CodeInfo {
        code: "E0010",
        title: "no fake for the service, or a malformed --fake",
        explain: "\
E0010: there is no fake for the service `pipewire`

`--fake SERVICE=FILE` gives the fake of a built-in service, which runs from a file instead of the real system
(ADR 0025, ADR 0027). The fakes are `time`, `niri`, `fs` (ADR 0093), where `fs=DIR` names a directory that stands for
`/`, `dbus` (ADR 0102), `audio` (ADR 0113), `brightness` (ADR 0114), `clipboard` (ADR 0115), `idle` (ADR 0118), `system` (ADR 0121),
`keyboard`, `nightlight` and `http`. The option must have the form SERVICE=FILE, and `--fake-log` needs `--fake niri=FILE`,
`--fake fs=DIR`, `--fake dbus=FILE`, `--fake audio=FILE`, `--fake brightness=FILE`, `--fake clipboard=FILE`, `--fake system=FILE`
or `--fake http=FILE`. `--real SERVICE` takes `dbus`, `audio`, `brightness` or `nightlight`, and not together with the fake of the
same service.

Wrong: `pipewire` has no fake.

    kachel run --fake pipewire=state.json main.kl

Corrected: give the fake clock.

    kachel run --fake time=clock.json main.kl
",
    },
    CodeInfo {
        code: "E0011",
        title: "no inspector socket",
        explain: "\
E0011: no inspector socket found

`kachel inspect` talks to a running shell through its inspector socket (ADR 0031). Without `--socket` or `--pid` it
takes the only socket in `$XDG_RUNTIME_DIR/kachel/` (or `/tmp/kachel-UID/`). The socket opens when the shell opens its
first surface, so none is there while no headless shell runs, or while the shell has not opened a bar yet.

Wrong: no shell is running.

    kachel inspect tree

Corrected: start the shell, then inspect it.

    kachel run --headless --fake time=clock.json shell.kl &
    kachel inspect tree

`kachel call` (ADR 0111) takes the same socket. It names no shell when exactly one runs, and then E0011 means that none does
or that `--shell PATH` or `--pid PID` names no running shell; the message lists the running shells.

Wrong: `kachel call --shell ./bar` names a program that no running shell has.

    kachel call --shell ./bar kachel sum 1 2

Corrected: name the program of a running shell, or start it.

    kachel run --headless bar &
    kachel call --shell ./bar kachel sum 1 2
",
    },
    CodeInfo {
        code: "E0012",
        title: "several inspector sockets",
        explain: "\
E0012: several inspector sockets

Without `--socket` or `--pid`, `kachel inspect` needs exactly one socket in the socket directory (ADR 0031). Two
headless shells run at once have one each, named by their process id.

Wrong: two shells run, and the client does not know which one to ask.

    kachel inspect tree

Corrected: name the process of the shell.

    kachel inspect --pid 4242 tree

`kachel call` (ADR 0111) with several running shells names one of them by its program with `--shell PATH` (a directory
matches the program of that project, as `kachel run DIR` reads it) or by its process id with `--pid PID`. The message
lists the process id and the program of each shell. If several shells run the same program, `--shell` is E0012 too:
name the process with `--pid`.

Wrong: two shells run, both of the program `bar`, and the call names it with `--shell`.

    kachel call --shell ./bar kachel sum 1 2

Corrected: name the process of the shell.

    kachel call --pid 4242 kachel sum 1 2
",
    },
    CodeInfo {
        code: "E0049",
        title: "a call of calls did not answer in time",
        explain: "\
E0049: the function did not answer within 5 s

`kachel call` waits 5 s for the answer of the function it calls (ADR 0111). The function may still be running in the
shell: a loop that does not end, or a call that waits for something the shell does not do. The command gives up and
exits with code 1; the shell is not stopped, and a later call waits in the same way while the function runs.

Wrong: the function `spin` loops for ever, and the call waits for it.

    kachel call kachel spin

Corrected: give the function an end. A loop must stop; the function then answers at once, and the state it changes
is what the bar shows after the call.

    kachel call kachel reset
",
    },
    CodeInfo {
        code: "E0013",
        title: "the inspector socket does not answer",
        explain: "\
E0013: cannot talk to the inspector socket

The socket named by `--socket` or found by `kachel inspect` is not a running shell: the shell has exited, or the file is
left over from a killed one (ADR 0031). A shell removes its socket when it exits normally.

Wrong: the socket file names a shell that is gone.

    kachel inspect --socket /run/user/1000/kachel/4242.sock tree

Corrected: ask a shell that runs, or start one.

    kachel run --headless shell.kl &
    kachel inspect tree
",
    },
    CodeInfo {
        code: "E0014",
        title: "clock.advance needs a fake clock",
        explain: "\
E0014: the clock is not fake

`clock.advance` moves the virtual clock of the shell (ADR 0031, renamed from `time.advance` in #122). A real clock cannot be
moved, so the shell must run with a fake clock, which does not move on its own while an inspector is open.

Wrong: the shell has no fake clock.

    kachel run --headless --inspect-socket s.sock shell.kl

Corrected: give it the fake time file.

    kachel run --headless --inspect-socket s.sock --fake time=clock.json shell.kl
",
    },
    CodeInfo {
        code: "E0015",
        title: "the inspector socket cannot be opened",
        explain: "\
E0015: the inspector socket cannot be opened

`--inspect-socket PATH` puts the socket of the inspector at PATH (ADR 0031). Its directory must exist: a socket is not
created in a missing directory. The default directory `$XDG_RUNTIME_DIR/kachel` is created by the shell itself.

Wrong: the directory of the socket does not exist.

    kachel run --headless --inspect-socket run/s.sock shell.kl

Corrected: create the directory first.

    mkdir run
    kachel run --headless --inspect-socket run/s.sock shell.kl
",
    },
    CodeInfo {
        code: "E0016",
        title: "no Wayland display for the bars",
        explain: "\
E0016: no Wayland display for the bars

`kachel run` shows its bars on the Wayland display named by `$WAYLAND_DISPLAY` (ADR 0032). When the variable is not set,
a `shell.bar` the program asks for is refused with this error: the run goes on without the bar and exits with code 1.
When the variable names a display that cannot be reached, the run stops with this error. A display that exists but whose
library cannot be loaded is E0030. `--headless` renders the bars
offscreen instead, and needs no display.

Wrong: a bar in a session without a Wayland display.

    kachel run shell.kl

Corrected: render the bars offscreen, or run in a Wayland session.

    kachel run --headless shell.kl
",
    },
    CodeInfo {
        code: "E0017",
        title: "not yet supported by the JIT",
        explain: "\
E0017: not yet supported by the JIT

`kachel run --backend=jit`, `kachel test --backend=jit` and `kachel render --backend=jit` compile the program before they run
it. A construct the JIT does not compile yet stops the run before any output, with this error at the construct. A run without
`--backend` does not stop: the JIT is the default backend, and a run that it refuses goes on with the interpreter and the
warning W0011 (ADR 0059). `--backend=interp` runs the program with the interpreter, which supports every construct.

Wrong: a string literal under the JIT, which does not compile strings yet.

    kachel run --backend=jit hello.kl

Corrected: run the program with the interpreter.

    kachel run hello.kl
",
    },
    CodeInfo {
        code: "E0018",
        title: "backend mismatch",
        explain: "\
E0018: backend mismatch

`kachel run --backend=both`, `kachel test --backend=both` and `kachel render --backend=both` run the program on the interpreter
and on the JIT, and compare what they show: the stdout, stderr and exit code of a run (for `test`: the result of each
test), and for a render its stderr, exit code, scene JSON and PNG. This error means that they differ. The message names the
first differing stream (`stdout`, `stderr` or `exit`, `test` for `kachel test`, or for a render `scene` and `png`, where
the message names the first differing pixel) and its line, and the notes show both sides of that line. The interpreter is
the oracle, so the JIT has the bug: a program that runs the same on both backends does not produce this error.

Wrong: a JIT that prints a different number than the interpreter does.

    kachel run --backend=both hello.kl

Corrected: run the program with the interpreter, and file the program with the output of `--backend=both --json`.

    kachel run --backend=interp hello.kl
",
    },
    CodeInfo {
        code: "E0019",
        title: "unknown stage",
        explain: "\
E0019: unknown stage

`kachel dump PATH --stage=STAGE` prints the IR of the program at one stage (ADR 0041). `--stage` is required. The stage
`clif` is the Cranelift IR that the JIT makes of each function; the stage `mono` is the program after monomorphization,
one instance per function and concrete type arguments (ADR 0044). The stage `low` is each instance with its reference
counts: `dup` or `move` at each read of a local, `reuse` at a record update that reuses its base, `tail` at a tail call
(ADR 0054). This error means that `--stage` is missing or names no stage. The message lists the stages that exist.

Wrong: a stage that does not exist.

    kachel dump --stage=ast hello.kl

Corrected: name a stage from the list.

    kachel dump --stage=clif hello.kl
",
    },
    CodeInfo {
        code: "E0020",
        title: "no compiled function with that name",
        explain: "\
E0020: no compiled function with that name

`kachel dump --stage=clif --function NAME` keeps only the functions with that name. The dump shows the functions the JIT
compiles from `pub fn main()`: the initializers of the top-level lets and the functions they reach, under the names that
panic stack frames show. A function that `main` never reaches is not compiled, so it has no CLIF. The message lists the
compiled functions.

Wrong: a function that `main` does not call.

    kachel dump --stage=clif --function helper hello.kl

Corrected: name one of the listed functions.

    kachel dump --stage=clif --function main hello.kl
",
    },
    CodeInfo {
        code: "E0021",
        title: "no benchmark program",
        explain: "\
E0021: no benchmark program in `PATH`

`kachel bench PATH` measures the programs at PATH (ADR 0056). PATH is a program: a `.kl` file, or a directory with `.kl`
files, as `kachel run` takes it. Or PATH is a directory of programs: each of its subdirectories that has `.kl` files and a
`pub fn main()` is one benchmark, named by the subdirectory. This error means that PATH has no benchmark program: an empty
directory, or a directory whose subdirectories have no `main`.

Wrong: a directory with no program in it.

    kachel bench empty

Corrected: name a program, or a directory that holds programs in its subdirectories.

    kachel bench bench
",
    },
    CodeInfo {
        code: "E0101",
        title: "unexpected token",
        explain: "\
E0101: expected X, found Y

The parser met a token that cannot come at this point. The message says what it expected and what
it found.

Wrong: the `=` of the `let` is missing.

    pub fn main()
      let x 1
      print(x)
    end

Corrected:

    pub fn main()
      let x = 1
      print(x)
    end

Two more places where it is met often: a call or an assignment at the top level of a file goes into a
function, such as `pub fn main()`; and an assignment as the body of a match arm goes into a block:
`Some(x) => do n = x end`.
",
    },
    CodeInfo {
        code: "E0102",
        title: "invalid number literal",
        explain: "\
E0102: invalid number literal

An integer literal (`42`, `1_000`, `0xff`, `0b1010`) must fit in 64 bits. A float literal (`1.5`,
`1e-3`) needs a digit after its dot. `1.` is not a float.

Wrong: `1.` has no digit after the dot.

    pub fn main()
      let ratio = 1.
    end

Corrected:

    pub fn main()
      let ratio = 1.0
    end
",
    },
    CodeInfo {
        code: "E0103",
        title: "unexpected character",
        explain: "\
E0103: unexpected character

The character is not part of Kachel's syntax. The lexer skips it and goes on.

Wrong: `$` is not an operator.

    pub fn main()
      print(1 $ 2)
    end

Corrected: use the operator that is meant.

    pub fn main()
      print(1 + 2)
    end
",
    },
    CodeInfo {
        code: "E0104",
        title: "unterminated string",
        explain: "\
E0104: unterminated string

A string starts with `\"` and ends with `\"` on the same line. Strings do not span lines; write `\\n`
inside the string for a newline.

Wrong: the closing quote is missing.

    pub fn main()
      let s = \"hello
    end

Corrected:

    pub fn main()
      let s = \"hello\"
    end
",
    },
    CodeInfo {
        code: "E0107",
        title: "invalid escape sequence",
        explain: "\
E0107: invalid escape sequence

A backslash in a string starts an escape: `\\n` (newline), `\\t` (tab), `\\\\` (backslash), `\\\"` (quote),
`\\{` (a literal brace) or `\\u{HEX}` (a Unicode character with one to six hex digits, at most 10FFFF).
Any other sequence is an error.

Wrong: `\\q` is not an escape.

    pub fn main()
      print(\"bad \\q\")
    end

Corrected: write the character itself, or use one of the escapes.

    pub fn main()
      print(\"good \\\\q\")
    end
",
    },
    CodeInfo {
        code: "E0105",
        title: "break or continue outside a loop",
        explain: "\
E0105: `break` outside a loop

`break` leaves the innermost `while` loop, and `continue` starts its next round. Both only make sense
inside a `while ... do ... end` in the same function.

Wrong: `break` is not inside a loop.

    pub fn main()
      break
    end

Corrected: put it inside the loop.

    pub fn main()
      while true do
        break
      end
    end
",
    },
    CodeInfo {
        code: "E0106",
        title: "var outside a function body",
        explain: "\
E0106: `var` outside a function body

A `var` is a mutable local. It can only be declared inside a function body; a top-level name is a
`let` and never changes.

Wrong: a top-level `var`.

    var count = 0

    pub fn main()
      print(count)
    end

Corrected: declare the variable inside the function that changes it.

    pub fn main()
      var count = 0
      count += 1
      print(count)
    end
",
    },
    CodeInfo {
        code: "E0201",
        title: "undefined name",
        explain: "\
E0201: undefined name

A name is used where no parameter, local, top-level item or built-in has that name. Check the
spelling, or define the name. Top-level items can refer to each other in any order, also across the
files of one package.

If the name is a `pub` item of a package that the file imports, the fix writes the qualifier: `shapes.area`
instead of `area`. Items of other packages are always reached with the qualifier.

Wrong: `total` is misspelled as `totl`.

    pub fn main()
      let total = 3
      print(totl)
    end

Corrected:

    pub fn main()
      let total = 3
      print(total)
    end

Wrong: `area` is a `pub` item of the imported package `geo/shapes`, so it needs its qualifier.

    import \"geo/shapes\"

    pub fn main()
      print(area(3))
    end

Corrected: the name of the package (the last segment of its path) comes first.

    import \"geo/shapes\"

    pub fn main()
      print(shapes.area(3))
    end
",
    },
    CodeInfo {
        code: "E0202",
        title: "name is already defined",
        explain: "\
E0202: name is already defined

Each top-level name is unique in its package, across all its files: two items of a package cannot
share a name, whatever their visibility. An import name also counts: `import \"geo/shapes\"` binds
`shapes` in its file, so no item of the package may be called `shapes` where that file can see it.
The label points to the other definition.

Wrong: `area` is defined in two files of one package.

    pub fn area(): int
      1
    end

Corrected: one of them gets a different name (in the other file).

    pub fn area(): int
      1
    end

    pub fn perimeter(): int
      2
    end

Wrong: an item and an import of the same name in one file.

    import \"geo/shapes\"

    let shapes = 1

Corrected: rename the item.

    import \"geo/shapes\"

    let scale = 1
",
    },
    CodeInfo {
        code: "E0205",
        title: "import cycle",
        explain: "\
E0205: import cycle: a -> b -> a

Packages may not import each other in a cycle. Each `import` in the cycle has a label; the primary
span is the import that closes the cycle. Break the cycle by moving the shared items into a third
package that both import.

Wrong: `a` imports `b`, and `b` imports `a`.

    a/a.kl:  import \"b\"
    b/b.kl:  import \"a\"

Corrected: `b` does not import `a`; the shared item moves to a package `c` that both use.

    a/a.kl:  import \"c\"
    b/b.kl:  import \"c\"
",
    },
    CodeInfo {
        code: "E0207",
        title: "unknown package",
        explain: "\
E0207: unknown package `geo/shapes`

An `import` names a package that does not exist. A path that starts with `std/` names a standard
package; any other path names a directory below the project root, and that directory must contain
`.kl` files. The note gives the place that was searched.

Wrong: there is no `nowhere` directory next to the file.

    import \"nowhere\"

Corrected: import a package that exists, or create its directory with its `.kl` files.

    import \"std/math\"
",
    },
    CodeInfo {
        code: "E0208",
        title: "item is not pub",
        explain: "\
E0208: `helper` is not pub

Only `pub` items can be used from another package. An item without a modifier is visible in its own
package, and a `local` item only in its own file. The fix makes the item `pub` in its declaration.

Wrong: `helper` is declared without `pub` in package `geo/shapes`.

    import \"geo/shapes\"

    pub fn main()
      print(shapes.helper())
    end

Corrected: `helper` is `pub`.

    pub fn helper(): int
      2
    end
",
    },
    CodeInfo {
        code: "E0209",
        title: "local item used from another file",
        explain: "\
E0209: `secret` is local to another file

A `local` item is visible only in the file that declares it, not in the other files of its package. The
label points to the declaration. Either remove `local` (the item is then visible in the package) or
move the use into the file that declares the item.

Wrong: `secret` is declared `local` in `a.kl` and used in `b.kl`.

    local fn secret(): int
      1
    end

Corrected: without `local` it is visible in the whole package.

    fn secret(): int
      1
    end
",
    },
    CodeInfo {
        code: "E0210",
        title: "package has no item",
        explain: "\
E0210: package `shapes` has no item `nope`

A qualified name `m.name` must name an item of the package that `m` imports. The package has no
top-level item of that name.

Wrong: `nope` is not defined in `geo/shapes`.

    import \"geo/shapes\"

    pub fn main()
      print(shapes.nope)
    end

Corrected: use a name the package defines.

    import \"geo/shapes\"

    pub fn main()
      print(shapes.area(3))
    end
",
    },
    CodeInfo {
        code: "E0211",
        title: "not an imported package",
        explain: "\
E0211: `shapes` is a package, not a value

Only an imported package has items, and it is reached as `name.item`. An import name used alone is not a
value, and `.` after a value (a local or a parameter) is not a field access: M1 has no records. The
label says what to write instead.

Wrong: `shapes` is used as a value, and `n` as a package.

    import \"geo/shapes\"

    pub fn main()
      let n = 1
      print(shapes)
      print(n.x)
    end

Corrected: name an item of the package; do not use `.` on a value.

    import \"geo/shapes\"

    pub fn main()
      let n = 1
      print(shapes.area(n))
    end
",
    },
    CodeInfo {
        code: "E0212",
        title: "import name is already used",
        explain: "\
E0212: `shapes` is already imported in this file

Two `import` declarations of one file bind the same name. The name is the last segment of the path,
or the name after `as`. Rename one of them with `as`.

Wrong: `geo/shapes` is imported twice under the name `shapes`.

    import \"geo/shapes\"
    import \"geo/shapes\" as shapes

Corrected: import the package once, or give the second one another name.

    import \"geo/shapes\"
    import \"geo/shapes\" as other
",
    },
    CodeInfo {
        code: "E0203",
        title: "assignment to a value that is not a var",
        explain: "\
E0203: cannot assign to `x`, which is not a var

Only a `var` can be assigned to with `=` or a compound operator. A `let` binds a value once, and a
parameter or a top-level name cannot change either. The label shows where the name was declared. For
a `let` in a function the fix is to declare it with `var` instead.

Wrong: `count` is declared with `let`.

    pub fn main()
      let count = 1
      count = 2
      print(count)
    end

Corrected: declare it with `var`.

    pub fn main()
      var count = 1
      count = 2
      print(count)
    end
",
    },
    CodeInfo {
        code: "E0204",
        title: "cyclic initialization of top-level let",
        explain: "\
E0204: cyclic initialization of top-level let

Top-level `let`s are set before `main` runs, each after the lets it needs. A `let` needs the lets its value
uses, directly or through the body of a function it calls. When these needs form a cycle, no order
exists, and the label on each `let` names the `let` it needs next.

Wrong: `a` needs `b`, and `b` needs `a`.

    let a = b + 1
    let b = a * 2

    pub fn main()
      print(a)
    end

Corrected: break the cycle, for example by giving one of the values directly.

    let b = 1
    let a = b + 1

    pub fn main()
      print(a)
    end
",
    },
    CodeInfo {
        code: "E0301",
        title: "type mismatch",
        explain: "\
E0301: type mismatch

An expression has a different type from the one its place expects. The message names both types.
The label points at where the expected type comes from: an annotation, an operator, an `if`, a
parameter or a return type.

Wrong: the condition of `if` must be a `bool`, but `1` is an `int`.

    pub fn main()
      if 1 then
        print(2)
      end
    end

Corrected: compare the number with something to get a `bool`.

    pub fn main()
      if 1 == 1 then
        print(2)
      end
    end
",
    },
    CodeInfo {
        code: "E0302",
        title: "wrong number of arguments",
        explain: "\
E0302: wrong number of arguments

A call passes more or fewer arguments than the function has parameters.

Wrong: `add` takes two arguments, but the call passes one.

    fn add(a: int, b: int): int
      a + b
    end

    pub fn main()
      print(add(1))
    end

Corrected:

    fn add(a: int, b: int): int
      a + b
    end

    pub fn main()
      print(add(1, 2))
    end
",
    },
    CodeInfo {
        code: "E0303",
        title: "called value is not a function",
        explain: "\
E0303: called value is not a function

Only functions can be called with parentheses. The value in front of the parentheses has another
type, here `int`.

Wrong: `n` is a number, not a function.

    pub fn main()
      let n = 3
      print(n(1))
    end

Corrected: call a function.

    fn double(n: int): int
      n * 2
    end

    pub fn main()
      print(double(3))
    end
",
    },
    CodeInfo {
        code: "E0217",
        title: "not an element",
        explain: "\
E0217: `Foo` is not an element

An element `Name { ... }` names a built-in element (`Text` or `Row`) or a component declared in the same package
(SPEC 10.1). Any other name is not an element.

Wrong: `Foo` is neither a built-in element nor a component of the package.

    component Bad()
      Foo {}
    end

Corrected: use `Text` or a component.

    component Good()
      Text { text = \"hi\" }
    end
",
    },
    CodeInfo {
        code: "E0305",
        title: "missing required prop",
        explain: "\
E0305: missing required prop `text` of `Text`

A prop without a default must be set when the element is written. A prop written as `name = expr` is set, and
`name` alone is `name = name`. The label names the prop.

Wrong: `text` has no default, and this `Text` does not set it.

    component Bad()
      Text {}
    end

Corrected: set the prop.

    component Good()
      Text { text = \"hi\" }
    end
",
    },
    CodeInfo {
        code: "E0306",
        title: "no such prop",
        explain: "\
E0306: `Text` has no prop `bogus`

An element sets only the props its element or component declares, and each prop once. The label points at the
name of the prop.

Wrong: `Text` has no prop `bogus`, and `text` is set twice.

    component Bad()
      Text { text = \"a\", bogus = 1, text = \"b\" }
    end

Corrected: remove the prop that does not exist and set each prop once.

    component Good()
      Text { text = \"a\" }
    end
",
    },
    CodeInfo {
        code: "E0307",
        title: "element takes no children",
        explain: "\
E0307: `Text` takes no children

`Row`, `Column` and `Box` take children: the unnamed entries of their element, each an `Element`. `Text` and
components take their content through props. A component's props are set with `name = value`.

Wrong: `Text` takes no children, so `Text { text = \"b\" }` cannot be inside `Text`.

    component Bad()
      Text { text = \"a\", Text { text = \"b\" } }
    end

Corrected: put the two texts in a `Row`.

    component Good()
      Row { Text { text = \"a\" }, Text { text = \"b\" } }
    end
",
    },
    CodeInfo {
        code: "E0325",
        title: "state or derived outside a component body",
        explain: "\
E0325: `state` outside a component body

`state` and `derived` declare reactive values (SPEC 10.2). They belong to a component or to a package: the body of a
`component` declares them, directly and not inside an `if` or a nested block, and so does the top level of a file
(package state). A function or `pub fn main()` cannot declare them. The label marks the keyword.

Wrong: `state` in a function.

    pub fn main()
      state count = 0
      print(count)
    end

Corrected: declare it in the body of a component.

    component Counter()
      state count = 0
      Text { text = \"{count}\" }
    end
",
    },
    CodeInfo {
        code: "E0326",
        title: "state written in the body of its component",
        explain: "\
E0326: cannot write `x` in the body of its component

A `state` is written by a closure of its component, such as an event handler: `x = e` or `x += e` inside a `fn`.
Written directly in the body, the write would run when the component is built, and the body runs once (ADR 0009).
A `derived` value cannot be written at all (E0203). The label shows where the state is declared. The same holds for the
package state that a component of the package writes; a named function of the package may write it too.

Wrong: `count` is written in the body.

    component Counter()
      state count = 0
      count = 1
      Text { text = \"{count}\" }
    end

Corrected: the write is in a closure, which runs when it is called.

    component Counter()
      state count = 0
      let bump = fn() count += 1 end
      Text { text = \"{count}\" }
    end
",
    },
    CodeInfo {
        code: "E0347",
        title: "package state written by another package",
        explain: "\
E0347: cannot write `theme.dark`: only its own package writes package state

A `state` at the top level of a package can be read wherever its name is visible, but only the functions and handlers of
the package that declares it write it (ADR 0090). So every change of it is found in one package. The label shows
the declaration. `pub` does not change this: it makes the name readable.

Wrong: another package writes the state.

    -- theme/theme.kl
    pub state dark = true

    -- main.kl
    import \"theme\"

    pub fn main()
      theme.dark = false
    end

Corrected: the package offers a function for the change.

    -- theme/theme.kl
    pub state dark = true
    pub fn toggle() dark = not dark end

    -- main.kl
    import \"theme\"

    pub fn main()
      theme.toggle()
    end
",
    },
    CodeInfo {
        code: "E0348",
        title: "package state read by a top-level let",
        explain: "\
E0348: a top-level `let` reads the state value `dark`

A top-level `let` is computed once, when the program starts. If its value reads package state (a `state` or a `derived`
at the top level, ADR 0090), it would keep the first value for ever, while the state goes on changing. A `derived` value is
computed again whenever something it read changes. A lambda in the value of a `let` may read package state: it reads
it at each call. The second label shows the declaration of what is read.

Wrong: `label` stays \"dark\".

    state dark = true
    let label = if dark then \"dark\" else \"light\" end

Corrected: `label` follows `dark`.

    state dark = true
    derived label = if dark then \"dark\" else \"light\" end
",
    },
    CodeInfo {
        code: "E0327",
        title: "a motion outside an animated value",
        explain: "\
E0327: `~` animates a property of an element or an argument of a paint

`value ~ motion` (ADR 0077) is refused unless it is the whole value of a property of a built-in element: the property glides
to each new value. A `~` on a gliding argument of a paint (`Fill`'s color, a border's width and color) is accepted; a `~` on
any other argument of a paint is refused. Anywhere else (a function, a `let`, a `derived`, a component's prop, another
argument of a paint) the message is \"`~` animates a property of an element or an argument of a paint\", and `~` does not
chain: write one motion.

Wrong: the `~` is the result of a function, not a property.

    fn wide(): Length
      200px ~ Bouncy
    end

Corrected: the `~` stands at the property.

    component Bar()
      Box { width = 200px ~ Bouncy }
    end
",
    },
    CodeInfo {
        code: "E0329",
        title: "a spacing property is negative",
        explain: "\
E0329: a spacing property is negative

The spacing properties `padding`, its sides and axes (`padding_x`, `padding_left` and so on) and `gap` are 0px or
more: a negative padding or gap is refused, and the label shows the value. A margin may be negative, as in CSS. A
spacing value that is computed, not written as a literal, is clamped to 0px at run time without a message. The `slice` of an
`Image` is 0px or more too (#175).

Wrong: a negative `padding_left`.

    component Chip()
      Box { padding_left = -4px, Text { text = \"x\" } }
    end

Corrected: a padding of 0px or more.

    component Chip()
      Box { padding_left = 4px, Text { text = \"x\" } }
    end
",
    },
    CodeInfo {
        code: "E0330",
        title: "`place`, `x` or `y` outside a `Box`",
        explain: "\
E0330: `place` only works on a child of a `Box`

The props `place`, `x` and `y` place a child of a `Box` out of the flow. A `Row`, `Column` or `Scroll` lays its children
out in a line, so a child of one of them has no place to go: the checker refuses these props on a built-in child written
directly in a `Row`, `Column` or `Scroll`. The label names the parent. To place an element, put it in a `Box`.

Wrong: `place` on a child of a `Row`.

    component Chip()
      Row { Box { place = TopRight, Text { text = \"x\" } } }
    end

Corrected: the placed child is in a `Box`.

    component Chip()
      Box { Box { place = TopRight, Text { text = \"x\" } } }
    end
",
    },
    CodeInfo {
        code: "E0331",
        title: "an opacity is outside 0.0 to 1.0",
        explain: "\
E0331: an opacity is outside 0.0 to 1.0

The prop `opacity` is a factor from 0.0 (invisible) to 1.0 (opaque). A literal written outside that range is refused, and
the label shows the value. A computed opacity that leaves the range is clamped to it at run time without a message.

Wrong: an opacity of 1.5.

    component Chip()
      Box { opacity = 1.5, Text { text = \"x\" } }
    end

Corrected: an opacity from 0.0 to 1.0.

    component Chip()
      Box { opacity = 0.5, Text { text = \"x\" } }
    end
",
    },
    CodeInfo {
        code: "E0332",
        title: "an options record has no such field",
        explain: "\
E0332: an options record has no such field

A record literal written directly as the argument of `Shadow` may leave fields out; the missing ones take their defaults
(`x`, `y`, `blur`, `spread` are 0px, `color` is #00000040). A field `Shadow` does not have is refused, and the label
shows the name. The options are x, y, blur, spread and color. A record that is not a literal (a variable) must have
every field.

Wrong: `Shadow({blurr = 8px})`, a misspelt option.

    component Card()
      Box { paint = [Shadow({blurr = 8px})] }
    end

Corrected: the option `blur`.

    component Card()
      Box { paint = [Shadow({blur = 8px})] }
    end
",
    },
    CodeInfo {
        code: "E0333",
        title: "a modifier is not a block",
        explain: "\
E0333: a modifier is not a block

A modifier, `hover`, `focused` or `pressed`, takes a block of properties written directly as its value:
`hover = { color = #ffffff }`.
A name or any other expression is refused, and the label shows the value. The block gives the properties it names while the
modifier holds; the element's own properties are the base.

Wrong: a variable that holds the look.

    component Chip()
      Box { hover = active_look, Text { text = \"x\" } }
    end

Corrected: the block written in place.

    component Chip()
      Box { hover = { paint = [Fill(#316ac5)] }, Text { text = \"x\" } }
    end
",
    },
    CodeInfo {
        code: "E0334",
        title: "an entry cannot change in a modifier",
        explain: "\
E0334: an entry cannot change in a modifier

A modifier block holds look and layout properties. The handlers (`on_click`, `on_right_click`, `on_middle_click`,
`on_wheel`, `on_key`, `on_hover`, `on_drag`, `on_load`, `on_change`, `on_submit`, `on_dismiss`, `on_close`), `id`,
`focusable`, `in_view`, `text`, `placeholder`, `autofocus`, `title`, `app_id`, `place` and the modifiers themselves (`hover`,
`focused`, `pressed`) are not allowed in a block, and the label shows the name. A handler belongs on the element itself.

Wrong: a handler in a block.

    component Chip()
      Box { hover = { on_click = go }, Text { text = \"x\" } }
    end

Corrected: the handler on the element, the look in the block.

    component Chip()
      Box { on_click = go, hover = { color = #ffffffff }, Text { text = \"x\" } }
    end
",
    },
    CodeInfo {
        code: "E0335",
        title: "a property that does not glide",
        explain: "\
E0335: a property that does not glide

`value ~ motion` animates a property of a built-in element. Only a `Length`, a `float`, a `Color` or a paint stack
(`[Paint]`) glides; any other property changes at once, and the label shows its type. The `~` is refused with this code:
remove the motion, or use a property that glides.

Wrong: `weight` is an integer prop; it changes at once.

    component Bar()
      Text { text = \"a\", weight = 700 ~ Smooth }
    end

Corrected: no motion on the property that does not glide.

    component Bar()
      Text { text = \"a\", weight = 700 }
    end
",
    },
    CodeInfo {
        code: "E0336",
        title: "a shader or image file cannot be read",
        explain: "\
E0336: a shader or image file cannot be read

`Shader(PATH, PARAMS)` names a `.wgsl` file relative to the project root, as an import names a package. The file is
missing, unreadable, or not UTF-8: the reason follows the message, and the error is at the path. The call still has
the type `Paint`, so the rest of the program is checked.

`Image(PATH)` names a PNG, JPEG, WebP or SVG file the same way (#175, #176, ADR 0091). The reason is one of: the file
is missing; the file cannot be read; not a PNG, JPEG, WebP or SVG image (the content is none of them, whatever the
name says); broken PNG image, broken JPEG image or broken WebP image, with the decoder's reason (a cut or corrupt
file, a JPEG cut short); an animated WebP image is not supported; broken SVG image, with the parser's reason (an SVG
that is not well-formed). A path that is a string literal is read by `check`; a computed path is read when it is first
shown, and then a failure shows an empty paint.

Wrong: `gloss.wgsl` is not in the project.

    component Panel()
      Box { paint = [Shader(\"gloss.wgsl\", {strength = 0.5})] }
    end

Corrected: the file is in the project root, with the spelling of the call.
",
    },
    CodeInfo {
        code: "E0337",
        title: "a WGSL error in a shader file",
        explain: "\
E0337: a WGSL error in a shader file

The shader file is not valid WGSL, or naga's validation refuses it: a syntax error, an unknown type, a type that does
not match. The error is reported in the `.wgsl` file, at its line and column in that file (Kachel's own declarations
come after the file's text, so its lines stay). Reported once per file, however many calls name it.

Wrong: a missing `;` is not a WGSL expression.

    fn paint(in: Input, p: Params) -> vec4f {
      let gloss = p.strength +;
      return p.tint * gloss;
    }

Corrected: the expression is complete.

    fn paint(in: Input, p: Params) -> vec4f {
      let gloss = p.strength;
      return p.tint * gloss;
    }
",
    },
    CodeInfo {
        code: "E0338",
        title: "a shader parameter is missing, unknown or of the wrong type",
        explain: "\
E0338: a shader parameter is missing, unknown or of the wrong type

`Shader(NAME, PARAMS)` with a Kachel function takes a record that gives each parameter of the function's `p` once, with
the type it has there: a `float` or a `Length`, an `int`, a `bool`, a `Color` or a vector. A parameter the function does
not have is named with the closest name. A missing parameter is reported at the record (at the call when there is no record).
A WGSL file (`Shader(PATH, PARAMS)`) is the same: the record must give every field of the file's `Params` struct, with
`f32` a float or a Length, `i32` an int, `u32` a bool and `vec4f` a Color.

Wrong: `tint` is missing, and `strength` takes a float, not a Color.

    fn gloss(input, p: {strength: float, tint: Vec4})
      p.tint * p.strength
    end

    component Panel()
      Box { paint = [Shader(gloss, {strength = #ff0000ff})] }
    end

Corrected: each parameter, with its type.

    fn gloss(input, p: {strength: float, tint: Vec4})
      p.tint * p.strength
    end

    component Panel()
      Box { paint = [Shader(gloss, {strength = 0.5, tint = #ff0000ff})] }
    end
",
    },
    CodeInfo {
        code: "E0339",
        title: "a shader call is written in a form that is not allowed",
        explain: "\
E0339: a shader call is written in a form that is not allowed

`Shader` takes as its first argument the name of a top-level function (ADR 0083), or a string literal without
interpolation that names a WGSL file. It takes an optional record literal of parameters, and it is always called:
`Shader(gloss)`, `Shader(gloss, {...})`, `Shader(\"file.wgsl\")` or `Shader(\"file.wgsl\", {...})`. A variable or a
computed string as the first argument, a parameter that is not a record literal, the wrong number of arguments and a
bare `Shader` are refused. `Image` is called the same way, with a path of any kind and an options record literal:
`Image(PATH)` or `Image(PATH, {slice = 6px, fit = Cover})` (#175). Its first argument may also be the `Bytes` that
`icons.pixels` made (ADR 0106). The variant `Pixels` is never written: `Pixels(...)`, or a bare `Pixels`, is E0339 too.

Wrong: the function is held in a variable, and `Shader` takes it from there.

    fn gloss(input, p: {strength: float, tint: Vec4})
      p.tint * p.strength
    end

    component Panel()
      let name = gloss
      Box { paint = [Shader(name, {strength = 0.5, tint = #ff0000ff})] }
    end

Corrected: the name of the function is written in the call.

    fn gloss(input, p: {strength: float, tint: Vec4})
      p.tint * p.strength
    end

    component Panel()
      Box { paint = [Shader(gloss, {strength = 0.5, tint = #ff0000ff})] }
    end
",
    },
    CodeInfo {
        code: "E0345",
        title: "a Kachel function is not a shader",
        explain: "\
E0345: a Kachel function is not a shader

A shader written in Kachel is a top-level function named in `Shader(NAME, PARAMS)` (ADR 0083). It takes `(input)` or
`(input, p)` and returns a `Vec4`, premultiplied. Its input may read only `pos`, `size`, `scale`, `time` and `pointer`.
`content` is read by an effect only, so a paint that reads it is refused, at the call, with the function's line as a
label. `content` is the picture under the effect: `input.content(p)` samples it at a point, and a helper may be given
it. A function that does not have that shape is refused at the call too, and the label at the function says what
it takes or returns. A type variable of an enclosing generic function that is left in the shader is refused as well,
and the shader needs a type written in its parameter.

Wrong: `fade` takes three parameters.

    fn fade(input, p, q)
      vec4(1.0, 0.0, 0.0, 1.0)
    end

    component Panel()
      Box { paint = [Shader(fade, {})] }
    end

Corrected: a shader takes the input and the parameters, and returns a `Vec4`.

    fn fade(input, p)
      vec4(1.0, 0.0, 0.0, 1.0) * p.strength
    end

    component Panel()
      Box { paint = [Shader(fade, {strength = 0.5})] }
    end
",
    },
    CodeInfo {
        code: "E0346",
        title: "a Kachel shader uses what the GPU subset does not have",
        explain: "\
E0346: a Kachel shader uses what the GPU subset does not have

The function that a `Shader` call makes a paint is translated to WGSL, and the translation takes a part of the language
(ADR 0083, point 7): numbers, booleans, `Length`, `Color`, vectors, records, tuples, enums without a payload, `let`,
`var`, `if`, `match`, `while`, `for` over a `range`, functions, and all of `std/math`. A string, an array, a map, an enum
with a payload (`Option`, `Result`), a closure, a recursion, a loop without an end, `try`, `print`, a state and a service
cannot run there. The expression that uses one is named, and the shader is not drawn.

A function value is refused unless it is `content`, the picture of an effect: that is the one function value the
GPU has, and it is a name, not a value. So a named function or a lambda that is handed to a helper, an `if` between
function values, a helper that returns a function value, and a `var` that is assigned a function value are refused.

Wrong: a string is built in a shader.

    fn gloss(input, p)
      let label = \"gloss\"
      p.tint
    end

Corrected: the shader computes numbers and vectors only; a string belongs to the program outside the shader.

    fn gloss(input, p)
      p.tint
    end
",
    },
    CodeInfo {
        code: "E0340",
        title: "a shader file is not of the kind it is used as",
        explain: "\
E0340: a shader file is not of the kind it is used as

A file used by `Shader` in a paint has the function `paint`, and no `effect`; in an effect it has `effect`, and no
`paint`. Also refused: a binding (`@group`, `@binding`), an entry point (`@vertex`, `@fragment`, `@compute`), a name
Kachel uses (`Input`, `content`, any `kachel_*` name), and a `paint` whose signature is neither `fn paint(in: Input)`
nor `fn paint(in: Input, p: Params) -> vec4f`. The error names the function or the declaration in the `.wgsl` file.

Wrong: the file has only `effect`, and it is used as a paint.

    fn effect(in: Input, p: Params) -> vec4f { ... }

Corrected: a paint has the function `paint`.

    fn paint(in: Input, p: Params) -> vec4f { ... }
",
    },
    CodeInfo {
        code: "E0341",
        title: "a vector has no such component",
        explain: "\
E0341: `Vec2` has no component `z`

A vector has the components `x`, `y`, `z` and `w` of its size: `Vec2` has `x` and `y`, `Vec3` has `x`, `y` and `z`,
`Vec4` has all four. A swizzle takes 1 to 4 of them in any order and any repetition (`v.yx`, `v.xx`, `v.wzyx`); a
swizzle of one letter is a `float`, of two to four letters a vector. A letter the vector does not have, or another
letter, is this error. The note lists the components the vector has.

Wrong: `z` of a `Vec2`.

    let p = vec2(1.0, 2.0)
    print(show(p.z))

Corrected: a `Vec3` has `z`.

    let q = vec3(1.0, 2.0, 3.0)
    print(show(q.z))
",
    },
    CodeInfo {
        code: "E0342",
        title: "a vector maker is given the wrong number of components",
        explain: "\
E0342: `vec3` needs 3 components, found 2

A maker takes exactly as many components as its vector has. Each argument is a `float` or a vector, and its components
count: `vec3(1.0, 2.0, 3.0)`, `vec3(xy, 3.0)` and `vec3(1.0, yz)` are all three. `vec4` may also take one `Color`, which
gives four components (premultiplied). The message says how many components the call gives and how many it needs, and
the note lists the forms that are allowed.

Wrong: two components for a `Vec3`.

    let v = vec3(1.0, 2.0)

Corrected: give the third component, or make a `Vec2` instead.

    let v = vec3(1.0, 2.0, 0.0)
",
    },
    CodeInfo {
        code: "E0343",
        title: "a vector is used where it cannot be",
        explain: "\
E0343: a vector maker is only called, or a swizzle is not assigned

`vec2`, `vec3` and `vec4` make a vector when they are called: `vec2(1.0, 2.0)`. They have no value of their own, so
`let f = vec2` is this error: write the function you need, such as `fn(x, y) vec2(x, y) end`. Also refused: an
assignment to a swizzle of several letters (`p.xy = ...`). A single component is assigned (`p.x = 1.0`), in a `var`
or in a `state`, also deep (`p.pos.x = 1.0`).

Wrong: the maker as a value, and a swizzle assigned.

    let make = vec2
    p.xy = vec2(3.0, 4.0)

Corrected: a closure that calls the maker, and one component at a time.

    let make = fn(x: float, y: float) vec2(x, y) end
    p.x = 3.0
    p.y = 4.0
",
    },
    CodeInfo {
        code: "E0344",
        title: "the size of a vector is not known where a vector function is called",
        explain: "\
E0344: the size of the vector is not known here

Some functions of `std/math` have a form for each vector size: `length`, `normalize`, `distance` and `dot` take a `Vec2`,
a `Vec3` or a `Vec4`. The call takes the form of the vector among its arguments. Where no argument is known to be a
vector, the size is not known, and the call cannot be typed: write the type of the parameter, `v: Vec2`. These functions
have no number form either, so as a value they stand for nothing: write a function that takes the vector.

Wrong: the parameter `v` has no type, and `length` is used as a value.

    fn size(v)
      math.length(v)
    end
    let f = math.length

Corrected: the parameter has its type, and the value is a function that takes the vector.

    fn size(v: Vec2)
      math.length(v)
    end
    let f = fn(v: Vec2) math.length(v) end
",
    },
    CodeInfo {
        code: "E0310",
        title: "type does not support operator",
        explain: "\
E0310: T does not support OP

The arithmetic operators `+ - * / %` and unary `-` work on `int` and `float`, and on no other type.
The comparisons `< <= > >=` need `ord`, and `== !=` need `eq`; a record is not `ord`, so `{x = 1} < {x = 2}`
is this error too. The message names the type of the operand and the operator. For `string`, `+` does
not join strings: use `..` for that.

Wrong: `+` on two strings.

    pub fn main()
      print(\"a\" + \"b\")
    end

Corrected: `..` concatenates strings.

    pub fn main()
      print(\"a\" .. \"b\")
    end
",
    },
    CodeInfo {
        code: "E0311",
        title: "infinite type",
        explain: "\
E0311: cannot construct the infinite type a = T

A type variable cannot be bound to a type that contains it: a function cannot take itself as an
argument, because its type would have to contain itself. The message names the variable (a) and the
type it would have to be (T). The labels show where the variable got its type.

Wrong: `x` is called with itself as the argument, so its type would be fn(a) -> b with a = fn(a) -> b.

    fn self_apply(x)
      x(x)
    end

Corrected: give the function a type that does not contain itself, for example one that takes a
function of a known type.

    fn apply_to_one(f: fn(int) -> int)
      f(1)
    end
",
    },
    CodeInfo {
        code: "E0108",
        title: "no 1-tuples",
        explain: "\
E0108: there are no 1-tuples

A tuple has two or more items. A trailing comma after one value does not make a tuple: `(x)` groups
the value, and `(x,)` is an error. The fix removes the comma.

Wrong: the comma makes a tuple with one item, which does not exist.

    pub fn main()
      let t = (1,)
      print(t)
    end

Corrected: write the value itself, or give the tuple a second item.

    pub fn main()
      let t = (1, 2)
      print(t)
    end
",
    },
    CodeInfo {
        code: "E0109",
        title: "unknown unit suffix",
        explain: "\
E0109: unknown unit suffix

A number can be followed directly, with no space, by a unit: `px` for a `Length` (`8px`), `ms` and `s` for a
`Duration` (`200ms`, `2s`). Any other letters after a number are not a unit, and the literal is an error. The
message names the suffix and the number. The unit must follow the number with no space.

Wrong: `pt` is not a unit.

    pub fn main()
      print(12pt)
    end

Corrected: `px` is the unit of a length.

    pub fn main()
      print(12px)
    end
",
    },
    CodeInfo {
        code: "E0110",
        title: "duration literal not whole or out of range",
        explain: "\
E0110: duration literal is not a whole number of milliseconds, or is out of range

A `Duration` is a whole number of milliseconds, stored in an `i64`. `2s` is 2000 milliseconds and `1.5s` is
1500 milliseconds, so both are fine. A literal that is a fraction of a millisecond (`1.5ms`, `0.0005s`) has no
such value, and a literal too large for an `i64` of milliseconds is out of range.

Wrong: half a millisecond is not a whole number of milliseconds.

    pub fn main()
      print(0.5ms)
    end

Corrected: write a whole number of milliseconds, or a value in seconds with at most three decimals.

    pub fn main()
      print(500ms)
    end
",
    },
    CodeInfo {
        code: "E0111",
        title: "malformed color literal",
        explain: "\
E0111: malformed color literal

A color literal is `#` followed by six hex digits (`#rrggbb`, the alpha is then ff) or by eight hex digits
(`#rrggbbaa`). The digits may be upper or lower case. Any other number of digits, or any character that is not
a hex digit, gives this error.

Wrong: `#fff` has three digits, the short form is not part of the language.

    pub fn main()
      print(#fff)
    end

Corrected: write all six digits.

    pub fn main()
      print(#ffffff)
    end
",
    },
    CodeInfo {
        code: "E0112",
        title: "`for` in an element needs a key",
        explain: "\
E0112: `for` in an element needs a key

A `for` entry in an element builds one child for each item. Each item needs a key that tells it apart from the others,
so that the same item keeps its identity when the list changes (SPEC 10.1). Write `key <expr>` after the iterable,
before `do`.

Wrong: there is no key.

    component Bad({names = [\"a\", \"b\"]})
      Column {
        for n in names do
          Text { text = n },
        end,
      }
    end

Corrected: the name is different for each item, so it is the key.

    component Good({names = [\"a\", \"b\"]})
      Column {
        for n in names key n do
          Text { text = n },
        end,
      }
    end
",
    },
    CodeInfo {
        code: "E0113",
        title: "property inside `if`, `for` or `match` in an element",
        explain: "\
E0113: property inside `if`, `for` or `match` in an element

Inside `if`, `for` and `match`, the entries of an element are children only. A property (`name = value`) belongs to the
element itself, so it is set outside the control flow.

Wrong: `text` is set inside the `if`.

    component Bad({on = true})
      Row {
        if on then
          text = \"a\",
        end,
      }
    end

Corrected: put the whole element inside the branch.

    component Good({on = true})
      Row {
        if on then
          Text { text = \"a\" },
        end,
      }
    end
",
    },
    CodeInfo {
        code: "E0312",
        title: "record has no field",
        explain: "\
E0312: `{y: float} has no field `x``

A record has the fields it was built with. Reading `p.x` or updating `{p with x = v}` needs the field
`x`, and a record type without it cannot get it. The message names the record type. The labels show
where the record was built.

Wrong: the record is built with `y` only, so `p.x` has no field to read.

    pub fn main()
      let p = {y = 1.0}
      print(p.x)
    end

Corrected: build the record with the field.

    pub fn main()
      let p = {x = 1.0, y = 2.0}
      print(p.x)
    end
",
    },
    CodeInfo {
        code: "E0313",
        title: "duplicate field",
        explain: "\
E0313: duplicate field `x` in a record literal

A label appears at most once in a record literal, a record type, a record update or a record pattern.
The label of the first occurrence is shown.

Wrong: `x` is given twice.

    pub fn main()
      let p = {x = 1, x = 2}
      print(p)
    end

Corrected: give each field once.

    pub fn main()
      let p = {x = 2}
      print(p)
    end
",
    },
    CodeInfo {
        code: "E0314",
        title: "update changes a field type",
        explain: "\
E0314: update changes the type of `x` from float to string

A record update keeps the type of the record, so each updated field keeps its type. The new value must
have the type of the field it replaces. The labels show where the field got its type.

Wrong: `x` is a float, and the update gives it a string.

    pub fn main()
      let p = {x = 1.0, y = 2.0}
      let q = {p with x = \"s\"}
      print(q)
    end

Corrected: give the field a float.

    pub fn main()
      let p = {x = 1.0, y = 2.0}
      let q = {p with x = 2.0}
      print(q)
    end
",
    },
    CodeInfo {
        code: "E0206",
        title: "cannot assign to a captured variable",
        explain: "\
E0206: cannot assign to `count`: closures capture by value

A lambda gets a copy of each variable it uses, taken when the lambda is created. An assignment inside the
lambda would change only that copy, which the rest of the program never sees, so it is an error. A `var`
declared inside the lambda body can be assigned as usual. Return the new value instead, and let the caller
keep it.

Wrong: the closure counts, but the `count` of `main` never changes.

    pub fn main()
      var count = 0
      let next = fn()
        count += 1
        count
      end
      print(next())
    end

Corrected: the closure returns the new value, and the caller keeps it.

    pub fn main()
      var count = 0
      let next = fn(n: int): int
        n + 1
      end
      count = next(count)
      print(count)
    end
",
    },
    CodeInfo {
        code: "E0507",
        title: "float cannot be converted to int",
        explain: "\
E0507: cannot convert NaN to int, or float out of int range

`int(f)` truncates a float toward zero. It panics for NaN, and for values outside the range of an `int`
(from -9223372036854775808 up to, not including, 9223372036854775808). The panic stops the program with
exit code 101 and a stack trace.

Wrong: 1e19 is larger than any `int`.

    pub fn main()
      print(int(1e19))
    end

Corrected: check the range before converting.

    pub fn main()
      let x = 1e19
      if x < 9.0e18 then
        print(int(x))
      end
    end
",
    },
    CodeInfo {
        code: "E0508",
        title: "duplicate key in a `for` element",
        explain: "\
E0508: two items of a `for` in an element have the same key

The key of a `for` in an element tells its items apart, so each item must give a different key. When two items give
the same key, the element cannot be built: the component that contains it is replaced by an error node, and the panic
is reported with this code (ADR 0023).

Wrong: `n` is the same for both items.

    component Bad({names = [\"a\", \"a\"]})
      Column {
        for n in names key n do
          Text { text = n },
        end,
      }
    end

Corrected: give each item its own key, such as its id.
",
    },
    CodeInfo {
        code: "E0510",
        title: "state written while a binding or a derived value is computed",
        explain: "\
E0510: state `n` is written in a binding or derived value, computed at 4:3

A binding of an element prop, a `derived` value and a `for` key are computed when the tree is shown, and they must not
write a `state`: the write would change the value that is being read. The message gives where the write is. The
component whose tree needed the value is replaced by an error node, and the panic is reported with this code (ADR 0023,
ADR 0024).

The same holds for `std/fs` (ADR 0093): `fs.write` is an action and is refused there, and `fs.read` is refused because a
direct read in a binding or `derived` value would keep the text of the first run and not follow the file. Read the file
in `main`, in a handler or in the initial value of a `state`.

The same holds for the actions of `kachel/dbus` (ADR 0102): `call`, `on_signal`, `own`, `serve`, `set_property` and
`emit` are refused there. The sources `property`, `names` and `owns` may be read there.

The clock of actions is refused there too: `time.current` (ADR 0107) would go stale in a binding. A binding
that needs the time reads `time.now(interval)` instead.

Wrong: the `derived` value `d` writes `n` through `bump`.

    component Bad()
      state n = 0
      let bump = fn() n = n + 1 end
      derived d = bump()
      Text { text = \"{d}\" }
    end

Corrected: write the state from an event handler, such as the `on_click` of an element, which runs when the user acts.
",
    },
    CodeInfo {
        code: "E0512",
        title: "`proc.lines` with an empty command",
        explain: "\
E0512: `proc.lines` needs a command, but its argv is empty

`proc.lines(argv, opts, keep)` is a source of the stdout lines of a command that keeps running (SPEC 9.3). The argv is
an array of the program and its arguments, so an empty one has no program to start. The call panics when it is made.
The panic is reported like any other (exit code 101). `proc.run` and `proc.spawn` do not panic: they give `Err` with
`proc: empty command`. `niri.spawn` with an empty argv panics with this code too (its message names `niri.spawn`).

Wrong: the argv is empty.

    import \"std/proc\"

    pub fn main()
      print(proc.lines([], proc.defaults, 1))
    end

Corrected: the first element is the program.

    import \"std/proc\"

    pub fn main()
      print(proc.lines([\"echo\", \"hi\"], proc.defaults, 1))
    end
",
    },
    CodeInfo {
        code: "E0511",
        title: "`time.now` with an interval that is not positive",
        explain: "\
E0511: `time.now` needs a positive interval, found 0ms

`time.now(interval)` is a source of the current time that changes every `interval` (SPEC 9.1). An interval of zero or
less never changes, so the call panics when it is made. The panic is reported like any other (exit code 101).

Wrong: the interval is zero.

    pub fn main()
      print(time.format(time.now(0ms), \"%H\"))
    end

Corrected: use an interval of at least a millisecond.

    pub fn main()
      print(time.format(time.now(1s), \"%H\"))
    end
",
    },
    CodeInfo {
        code: "E0501",
        title: "integer overflow",
        explain: "\
E0501: integer overflow

An `int` is a signed 64-bit integer. `+`, `-`, `*` and unary `-` panic when the result does not fit.
So does `i64::MIN / -1`. The panic stops the program with exit code 101 and a stack trace.

Wrong: the largest `int` plus one does not fit.

    pub fn main()
      print(9223372036854775807 + 1)
    end

Corrected: keep the result in range.

    pub fn main()
      print(9223372036854775807 - 1)
    end
",
    },
    CodeInfo {
        code: "E0502",
        title: "division by zero",
        explain: "\
E0502: division by zero

`/` and `%` panic when the divisor is 0. The panic stops the program with exit code 101 and a stack
trace.

Wrong: `d` is 0 when the division runs.

    pub fn main()
      let d = 0
      print(10 / d)
    end

Corrected: check the divisor first.

    pub fn main()
      let d = 0
      if d != 0 then
        print(10 / d)
      end
    end
",
    },
    CodeInfo {
        code: "E0503",
        title: "index out of bounds",
        explain: "\
E0503: index out of bounds

An array index is 0-based: it must be at least 0 and below the length of the array. An index outside
that range panics, and the program stops with exit code 101 and a stack trace. The message gives the
index and the length. `std/array` functions `set`, `insert` and `remove` panic the same way.

Wrong: the array has 3 elements, so index 3 is out of bounds.

    pub fn main()
      let xs = [1, 2, 3]
      print(xs[3])
    end

Corrected: check the index against `len` first.

    pub fn main()
      let xs = [1, 2, 3]
      if 3 < len(xs) then
        print(xs[3])
      end
      print(xs[2])
    end
",
    },
    CodeInfo {
        code: "E0213",
        title: "ambiguous variant",
        explain: "\
E0213: ambiguous variant `Leaf`

Two enums of the package have a variant with this name, so a bare `Leaf` does not say which one is meant. Write
the enum in front of the variant. The labels show each candidate; each fix qualifies the name with one of them.

Wrong: `Leaf` is a variant of both `Tree` and `Shape`.

    enum Tree
      Leaf
      Node(Tree, Tree)
    end

    enum Shape
      Leaf
      Dot
    end

    pub fn main()
      print(Leaf)
    end

Corrected: write the enum with the variant.

    pub fn main()
      print(Tree.Leaf)
    end
",
    },
    CodeInfo {
        code: "E0214",
        title: "enum has no variant",
        explain: "\
E0214: enum `Option` has no variant `Foo`

A variant named with its enum (`Enum.Variant`) must be a variant of that enum. The variants of `Option` are
`Some` and `None`. Enums of an imported package are named as `pkg.Variant`, and the error for those is E0210.

Wrong: `Option` has no variant `Foo`.

    pub fn main()
      print(Option.Foo)
    end

Corrected: use one of its variants.

    pub fn main()
      print(Option.None)
    end
",
    },
    CodeInfo {
        code: "E0215",
        title: "unknown type name",
        explain: "\
E0215: unknown type name `Shape`

A type in an annotation is a built-in type (`int`, `float`, `bool`, `string`), a type parameter of the enum
being declared (lower-case, such as `a` in `enum Tree[a]`), or an enum of the package, of the prelude
(`Option`, `Result`) or of an imported package (`pkg.Name`). Another name is E0215.

Wrong: there is no enum `Shape`.

    fn size(s: Shape): int
      0
    end

Corrected: declare the enum, or fix the name.

    enum Shape
      Dot
    end

    fn size(s: Shape): int
      0
    end
",
    },
    CodeInfo {
        code: "E0216",
        title: "recursive type alias",
        explain: "\
E0216: recursive type alias

A type alias is a structural name for a type: it is expanded wherever it is used (SPEC 6.2). An alias that
needs itself, directly or through other aliases, would never finish expanding, so it is an error. Recursive
data is an enum: an enum can name itself in its payload (SPEC 6.4).

Wrong: `Chain` refers to itself.

    type Chain = {value: int, next: Chain}

Corrected: declare an enum, which may be recursive.

    enum Chain
      End
      Link(int, Chain)
    end
",
    },
    CodeInfo {
        code: "E0315",
        title: "wrong number of type arguments",
        explain: "\
E0315: wrong number of type arguments for `Option`: expected 1, found 2

An enum with type parameters takes exactly that many arguments in an annotation: `Option[int]` has one,
`Result[int, string]` has two.

Wrong: `Option` takes one type argument.

    fn first(o: Option[int, int]): int
      0
    end

Corrected: give one argument.

    fn first(o: Option[int]): int
      0
    end
",
    },
    CodeInfo {
        code: "E0316",
        title: "functions cannot be compared",
        explain: "\
E0316: functions cannot be compared

`==`, `!=`, `<`, `<=`, `>` and `>=` need their operands to be comparable, and a function type is not
(SPEC 6.5). The labels show the operator and where the function type came from. The same error comes
from a function value inside a record, tuple or enum that is compared.

Wrong: comparing two functions.

    fn inc(x: int): int
      x + 1
    end

    pub fn main()
      print(inc == inc)
    end

Corrected: compare the results of the functions.

    fn inc(x: int): int
      x + 1
    end

    pub fn main()
      print(inc(1) == inc(1))
    end
",
    },
    CodeInfo {
        code: "E0317",
        title: "cannot infer the type",
        explain: "\
E0317: cannot infer the type here: a where eq a

Every type in `pub fn main()` has to be known at its end (SPEC 6.5). A variable that still carries a
constraint, such as `eq` from `==`, and that no other use fixes, is ambiguous. In `None == None` the
payload of `None` is never given a type, so the comparison has no type to check. The message shows the
type and its constraints; the note asks for an annotation.

Wrong: nothing gives the payload of `None` a type.

    pub fn main()
      print(None == None)
    end

Corrected: an annotation gives the type.

    pub fn main()
      let none: Option[int] = None
      print(none == None)
    end

A state that starts with an empty list takes the same annotation: `state names: [string] = []`.
",
    },
    CodeInfo {
        code: "E0318",
        title: "annotation is too general",
        explain: "\
E0318: annotation is too general

A lower-case name in an annotation, such as `a` in `fn first(x: a): a`, stands for any type, and the body of
the function has to work for every such type. The body cannot use a value of that type as a particular type,
and it cannot take a row of fields that the annotation does not list. The label shows the annotation that
declares the name.

Wrong: the body returns an int, but the annotation says `a` can be any type.

    fn first(x: a): a
      1
    end

Corrected: return the value that the annotation promises.

    fn first(x: a): a
      x
    end
",
    },
    CodeInfo {
        code: "E0319",
        title: "missing constraint",
        explain: "\
E0319: missing constraint

A type variable of an annotation carries only the constraints that its `where` clause declares (SPEC 6.5).
The body needs a constraint that the clause does not declare: `<` needs `ord`, `+` needs `num`, `==` needs
`eq`. The fix adds the constraint to the `where` clause.

Wrong: `a` is compared with `>` but the signature declares no constraint.

    fn max2(a: a, b: a): a
      if a > b then a else b end
    end

Corrected: declare the constraint.

    fn max2(a: a, b: a): a where ord a
      if a > b then a else b end
    end
",
    },
    CodeInfo {
        code: "E0401",
        title: "match is not exhaustive",
        explain: "\
E0401: match is not exhaustive: missing `Rect(_, _)`

Every value of the matched type must be matched by an arm without a guard. The message gives one value that no arm
matches; `_` stands for any part of it. If several values are missing, a note lists up to three. A type with
infinitely many values, such as `int` or `string`, needs an arm with `_` or a name, and its example is `_`.

Wrong: `Rect` is not matched.

    enum Shape
      Circle(float)
      Rect(float, float)
    end

    fn area(s: Shape): float
      match s
        Circle(r) => r
      end
    end

Corrected: add an arm for the missing variant.

    fn area(s: Shape): float
      match s
        Circle(r) => r
        Rect(w, h) => w * h
      end
    end
",
    },
    CodeInfo {
        code: "E0402",
        title: "refutable pattern in let",
        explain: "\
E0402: refutable pattern in `let`: `None` is not matched

A `let` binds a pattern that must match every value. A variant pattern of an enum with more variants, or a
literal, can fail to match, so it needs `match`, which says what happens in each case. The example is a value
the pattern does not match.

Wrong: `Some(x)` does not match `None`.

    pub fn main()
      let o = Some(1)
      let Some(x) = o
      print(x)
    end

Corrected: match on the value.

    pub fn main()
      let o = Some(1)
      match o
        Some(x) => print(x)
        None => print(0)
      end
    end
",
    },
    CodeInfo {
        code: "E0403",
        title: "wrong number of payload patterns",
        explain: "\
E0403: variant `Circle` has 1 field, the pattern has 2

A variant pattern gives one sub-pattern for each payload field of the variant, in order. `Circle(float)` has one
field, so `Circle(r)` is the pattern; `Circle(r, extra)` does not match the declaration.

Wrong: `Circle` has one field.

    enum Shape
      Circle(float)
    end

    fn area(s: Shape): float
      match s
        Circle(r, extra) => r
      end
    end

Corrected: give one sub-pattern.

    fn area(s: Shape): float
      match s
        Circle(r) => r
      end
    end
",
    },
    CodeInfo {
        code: "E0404",
        title: "float literal in a pattern",
        explain: "\
E0404: float literals cannot be patterns

Floats are compared with IEEE rules (`NaN` is not equal to itself), so a float literal is not a pattern. Match a
float with a name and compare it in a guard, or with a comparison.

Wrong: `1.0` is a float literal used as a pattern.

    fn label(x: float): string
      match x
        1.0 => \"one\"
        _ => \"other\"
      end
    end

Corrected: compare in a guard.

    fn label(x: float): string
      match x
        v if v == 1.0 => \"one\"
        _ => \"other\"
      end
    end
",
    },
    CodeInfo {
        code: "W0001",
        title: "unreachable match arm",
        explain: "\
W0001: unreachable match arm

An arm can never match, because the arms before it (those without a guard) already match every value it could
match. A warning: the program is still valid, and `kachel check` still exits with 0. Remove the arm or move it up.

Wrong: `_` matches everything, so the arm `1` is never reached.

    fn f(n: int): int
      match n
        _ => 0
        1 => 1
      end
    end

Corrected: put the specific arm first.

    fn f(n: int): int
      match n
        1 => 1
        _ => 0
      end
    end
",
    },
    CodeInfo {
        code: "E0320",
        title: "not iterable",
        explain: "\
E0320: not iterable

A `for` loop iterates an array, a range (`Range`) or a map (`Map[k, v]`). A map binds each `(key, value)`
pair in insertion order. Any other type cannot be iterated. A parameter or a value whose type is not
known yet is taken to be an array.

Wrong: an int is not a collection.

    pub fn main()
      for x in 3 do
        print(x)
      end
    end

Corrected: loop over a range.

    pub fn main()
      for x in range(0, 3) do
        print(x)
      end
    end
",
    },
    CodeInfo {
        code: "E0321",
        title: "not an array",
        explain: "\
E0321: only an array can be indexed

`xs[i]` takes an element of an array (SPEC 4). The index is an int, counted from 0. A map has no index
syntax: use `std/map` (`get`, `insert`, ...).

Wrong: `n` is an int, not an array.

    pub fn main()
      let n = 5
      print(n[0])
    end

Corrected: index an array.

    pub fn main()
      let xs = [5]
      print(xs[0])
    end
",
    },
    CodeInfo {
        code: "E0504",
        title: "assertion failed",
        explain: "\
E0504: assertion failed

`assert(cond)` checks a condition at run time. When the condition is false, the program stops with exit code
101 and a stack trace. The message repeats the source text of the condition, so the failing check can be found
from the output alone. A test (`test \"name\" ... end`) that fails in this way is reported as failed.

Wrong: the condition is false, so the program stops.

    pub fn main()
      let xs = [1, 2]
      assert(len(xs) == 3)
    end

Corrected: check the condition that the program really needs.

    pub fn main()
      let xs = [1, 2]
      assert(len(xs) == 2)
    end
",
    },
    CodeInfo {
        code: "E0505",
        title: "panic",
        explain: "\
E0505: panic with a message

`panic(msg)` stops the program at once with exit code 101, a stack trace and the message `msg`. It has every
type, because it never returns. Use it for a state that the program cannot continue from; for an expected
failure, return an `Option` or a `Result` instead.

Wrong: a missing item is reported by `panic`, so the caller cannot recover.

    fn pick(i: int): string
      if i < 2 then \"ok\" else panic(\"no such item\") end
    end

Corrected: return a `Result`, and let the caller decide.

    fn pick(i: int): Result[string, string]
      if i < 2 then Ok(\"ok\") else Err(\"no such item\") end
    end
",
    },
    CodeInfo {
        code: "E0506",
        title: "stack overflow",
        explain: "\
E0506: stack overflow (depth 20000)

Every call adds a frame to the stack, and a program may have at most 20 000 frames at once. A call beyond that
limit stops the program with exit code 101 instead of crashing the process. The stack in the panic keeps the
20 innermost frames and the outermost one (`main`); one frame between them says how many were left out. A
recursion that stops before the limit runs as usual, so depth 10 000 is fine. Make the recursion shallower with
a loop, or make the base case reachable.

Wrong: `down` never stops calling itself.

    fn down(n: int): int
      1 + down(n + 1)
    end

Corrected: a loop does not add a frame for each step.

    pub fn main()
      var n = 0
      while n < 10000 do
        n += 1
      end
      print(n)
    end
",
    },
    CodeInfo {
        code: "E0322",
        title: "try needs a function that returns Option or Result",
        explain: "\
E0322: try needs a function that returns Option or Result

`try e` takes the value out of an `Option` or a `Result`. If the value is `None` or `Err(x)`, the enclosing
function returns that value at once (SPEC 7). So `try` needs a function (a named function or a lambda) whose
return type is an `Option` when `e` is an `Option`, or a `Result` with the same error type when `e` is a
`Result`. A top-level `let` and a `test` block are not functions and cannot use `try`.

Wrong: `plain` returns an `int`, so there is no `None` or `Err` to return.

    fn half(n: int): Option[int]
      if n % 2 == 0 then Some(n / 2) else None end
    end

    fn plain(n: int): int
      let h = try half(n)
      h
    end

Corrected: the function returns an `Option`.

    fn quarter(n: int): Option[int]
      let h = try half(n)
      Some(h)
    end
",
    },
    CodeInfo {
        code: "E0323",
        title: "the type decoded by json.decode must be known",
        explain: "\
E0323: the type decoded by json.decode must be known here; annotate it

`json.decode(s)` builds a value of the type the call expects, so the checker needs that type at the call (ADR 0020).
The type must be known where the call is checked. It can be a type that is written, or a type variable of the enclosing
function that is in the function's own type, for example in its result: then each use of the function must give that
variable a type (ADR 0124). A variable that is in no type of the function is fixed nowhere, and the call is an error.
The same error is given where a use of such a function does not fix its variable.

Wrong: the variable of the call is in no type of the function, so nothing fixes it.

    fn check(s: string): int
      let r = json.decode(s)
      match r
        Ok(_) => 1
        Err(_) => 0
      end
    end

Corrected: the call gets a type from its annotation.

    fn check(s: string): int
      let r: Result[int, string] = json.decode(s)
      match r
        Ok(_) => 1
        Err(_) => 0
      end
    end

Wrong: `parse` decodes into the variable of its result, and `main` does not fix it.

    fn parse(s: string)
      json.decode(s)
    end

    pub fn main()
      print(parse(\"1\"))
    end

Corrected: the use gives the type, with an annotation.

    pub fn main()
      let r: Result[int, string] = parse(\"1\")
      print(r)
    end
",
    },
    CodeInfo {
        code: "E0324",
        title: "json.decode must be called",
        explain: "\
E0324: json.decode must be called

`json.decode` is not a function value. Its call is lowered with the type the call expects (ADR 0020), so the name
must stand in a call: `json.decode(s)`. A reference to it as a value has no type to decode into.

Wrong: `json.decode` is passed on without a call.

    pub fn main()
      let f = json.decode
      print(f)
    end

Corrected: call it where the type is known.

    pub fn main()
      let r: Result[int, string] = json.decode(\"1\")
      print(r)
    end
",
    },
    CodeInfo {
        code: "E0349",
        title: "a function offered by calls.offer has a type that a call cannot carry",
        explain: "\
E0349: a function offered by calls.offer has a type that a call cannot carry

`calls.offer` offers a function to other programs, which send their arguments as text and read the answer as text (ADR
0111). So each parameter must be `string`, `int`, `float` or `bool`, and the result `()`, one of those four, or
`Result[r, string]` with such an `r`. The type of the function must also be known at the call without an annotation
of its own.

Wrong: a parameter is a list, which a call cannot carry.

    import \"kachel/calls\"

    pub fn main()
      calls.offer(\"kachel\", \"list\", fn(xs: [int]) print(xs) end)
    end

Corrected: take the values one by one.

    import \"kachel/calls\"

    pub fn main()
      calls.offer(\"kachel\", \"add\", fn(a: int, b: int) print(a + b) end)
    end
",
    },
    CodeInfo {
        code: "E0350",
        title: "calls.offer is used as a value",
        explain: "\
E0350: calls.offer is used as a value

`calls.offer` is not a function value. Its call is checked with the type of the function it is given (ADR 0111), so
the name must stand in a call: `calls.offer(target, name, f)`. A reference to it as a value has no type of its own.

Wrong: `calls.offer` is passed on without a call.

    import \"kachel/calls\"

    pub fn main()
      let f = calls.offer
      print(f)
    end

Corrected: call it where the function is known.

    import \"kachel/calls\"

    pub fn main()
      calls.offer(\"kachel\", \"ping\", fn() print(\"pong\") end)
    end
",
    },
    CodeInfo {
        code: "E0516",
        title: "calls.offer offers a name that is already offered",
        explain: "\
E0516: calls.offer offers a name that is already offered

A run offers each function once: a target and a name identify an offer (ADR 0111). The second `calls.offer` with the same
target and name panics where it is called, and the offer of the first one stays.

Wrong: `\"ping\"` is offered at `\"kachel\"` twice.

    import \"kachel/calls\"

    pub fn main()
      calls.offer(\"kachel\", \"ping\", fn() print(\"pong\") end)
      calls.offer(\"kachel\", \"ping\", fn() print(\"again\") end)
    end

Corrected: give the second function a name of its own.

    import \"kachel/calls\"

    pub fn main()
      calls.offer(\"kachel\", \"ping\", fn() print(\"pong\") end)
      calls.offer(\"kachel\", \"pong\", fn() print(\"again\") end)
    end
",
    },
    CodeInfo {
        code: "E0517",
        title: "calls.offer has a target or a name that is not a name",
        explain: "\
E0517: calls.offer has a target or a name that is not a name

The target and the name of an offer are words that other programs type in a shell: they must not be empty, must not
contain white space and must not start with `-`, which a command line reads as an option (ADR 0111). The call panics
where it is called.

Wrong: the name has a space in it.

    import \"kachel/calls\"

    pub fn main()
      calls.offer(\"kachel\", \"say hello\", fn() print(\"hello\") end)
    end

Corrected: write the name as one word.

    import \"kachel/calls\"

    pub fn main()
      calls.offer(\"kachel\", \"say-hello\", fn() print(\"hello\") end)
    end
",
    },
    CodeInfo {
        code: "E0046",
        title: "no such target or function of calls",
        explain: "\
E0046: no such target or function of calls

The inspector's `call` names a target and a function that the run offers with `calls.offer` (ADR 0111). The message
lists what exists: the targets when the target is unknown, the functions of the target when only the name is. `inspect
call.list` shows every offer.

Wrong: the target `kachel` offers `ping`, and the call asks for `pong`.

    kachel inspect call target=kachel name=pong

Corrected: call a function that is listed.

    kachel inspect call target=kachel name=ping
",
    },
    CodeInfo {
        code: "E0047",
        title: "call has the wrong number or type of arguments",
        explain: "\
E0047: call has the wrong number or type of arguments

The arguments of `call` are the parameters of the offered function, in order (ADR 0111). Each is a string as typed in a
shell, read as the parameter's type (`int`: an optional sign and digits, `float`: also a fraction and an exponent, but
no `inf` or `nan`, `bool`: `true` or `false`), or a JSON value of that type. The message names the argument, its type, the
value given and the signature of the function.

Wrong: `add` takes two ints, and the call gives one argument and a word.

    kachel inspect call target=kachel name=add args=[\"two\"]

Corrected: give each argument of its type.

    kachel inspect call target=kachel name=add args=[\"2\",\"3\"]
",
    },
    CodeInfo {
        code: "E0048",
        title: "a call of calls answered an error",
        explain: "\
E0048: a call of calls answered an error

The offered function returns `Result[r, string]` and answered `Err(text)` (ADR 0111). The text of the `Err` is the
message of the error; the function did not panic. The shell goes on.

Wrong: the function answers `Err` for a negative number.

    import \"kachel/calls\"

    pub fn main()
      calls.offer(\"kachel\", \"root\", fn(n: int) if n >= 0 then Ok(n) else Err(\"negative\") end end)
    end

Here `kachel inspect call target=kachel name=root args=[\"-1\"]` fails with E0048 and the text `negative`.

Corrected: give the function an argument that it answers with `Ok`.

    kachel inspect call target=kachel name=root args=[\"4\"]
",
    },
    CodeInfo {
        code: "E0513",
        title: "the file of a fake service is not valid",
        explain: "\
E0513: the file of a fake service is not valid

`--fake niri=FILE` runs the niri service from a JSON file (ADR 0027): `outputs` (by name), `workspaces`, `windows`, and
`events`, a list of `{\"after_ms\": N, \"event\": ...}`. The shapes are niri's own IPC types. A file that cannot be read,
is not JSON, or has a field that is not one of these gives this error, with the place of the first problem. The files of
`--fake dbus=FILE` (`kachel doc guide dbus`), `--fake audio=FILE` (`kachel doc guide audio`), `--fake brightness=FILE` (`kachel doc guide brightness`) `--fake clipboard=FILE` (`kachel doc guide clipboard`) and `--fake lock=FILE` (`kachel doc guide lock`) are checked the same way.

Wrong: the field is called `workspace`, not `workspaces`.

    {\"workspace\": []}

Corrected:

    {\"workspaces\": []}
",
    },
    CodeInfo {
        code: "W0002",
        title: "a service has no backend",
        explain: "\
W0002: the service `niri` has no backend

A built-in service runs against its real backend, or against its fake when one is given (`--fake niri=FILE`). The real
niri backend reads `$NIRI_SOCKET`; when that variable is not set (the program does not run in a niri session), there is no
backend: the sources are empty lists and `None`, and the actions do nothing. Nothing is retried. The warning is printed
once, on the first read or action. The program still runs, and the exit code is not changed.

Wrong: the program reads `niri.workspaces` outside a niri session.

    kachel run main.kl

Corrected: run it in a niri session, or give the fake of the service.

    kachel run --fake niri=workspaces.json main.kl
",
    },
    CodeInfo {
        code: "W0003",
        title: "the fake niri ignores an event",
        explain: "\
W0003: the fake niri ignores an event it cannot apply

The scripted events of `--fake niri=FILE` are applied to the fake state as niri would apply them. An event that names a
workspace or a window the fake does not hold (its id is not in the file) is ignored, and so is an event the fake does not
model (keyboard layouts, screencasts). The warning names the event. The run goes on, and the exit code is not changed.

Wrong: the event switches to workspace 99, which the file does not list.

    {\"after_ms\": 500, \"event\": {\"WorkspaceActivated\": {\"id\": 99, \"focused\": true}}}

Corrected: name a workspace of the file.

    {\"after_ms\": 500, \"event\": {\"WorkspaceActivated\": {\"id\": 2, \"focused\": true}}}
",
    },
    CodeInfo {
        code: "W0004",
        title: "niri cannot be reached",
        explain: "\
W0004: niri cannot be reached, or its connection ends

The socket backend of `kachel/niri` reads `$NIRI_SOCKET`. When the socket cannot be connected, the event stream does not
start, or the connection ends, the warning names the cause and the socket, once for each outage. The service keeps the
state it had, and the connection is retried after 1s, doubling up to 30s; the first connection that works ends the
outage. The warning is also printed when the outputs cannot be read. The run goes on, and the exit code is not changed.

Wrong: `NIRI_SOCKET` names a socket that no compositor listens on.

    NIRI_SOCKET=/run/user/1000/niri.missing.sock kachel run main.kl

Corrected: start the program in a niri session, where `NIRI_SOCKET` names the socket of the running niri.
",
    },
    CodeInfo {
        code: "W0005",
        title: "niri did not take an action",
        explain: "\
W0005: niri did not take an action

An action of `kachel/niri` (`focus_workspace`, `focus_window`) is sent to niri on a connection of its own. When niri
refuses it (for example, the id names no workspace) or the connection fails, the warning names niri's message. An id below
zero is not sent: the warning says `invalid id N`. The run goes on, and the action is not retried.

Wrong: the program focuses workspace 99 when niri has no such workspace.

    niri.focus_workspace(99)

Corrected: focus an id that niri reports in `niri.workspaces`.
",
    },
    CodeInfo {
        code: "W0006",
        title: "niri sent a line the service does not use",
        explain: "\
W0006: niri sent a line the service does not use

The event stream of niri is read as JSON, one event per line. A line that is not an event of niri-ipc, or an event the
service cannot apply (it names a workspace or window it does not hold, or a keyboard layout or cast), is skipped with this
warning, and the state is kept. The run goes on, and the exit code is not changed. It usually means that niri and its
`niri-ipc` crate have different versions. The warning is printed as `warning[W0006]: niri sent ...`, then the event or the line.

Wrong: niri sends an event that names a window the service has not seen (the stream was cut before it).

Corrected: nothing to do; the state of the next event that names known ids is applied as usual.
",
    },
    CodeInfo {
        code: "W0007",
        title: "a surface names an output that does not exist",
        explain: "\
W0007: a surface names an output that does not exist

`shell.bar` and `shell.background` open a surface on the output they name, and the output must be one that niri lists
(`niri.outputs`). When the name is not listed, the warning names the output and the outputs that are known, and nothing is
opened. The run goes on, and the exit code is not changed. Outputs come from niri, so a name that is right on one machine
can be wrong on another; `shell.each_output` gives every output that exists.

Wrong: the bar names a monitor that the fake niri file does not list.

    shell.bar({output = \"DP-9\", anchor = Top, height = 30px}, Bar {})

Corrected: name an output of `niri.outputs`, or let `shell.each_output` choose them.

    shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
",
    },
    CodeInfo {
        code: "W0011",
        title: "the JIT does not compile a construct; the run uses the interpreter",
        explain: "\
W0011: the JIT does not compile a construct; the run uses the interpreter

The JIT is the default backend (ADR 0059). A run without a `--backend` flag (`kachel run`, `kachel test`, `kachel render`,
and a shell run with `--headless`) that the JIT refuses, because the program has a construct it does not compile yet
(the E0017 that `--backend=jit` shows), goes on with the interpreter, which supports every construct. The warning names the
construct and its location, and the output of the run is the interpreter's. The exit code is not changed. A shell that is
reloaded goes back to the JIT once the reloaded program no longer has the construct. With `--backend=jit` the refusal stays
E0017, and `--backend=both` refuses too.

Wrong: a let-polymorphic lambda that another lambda captures, which the JIT does not compile yet.

    let pair_id = fn(x) x end
    let twice = fn() pair_id(1) end
    print(twice())

Corrected: nothing is wrong with the program, and the run is the same on both backends. To see the refusal as an error,
run it with the JIT alone: `kachel run --backend=jit main.kl`.
",
    },
    CodeInfo {
        code: "W0010",
        title: "a directory cannot be watched",
        explain: "\
W0010: a directory cannot be watched

Hot reload watches the `.kl` files of the project directory and its subdirectories (ADR 0034). When inotify cannot watch a
directory (it cannot be read, or the user's watch limit is reached), the warning names the directory and the cause, once
for each directory. The run goes on, but a change in that directory is not seen, so it needs a restart. The exit code is
not changed. The project root of a shell run is watched the same way: when the root cannot be watched, the warning names
it, and a change to the program is not seen until the shell is restarted. The sources `fs.watch` and `fs.list` (ADR 0093)
give the warning for a directory that they follow: they keep the value they have.

`kachel/apps` (ADR 0112) gives W0010 too. When its thread cannot start, no program is read and the list stays empty. When the
directories of the programs cannot be watched, the warning names the cause; the list is read once and then stays as it was
read, so a new program needs a restart.

The zone of the system (`/etc/localtime`, ADR 0025) is watched the same way: when its directory cannot be watched, the warning
names it. `std/fs` warns with the same code when it cannot watch a file it follows (`fs.watch`).

Wrong: a subdirectory of the project cannot be read by the user who runs `kachel run`.

    chmod 000 src/old

Corrected: make the directory readable, or move it out of the project.
",
    },
    CodeInfo {
        code: "W0014",
        title: "the backend cannot open a surface",
        explain: "\
W0014: the backend cannot open a surface

A `Popup` (#118), a `Panel` (#120) and a `Window` (ADR 0099) are shown as surfaces of their own. The backend that presents the shell may refuse
to open one: the Wayland backend refuses a popup or a window only when the compositor has no `xdg_wm_base` (#119; panels are
layer surfaces there). The warning names the kind (`popup`, `panel` or `window`), its node and the reason, once for each one
that the backend refuses while its node is in the tree. The element of `shell.window` has no surface and no output, so a `Popup`
in it is refused outside a `Window`, and a `Panel` everywhere. A refused one is skipped, and its parent is not affected: the run goes on, and
the exit code is not changed. A refused popup, panel or window is not a refused bar (E0016).

Wrong: a `Popup` in a shell that runs on a backend without popup surfaces.

    shell.bar({output = \"DP-1\", anchor = Top, height = 30px}, Bar {})

Corrected: on a backend that cannot show popups, use the headless backend, or keep the content in the bar.

Wrong: a panel in `shell.window`, which has no output to place it on.

    shell.window(Panel { position = TopRight, Text { text = \"hi\" } })

Corrected: a panel in the bar of an output, or a window.

    shell.window(Window { on_close = fn() end, Text { text = \"hi\" } })
",
    },
    CodeInfo {
        code: "W0015",
        title: "duplicate element id",
        explain: "\
W0015: duplicate element id `ID`

The `id` prop (#121) names an element for the inspector: `find id=ID` and an agent's `click` address the node by it, so
an id must be unique in its surface. A built-in element with the same literal id as another one in its component body is
reported by `check`, with both places. At runtime a surface whose tree has two nodes with one id is reported once per run
on stderr, and `tree` shows it in the surface's `warnings` (the code, the id and the paths of the nodes). The run goes on,
and the exit code does not change. An element that is leaving (its exit runs, `exiting`) and its subtree do not count, so an
id can pass from one element to the next. The ids of a `for` that depend on the item are unique: `ws-{idx}` is one id per item.

Wrong: two texts with the same id.

    Text { text = \"ok\", id = \"ok\" }
    Text { text = \"cancel\", id = \"ok\" }

Corrected: give each one its own id.

    Text { text = \"ok\", id = \"ok\" }
    Text { text = \"cancel\", id = \"cancel\" }
",
    },
    CodeInfo {
        code: "E0034",
        title: "the tree changed since the revision",
        explain: "\
E0034: the tree changed since revision N

`tree` and `find` report a `revision` (#121): it changes when the structure of the tree changes (an element appears or
leaves, a `for` is reordered, a surface opens or closes, a reload installs new code), so that a node path may name another
node. Text, style, prop values and sizes do not change it: a clock that ticks keeps it. An action that names the revision
it was decided on (`click`, `pointer` or `key` with
`revision=N`) is refused when the revision is not the current one: the action is not performed, and the error's data
carries the current `revision`. Without `revision` the action runs as before.

Call `tree` or `find` again, look at the node you want, and retry the action with the new revision.

Wrong: a click on a node read before an element was added or removed, with the old revision.

    inspect click surface=bar-DP-1 node=0/0/2 revision=3

Corrected: read the tree again and use its revision.

    inspect --json find id=ok
    inspect click surface=bar-DP-1 node=0/0/2 revision=4
",
    },
    CodeInfo {
        code: "E0035",
        title: "the shell did not become idle within the timeout",
        explain: "\
E0035: the shell did not become idle within N ms

`wait` answers once the shell is idle: no surface's motion runs, and no timer of the program is due within a frame (#122).
A timer that repeats every few milliseconds, or an animation that never ends, keeps the shell busy. The inspector gives up
after `timeout` (5000 ms by default) and reports E0035; the shell is not changed.

Wrong: a `time.every` that ticks every 10 ms, so that the shell is never idle, and a `wait` with the default timeout.

    inspect wait

Corrected: stop the loop, or wait for a fixed time instead with `clock.advance by=N`, and raise the timeout only when the
animation really is long.

    inspect wait timeout=10000
",
    },
    CodeInfo {
        code: "E0036",
        title: "`record` needs a fake clock",
        explain: "\
E0036: `record` needs a fake clock: run with `--fake time=FILE`

`record` (ADR 0085) takes the frames of an animation from the fake clock: the clock moves only when the inspector moves it,
so the same action gives the same film strip on every run. On a real clock the shell moves on by itself, and the frames
would differ from one run to the next. The action is not performed: nothing changes, and the error comes before it.

Wrong: a shell started without a fake clock, and `record` on it.

    inspect record do=click surface=bar-DP-1 node=0/0/2 --out strip.png

Corrected: start the shell with a fake clock, and record on that.

    kachel run --headless --inspect-socket PATH --fake time=clock.json main.kl
    inspect record do=click surface=bar-HEADLESS-1 node=0/0/2 --out strip.png
",
    },
    CodeInfo {
        code: "E0037",
        title: "no rename in a project with errors",
        explain: "\
E0037: cannot rename in a project with errors

A rename (`kachel query rename`, or the editor) finds the uses of a name in the checked project. Where the project has an
error, a use can be missing from it, so nothing is renamed. The message names the first error.

Wrong: `total` has a type error, and `width` is to be renamed.

    let width = 3
    let total: string = width

Corrected: fix the errors that `kachel check` reports, then rename.

    let width = 3
    let total: int = width
",
    },
    CodeInfo {
        code: "E0038",
        title: "this name cannot be renamed",
        explain: "\
E0038: cannot rename the record field `a`: a record type has no single definition

A rename needs one definition in the project. Functions, constants, components, types, variants, parameters, local names,
import aliases and the props of components have one. These have none, and the message says which it is:

- a record field: a function can take any record that has the field, so no list of its uses is complete;
- a prop of a component whose props have a named type: it is a field of that type;
- a name of a standard package, a built-in function or element, and a property of a built-in element;
- `pub fn main()`, which `kachel run` starts by its name.

Wrong: a rename of the field `size`.

    fn area(box: {size: int}): int
      box.size * box.size
    end

Corrected: change a field by hand. `kachel check` reports each use that no longer fits.

    fn area(box: {side: int}): int
      box.side * box.side
    end
",
    },
    CodeInfo {
        code: "E0039",
        title: "not a valid name",
        explain: "\
E0039: `my-name` is not a valid name

The new name of a rename must be one identifier: ASCII letters, digits and `_`, not starting with a digit, and not a keyword
such as `end` or `match`. A lone `_` is the pattern that binds nothing.

Wrong: a name with a hyphen.

    kachel query rename main.kl:3:5 my-name

Corrected:

    kachel query rename main.kl:3:5 my_name
",
    },
    CodeInfo {
        code: "E0040",
        title: "the new name clashes",
        explain: "\
E0040: cannot rename `a` to `b`: the result would have an error

A rename checks the project with the new name before it gives any edit. The message names the first error of the result, most
often a second item of the same name (E0202). No file is changed.

Wrong: rename `a` to `b`, which the package already defines.

    let a = 1
    let b = 2

Corrected: take a name that is free, or rename the other one first.

    let first = 1
    let b = 2
",
    },
    CodeInfo {
        code: "E0041",
        title: "a rename would change what a name means",
        explain: "\
E0041: cannot rename `a` to `b`: a name at main.kl:4 would mean something else

The project would still have no error with the new name, but a name would refer to another definition: a parameter or a local
name in between hides the renamed one, or the renamed one hides another. The message names the first such place.

Wrong: rename the constant `a` to `b`. In `f`, `b` is the parameter.

    let a = 1

    fn f(b: int): int
      a + b
    end

Corrected: take a name that is not used in between.

    let base = 1

    fn f(b: int): int
      base + b
    end
",
    },
    CodeInfo {
        code: "E0042",
        title: "the compositor decides the size of a window",
        explain: "\
E0042: the compositor decides the size of a window: `resize` needs `--headless`

The inspector method `window` with `action=resize` gives a `Window` another size, as a compositor does (ADR 0099). A shell on
a display has a compositor, which alone decides the size, so the request is refused and the window is not changed.
`action=close` works in both.

Wrong: resize a window of a shell that runs on the display.

    kachel inspect window surface=window-1 action=resize width=400 height=300

Corrected: resize it in the compositor, or run the shell headless.

    kachel run --headless --inspect-socket s.sock shell.kl
    kachel inspect --socket s.sock window surface=window-1 action=resize width=400 height=300
",
    },
    CodeInfo {
        code: "E0050",
        title: "the picture shows content of the clipboard",
        explain: "\
E0050: `SURFACE` shows content of the clipboard

A picture (`screenshot`, and `record` with pictures) is not made while the surface shows content of the real clipboard: a text
of the scene that is part of an entry of `kachel/clipboard` or contains one, or an image that is a preview of an entry (ADR 0115,
point 8). The inspector hides that content from every answer; a picture would show it. Once no entry shows on the surface, or
the history is cleared, the picture is made again. Headless, the clipboard is the run's own and every picture is made.

Wrong: take a screenshot while the list shows a copy of the user's.

    kachel inspect --socket s.sock screenshot surface=window-1

Corrected: clear the history (`clipboard.clear`), then take the screenshot.
",
    },
    CodeInfo {
        code: "E0043",
        title: "the clipboard belongs to the user on a display",
        explain: "\
E0043: the clipboard belongs to the user on a display: `clipboard` needs `--headless`

The inspector methods `clipboard.get` and `clipboard.set` read and set the clipboard of the run (ADR 0101). A
shell on a display shares its clipboard with the user's session, so both are refused and nothing is read or changed.
Headless, the clipboard is a value of the run: empty at its start, and kept across a reload.

Wrong: read the clipboard of a shell that runs on the display.

    kachel inspect --socket s.sock clipboard.get

Corrected: run the shell headless.

    kachel run --headless --inspect-socket s.sock shell.kl
",
    },
    CodeInfo {
        code: "E0044",
        title: "the description of a D-Bus interface is not well formed",
        explain: "\
E0044: the description of a D-Bus interface is not well formed

`kachel dbus` reads the XML description of one interface, from a file or from a service. The XML must be well formed,
its root must be `node` (or a single `interface`), and every interface and member needs its name: a name D-Bus does
not allow (a letter or `_`, then letters, digits and `_`, with dots between the parts of an interface name) is
refused, and so is a type that is not a valid signature. The message gives the place in the XML (line and column) and
names the member or the type. The standard `org.freedesktop.DBus.*` interfaces are read like the others; a DTD is
allowed, and nothing is fetched.

Wrong: a method named `Bad-Name`, which D-Bus does not allow.

    <node><interface name=\"org.example.A\"><method name=\"Bad-Name\"/></interface></node>

Corrected: the name uses letters, digits and `_` only.

    <node><interface name=\"org.example.A\"><method name=\"BadName\"/></interface></node>
",
    },
    CodeInfo {
        code: "E0045",
        title: "no description from the service",
        explain: "\
E0045: no description from the service

`kachel dbus --service NAME --path PATH` asks the service NAME on the session bus (or on the system bus with
`--system`) for its introspection data, with `org.freedesktop.DBus.Introspectable.Introspect`. The command fails with
this code when the bus cannot be reached, the service is not on the bus, the object does not exist, the service does
not answer within 10 seconds, or it has no introspection data. The message names the D-Bus error of the answer and its
message. The command starts a service that is activated by the bus, because it was asked to read it.

Wrong: the service `org.example.Missing` is not running.

    kachel dbus --service org.example.Missing --path /org/example

Corrected: the name of a service on the bus, and its object path.

    kachel dbus --service org.freedesktop.Notifications --path /org/freedesktop/Notifications
",
    },
    CodeInfo {
        code: "W0009",
        title: "shell.bar with a height below 1px",
        explain: "\
W0009: shell.bar with a height below 1px

A bar is a surface that is `height` logical pixels tall, and a surface needs at least one pixel. When the height of
`shell.bar` is below 1px (zero or negative), no bar is opened, and the warning names the height. The run goes on, and
the exit code is not changed; a run without any other surface ends at once.

Wrong: the bar has no height.

    shell.bar({output = \"DP-1\", anchor = Top, height = 0px}, Bar {})

Corrected: give the bar a height of at least 1px, such as `height = 30px`.
",
    },
    CodeInfo {
        code: "E0022",
        title: "cannot write an output file",
        explain: "\
E0022: cannot write an output file

`kachel render` writes the PNG to the file given with `--out`, and the scene as JSON next to it (the same name with the
extension `.json`). `kachel annotate` and `kachel fmt` write the files they change in place. A write fails when the directory of the file
does not exist, or when the file or its directory cannot be written. The command stops with exit code 1, and the message
names the cause.

Wrong: the directory `out` does not exist, so the PNG cannot be written there.

    kachel render main.kl --component Bar --size 300x30 --out out/bar.png

Corrected: create the directory first.

    mkdir out
    kachel render main.kl --component Bar --size 300x30 --out out/bar.png
",
    },
    CodeInfo {
        code: "E0023",
        title: "cannot read a project directory",
        explain: "\
E0023: cannot read a project directory

The commands that read a program (`kachel check`, `kachel run`, `kachel query` and the others) read the `.kl` files of
the directory they are given and of its subdirectories. A directory that exists but cannot be read (its permissions do
not let the user list it) stops the command with exit code 1 and this error. The message names the cause.

Wrong: the subdirectory `src/old` cannot be read by the user who runs the command.

    chmod 000 src/old
    kachel check src

Corrected: make the directory readable, or move it out of the project.
",
    },
    CodeInfo {
        code: "E0024",
        title: "malformed command line",
        explain: "\
E0024: malformed command line

`kachel` takes a subcommand, then its flags and arguments. A command line without a known subcommand, with a flag the
subcommand does not take, or without a required argument prints E0024, then the parser's message, which names the
argument (a mistyped one with a similar argument), and its usage, and exits with code 2. The same code is printed by
`kachel explain CODE` for a code that is not registered (with exit code 1), and by `kachel inspect screenshot` without
`--out`.

Wrong: `chek` is not a subcommand.

    kachel chek main.kl

Corrected: the subcommand is `check`.

    kachel check main.kl
",
    },
    CodeInfo {
        code: "E0025",
        title: "the inspector rejected the request",
        explain: "\
E0025: the inspector rejected the request

`kachel inspect` sends one request to the inspector socket of a running shell (ADR 0031). When the inspector answers
with an error that carries no kachel code, the command prints E0025 and the message of the error, and exits with code 1.
An error that carries a kachel code (such as E0013) is printed with that code instead.

Wrong: `no_such_method` is not a method of the inspector.

    kachel inspect --socket SOCK no_such_method

Corrected: give the name of a method the inspector has. The methods are listed in `docs/SPEC.md`, section 11.2.
",
    },
    CodeInfo {
        code: "E0026",
        title: "internal error",
        explain: "\
E0026: internal error

A state that kachel should never reach: a bug in kachel itself, not in the program. The command stops with exit code 70
and prints the message. One example is a run with `KACHEL_LEAK_CHECK=1` that ends with a heap object still alive
(ADR 0054, point 6). Another is the JIT returning a panic where only a refusal is expected (ADR 0059): the run then goes
on with the interpreter, and the message is printed. Such a run is not caused by a mistake in the program, so no change
to the program fixes it.

Wrong: the program is correct, and the run still ends with E0026 (`KACHEL_LEAK_CHECK=1 kachel run main.kl`).

Corrected: report the program and the command to the kachel repository. Until it is fixed, run without
`KACHEL_LEAK_CHECK=1`.

A second case: the WGSL that kachel generates from a Kachel shader function (ADR 0083) is refused by naga, the message
says `the WGSL made from NAME is refused`. The program is correct and so is the function; the generator is at fault. Run
`kachel dump --stage=wgsl PATH` to see the text, and report it with that text.
",
    },
    CodeInfo {
        code: "E0027",
        title: "no such package or item for kachel doc",
        explain: "\
E0027: no such package or item for kachel doc

`kachel doc PKG` and `kachel doc PKG.NAME` take the import path of an embedded package (`std/...` or `kachel/...`, as
`kachel doc` lists them) and, after the dot, the name of a `pub` item of that package. The command stops with exit code 1
when the package is not embedded or the package has no `pub` item of that name. Enum variants are not items: they are
part of their enum.

Wrong: `kachel doc std/strings` (no such package), or `kachel doc std/proc.spawnn` (no such item).

Corrected: `kachel doc` lists the packages; `kachel doc std/proc` lists the items of one package, and then its names can be
used as `kachel doc std/proc.spawn`.
",
    },
    CodeInfo {
        code: "E0028",
        title: "no usable GPU adapter",
        explain: "\
E0028: no usable GPU adapter

kachel draws every frame on the GPU through wgpu (ADR 0037, ADR 0060). When the process cannot create a GPU adapter
or device, the commands that render (`kachel render`, `kachel run --headless --snapshot`, and the inspector's
`screenshot`) stop with exit code 1 and this error; the message names the reason that wgpu gives. Headless, the GPU is
lavapipe, the software Vulkan driver of the devshell (ADR 0037), so `VK_ICD_FILENAMES` must name its ICD file. A run on a
display loads only the Vulkan drivers of the machine's GPU when no `VK_*` driver variable is set (ADR 0066), and the message
then names them; without a known GPU it hides the software drivers (lavapipe and dzn) instead. Setting
`VK_LOADER_DRIVERS_SELECT='*'` loads all drivers.

Wrong: this machine has no Vulkan driver, so the GPU finds no adapter (here the driver file is missing).

    VK_ICD_FILENAMES=/nonexistent.json kachel render main.kl --out out.png

Corrected: install the Vulkan driver of the GPU. On a machine without a GPU, point `VK_ICD_FILENAMES` at the lavapipe
ICD file, as the devshell does with `KACHEL_LAVAPIPE_ICD`.

    VK_ICD_FILENAMES=$KACHEL_LAVAPIPE_ICD kachel render main.kl --out out.png",
    },
    CodeInfo {
        code: "E0029",
        title: "the GPU cannot draw this frame",
        explain: "\
E0029: the GPU cannot draw this frame

kachel draws every frame on the GPU (ADR 0037, ADR 0060). A frame that the GPU cannot draw stops the commands that render
(`kachel render`, `kachel run --headless --snapshot`) with exit code 1 and this error. There are three causes: the surface
is empty after scaling, because `--size` times `--scale` rounds to 0 pixels on a side (or to more than the address space);
a side of the frame in pixels is larger than the GPU allows (`max_texture_dimension_2d`, the message names the limit); or
the text of the frame does not fit the glyph atlas of the GPU. The message names the frame that failed.

Wrong: a surface of 10x10 logical pixels at scale 0.01 has no pixels, because 10 times 0.01 rounds to 0.

    kachel render main.kl --component Hello --size 10x10 --scale 0.01 --out out.png

Corrected: a scale that gives at least one device pixel on each side.

    kachel render main.kl --component Hello --size 10x10 --scale 1 --out out.png

Wrong: a frame 100000 pixels wide is larger than the GPU allows.

    kachel render main.kl --component Hello --size 100000x10 --out out.png

Corrected: a width within the limit of the GPU, such as 1000 pixels. Less text helps when the atlas is full.

    kachel render main.kl --component Hello --size 1000x10 --out out.png",
    },
    CodeInfo {
        code: "E0030",
        title: "a run-time library cannot be loaded",
        explain: "\
E0030: a run-time library cannot be loaded

kachel loads `libwayland-client.so` (for bars on a display) and `libvulkan.so.1` (for every frame) when it runs, not when it
is linked. They are found through the run path of the binary (the `kachel` package of the flake, `nix build .#kachel`) or
through `LD_LIBRARY_PATH` (the devshell sets it). When neither names a copy of the library, the command stops with exit
code 1 and this error; the message names the library. A display that does not exist is E0016 instead.

Wrong: a binary built with `cargo build`, started outside the devshell, where `LD_LIBRARY_PATH` is not set.

    $CARGO_TARGET_DIR/debug/kachel run shell.kl

Corrected: run it inside the devshell, for example `nix develop -c cargo run -p kachel-cli -- run shell.kl`, or use the
`kachel` package, whose run path names the libraries:

    nix build .#kachel
    result/bin/kachel run shell.kl

Installing the libraries system-wide also works.",
    },
    CodeInfo {
        code: "E0031",
        title: "no such guide for kachel doc",
        explain: "\
E0031: no such guide for kachel doc

`kachel doc guide NAME` prints one feature guide. NAME is the name of a guide as `kachel doc guides` lists them, such
as `styles`, `theming`, `motion` or `services`. The command stops with exit code 1 when NAME is none of them,
and the note lists the names.

Wrong: `kachel doc guide motions` (the guide is called `motion`).

Corrected: `kachel doc guide motion`. `kachel doc guides` lists the guides with a one-line summary each.
",
    },
    CodeInfo {
        code: "E0032",
        title: "the animations did not settle within 60 s",
        explain: "\
E0032: the animations did not settle within 60 s

`clock.advance` with `settle: true` steps the frames of the shell until no transition runs (ADR 0067). A transition ends
within its duration, so this stops only when something keeps a colour changing: a value that a timer changes every few
milliseconds under a transition. The inspector stops after 60 s of fake time and reports E0032; the shell is not changed.

Wrong: a state that changes every 100 ms under a 200 ms colour transition, so that a transition always runs.

Corrected: change the value less often than the transition ends, or give the element no transition.
",
    },
    CodeInfo {
        code: "E0033",
        title: "unknown key modifier",
        explain: "\
E0033: unknown key modifier `NAME`; the modifiers are ctrl, alt, shift, super

The inspector's `key` method takes `mods` as a comma list of modifiers (#115): `ctrl`, `alt`, `shift` and `super`. Another
name is an error, and no key is delivered. The keys themselves are not checked: `key` is any xkb keysym name.

Wrong: `kachel inspect key surface=bar-DP-1 key=Escape mods=hyper`.

Corrected: `kachel inspect key surface=bar-DP-1 key=Escape mods=super`.
",
    },
    CodeInfo {
        code: "W0012",
        title: "the aarch64 cross check failed",
        explain: "\
W0012: the aarch64 cross check failed

With `KACHEL_JIT_CROSS_CHECK` set, the JIT also generates the machine code of the program for aarch64 and checks that
it can be generated (a development check, ADR 0059). When that generation fails, the warning names the cause. The run
goes on, and the exit code is not changed. The check does not change the output of the program.

Wrong: `KACHEL_JIT_CROSS_CHECK=1 kachel run main.kl` on a program whose aarch64 code cannot be generated.

Corrected: the warning is a report for kachel's developers. Run without `KACHEL_JIT_CROSS_CHECK` for the normal run, and
report the program if the check fails.
",
    },
    CodeInfo {
        code: "W0013",
        title: "cannot write the perf map",
        explain: "\
W0013: cannot write the perf map

With `KACHEL_PERF_MAP=1`, the JIT writes a perf map (`/tmp/perf-PID.map`) for `perf`, so that the compiled functions get
their names in profiles. When the map cannot be written (the directory is not writable, or the disk is full), the warning
names the cause. The run goes on, the output of the program is the same, and the exit code is not changed. Profiles then
show the compiled functions without names.

Wrong: `/tmp` is not writable for the user who runs `KACHEL_PERF_MAP=1 kachel run main.kl`.

Corrected: make the directory writable, or run without `KACHEL_PERF_MAP`.
",
    },
    CodeInfo {
        code: "W0016",
        title: "cannot write the frame log",
        explain: "\
W0016: cannot write the frame log

With `KACHEL_FRAME_LOG=FILE`, `kachel run` appends one JSON line per frame that draws a surface: the time of the frame, its
wall and CPU time in microseconds, the CPU time of its presents (#128), and the surfaces it drew with their layout and whether
they were presented (#126). When the file cannot be opened or
written (its directory does not exist, the disk is full), the warning names the file and the cause, once per run. The run goes
on, the output of the program is the same, and the exit code is not changed. The frames are then not logged.

Wrong: `KACHEL_FRAME_LOG=missing-dir/frames.jsonl kachel run main.kl` when `missing-dir` does not exist.

Corrected: create the directory, or give a file in a directory that exists.
",
    },
    CodeInfo {
        code: "W0017",
        title: "cannot show an image at a computed path",
        explain: "\
W0017: cannot show an image at a computed path

An `Image` whose path is made while the program runs (a variable, an argument, a computed string) is read by a worker
thread when the program first asks for it, so the program does not wait for the read. A file that is missing, cannot
be read, is broken, is an animated WebP, or is none of a PNG, JPEG, WebP or SVG gives this warning on stderr, with the
path and the reason: once for the path, and once more when its file is written again. The element draws nothing in its
box, and the scene shows the picture as `failed`. The run goes on.

A picture of pixels (`Image(BYTES)` with the `Bytes` that `icons.pixels` made, ADR 0106) that is broken, or that is not a
value of `icons.pixels` at all, gives the same warning once per value, with the reason and no path: `cannot show a picture
from pixels: the data has 13 bytes, 14 are needed`. It is failed in the scene too.

Wrong: `let name = \"gone.png\"` and `Image(name)`, when the project has no `gone.png`.

Corrected: put the file in the project, or give the path of a file that exists. A path that is a string literal is checked when
the program is checked (E0336), and a broken file is an error there, not this warning.
",
    },
    CodeInfo {
        code: "W0018",
        title: "unknown font",
        explain: "\
W0018: the font `NAME` is not in the project

`font = \"NAME\"` names a family of the project's `fonts/` directory: the family name that a font file has (TTF or OTF,
compared without regard to case). A name that no face there has is this warning, at the literal, with the similar names of the
project when there are some. The bundled font is used instead, and the run goes on. The empty name `font = \"\"` is the bundled
font and gives no warning. A name that is computed while the program runs is warned about on stderr once per name (the same
text), when it is first used.

Wrong: `Text { text = \"a\", font = \"Kachel Mnoo\" }` in a project whose `fonts/` has a face of \"Kachel Mono\".

Corrected: write the family name of the file, `Text { text = \"a\", font = \"Kachel Mono\" }`, or copy the font file into `fonts/`.
",
    },
    CodeInfo {
        code: "W0019",
        title: "a font file that cannot be read",
        explain: "\
W0019: the font file `fonts/NAME` cannot be used

A file in `fonts/` (TTF or OTF) is read for its family name, weight and style. A file that is not a font, or is broken, gives this
warning once, at the start of the file, with the reason. The other faces stay usable, and `check` does not fail. The directory is
read only when the program uses `font`: a program without `font` reads nothing there.

Wrong: `fonts/mono.ttf` is a text file that was saved with the wrong extension.

Corrected: put the font file itself in `fonts/`, or remove the file. A collection (.ttc) is not read.
",
    },
    CodeInfo {
        code: "W0020",
        title: "an output has a background already",
        explain: "\
W0020: an output has a background already

`shell.background` covers the whole output, so an output has one. A second one is not opened, and the warning names the
output. The first one stays, the run goes on, and the exit code is not changed.

Wrong: two backgrounds on the same output.

    shell.background({output = \"DP-1\"}, Photo {})
    shell.background({output = \"DP-1\"}, Clock {})

Corrected: one background, whose root holds both.

    shell.background({output = \"DP-1\"}, Column { Photo {}, Clock {} })
",
    },
    CodeInfo {
        code: "W0021",
        title: "a D-Bus source, handler, name or object that is not made",
        explain: "\
W0021: a D-Bus source, handler, name or object that is not made

A `property`, `names`, `on_signal`, `own` or `serve` of `kachel/dbus` is not sent to the bus in three cases, and the
warning says which. Its names are not valid (a bus name, object path, interface or member), so nothing can match them: a
source is None, a handler is never called, a name is not owned and an object is not served. An object is refused as well
when one of its types is not valid, or a property holds a value that D-Bus cannot carry; then what was served before
stays. Or the run has no bus: it runs without `--real dbus` and without `--fake dbus=FILE`, so there is nothing to
watch, own or serve. Or the real bus cannot be reached (no address is set, or the socket is not there): the warning
gives the error of the connection, and the sources are None or empty until a call or a watch connects again. The warning
is written once per source, call or object, and once per bus for the no-bus and unreachable cases. The run goes on, and
the exit code is not changed.

Wrong: a property name with a dash, which is not a D-Bus member.

    dbus.property({bus = dbus.Session, service = \"org.example.A\", path = \"/a\", interface = \"org.example.Iface\"}, \"Ti-tle\")

Corrected: the name of the property as the service declares it, such as `Title`.

Wrong: an object at a path that does not start with a slash.

    dbus.serve(\"a/b\", interface)

Corrected: an absolute path, such as `/org/example/Notes`.
",
    },
    CodeInfo {
        code: "W0022",
        title: "a D-Bus name that belongs to another program",
        explain: "\
W0022: a D-Bus name that belongs to another program

`dbus.own` asks the session bus for a well-known name that another program owns. The shell does not take the name away
from it: the shell waits in the queue of the bus, and takes the name over when the other program lets go of it. The
warning is written once for each wait, and `dbus.owns` is false until then. The run goes on, and the exit code is not
changed.

Wrong: a second `kachel` run asks for the name that a first one owns.

    dbus.own(\"org.example.Notes\")

Corrected: the second run asks for a name of its own, so both runs own a name.

    dbus.own(\"org.example.Notes2\")

Waiting is fine too when that is meant: the second run then serves the object only when the name is free.
",
    },
    CodeInfo {
        code: "W0023",
        title: "a D-Bus value of the shell that is not sent",
        explain: "\
W0023: a D-Bus value of the shell that is not sent

A value that the shell sends does not fit what the program declared, so it is not sent. That is the answer of a handler
whose values do not fit the types of its `gives`, or a value that D-Bus cannot carry. It is also an `emit` or a
`set_property` that names a signal or a property which the served interface does not declare, or whose arguments or
value have another type, and an `emit` or a `set_property` at an object that is not served. The warning names the path,
the interface, the member and why. The caller of a call whose answer does not fit gets
`org.freedesktop.DBus.Error.InconsistentMessage`. The run goes on, and the exit code is not changed.

A method that answers later (`serve_on` with `later`) answers once. A second `answer` of the same call is ignored, and the
warning says `a second answer of a call is ignored`: the first answer was sent, and nothing else is sent for the call.

Wrong: an `emit` with an argument of another type than the signal declares.

    dbus.emit(\"/org/example/Notes\", \"org.example.Notes\", \"Changed\", [dbus.Int32(1)])

Corrected: an argument of the type that the signal declares, here one string.

    dbus.emit(\"/org/example/Notes\", \"org.example.Notes\", \"Changed\", [dbus.Str(\"x\")])
",
    },
    CodeInfo {
        code: "W0024",
        title: "a media cover that is not shown",
        explain: "\
W0024: a media cover that is not shown

The picture of a media player (its `mpris:artUrl`) could not be loaded, so `media.cover` answers `None` for it, and the
program shows no cover at that place. The warning names the address and the reason: `not https` (an address that is not
`https`, or a redirect to one that is not), `the address has a user or a password`, `redirect refused`, `too large`
(more than 4 MiB), `too slow` (the whole load took more than 10 s), `HTTP status` (an answer other than 200), `not a
picture` (the bytes are not a PNG or a JPEG that decodes), `cannot load` (the connection or the certificate failed) and
`cannot cache` (the cache directory could not be written). It is shown once for each address in a run, and the run goes
on: the exit code is not changed. A `file://` address whose file is missing gives `None` without a warning. A headless
run loads nothing from the web, so it gives no warning either.

Wrong: a player whose cover is an `http` address.

    mpris:artUrl = \"http://example.org/cover.png\"

Corrected: the same picture at an `https` address.

    mpris:artUrl = \"https://example.org/cover.png\"
",
    },
    CodeInfo {
        code: "W0025",
        title: "the shell stays on the interpreter: a change that the check refused",
        explain: "\
W0025: the shell stays on the interpreter: a change that the check refused

A shell that runs without a `--backend` flag starts on the interpreter and changes to compiled code when its compile, which runs in
the background, is ready (ADR 0110). The change matches every value of the interpreter with the compiled program: its closures,
its globals and its component instances. A value without a compiled counterpart refuses the change. The shell then stays on the
interpreter, and no state is lost: only speed is lost, and the output of the run is the interpreter's. The warning names the
value, the function it belongs to, and its file and line. A compile that is cancelled, because the shell was reloaded or ended
first, prints nothing.

To see whether the JIT can run the program from the start, run it with `--backend=jit`: a construct that the JIT refuses is E0017
there, and then the program stays on the interpreter for good.

Wrong: a function value that the compiled program does not have, which the shell holds when the change comes.

    // the shell holds a closure of `tick`, and the compiled program has no entry for it: W0025 at `tick`

Corrected: the same program with no value that stays unmatched. Run `kachel run --backend=jit` to see the construct the JIT refuses.

    kachel run --backend=jit main.kl
",
    },
    CodeInfo {
        code: "W0026",
        title: "kachel/audio cannot load libpipewire",
        explain: "\
W0026: kachel/audio cannot load libpipewire

`kachel/audio` opens libpipewire-0.3 at its first use, not at the start of the program (ADR 0113): the binary does not need the
library to run. When the library cannot be opened, the warning gives the loader's message, once. The audio service then stays
empty and not connected for the rest of the run, and it does not try again. The run goes on, and the exit code is not changed.
PipeWire that is not running is no warning: the service waits until its socket appears.

Wrong: a shell on a system without the PipeWire library, which expects the volume of the default output to show.

Corrected: install the PipeWire library, or run the shell in the devshell of the flake, which has it on its run path.
",
    },
    CodeInfo {
        code: "W0027",
        title: "kachel/brightness cannot follow the backlight",
        explain: "\
W0027: kachel/brightness cannot follow the backlight

`kachel/brightness` follows the kernel's backlight events on a netlink socket (ADR 0114): the displays are read again when the
kernel reports a change, with no polling. When the socket cannot be opened, the warning gives the system's message, once. The
displays are then read at the first use and after each set, so a change made by another program is not shown until the next
set. The run goes on, and the exit code is not changed.

Wrong: a sandbox that does not allow the kernel's uevent socket, and a bar that shows the brightness, which is not updated when a
key changes it.

Corrected: run the shell where the uevent socket can be opened (a normal session can; a container may not allow it).
",
    },
    CodeInfo {
        code: "W0028",
        title: "kachel/clipboard cannot record the clipboard",
        explain: "\
W0028: kachel/clipboard cannot record the clipboard

`kachel/clipboard` records the copies of the display's clipboard (ADR 0115) through the Wayland data-control protocol that the
compositor offers: `ext-data-control-v1`, else `wlr-data-control-unstable-v1` (niri and sway offer both). When the display cannot be
connected, when neither protocol is offered, or when the display has no seat, the warning gives the reason, once for each start of
the clipboard's thread. The history stays empty, the run goes on, and the exit code is not changed.

Wrong: a compositor that offers no data-control protocol, or a sandbox that hides the display, and a panel that shows the clipboard
history, which stays empty.

Corrected: run the shell in a session whose compositor offers `ext-data-control-v1` or `wlr-data-control-unstable-v1`.
",
    },
    CodeInfo {
        code: "W0032",
        title: "kachel/nightlight cannot set the colours",
        explain: "\
W0032: kachel/nightlight cannot set the colours

`kachel/nightlight` sets the gamma tables of the displays (ADR 0121) through `zwlr_gamma_control_manager_v1`. When the compositor \
offers no such manager, or the display cannot be connected, the reason is Missing. When another program holds the colours of an \
output while the night light is on, or the compositor refuses the control of an output, the reason is Taken, and that output keeps \
its colours. The warning gives the reason once for each run. The run goes on, the problem is shown by `nightlight.problem()`, and the \
exit code is not changed. A run without a display, with `--headless`, touches nothing and gives no warning.

Wrong: a compositor that does not offer `zwlr_gamma_control_manager_v1` (niri does not when nested; niri on a real display does), or \
a second program, such as another night light tool, that holds the colours: the warm colours never show.

Corrected: run the shell in a session whose compositor offers `zwlr_gamma_control_manager_v1` (niri on a real display does, and sway \
does), and stop the other night light tool.
",
    },
    CodeInfo {
        code: "W0031",
        title: "kachel/idle cannot tell when the user is idle",
        explain: "\
W0031: kachel/idle cannot tell when the user is idle: REASON

`kachel/idle` gets the idle state of the user from the compositor (ADR 0118) through `ext-idle-notify-v1`, on the seat of the
display. When the display cannot be connected, when the compositor offers no `ext-idle-notify-v1`, when the display has no
`wl_seat`, or when the connection is lost, the warning gives the reason, once for each run. Every `idle.longer_than` source
then stays false, the run goes on, and the exit code is not changed. A run without a display, with `--headless`, is never idle
unless it has `--fake idle=FILE`, and it gives no warning.

Wrong: a compositor that does not offer `ext-idle-notify-v1`, or a sandbox that hides the display, and a shell that locks the
session after a time of idleness: it never locks.

Corrected: run the shell in a session whose compositor offers `ext-idle-notify-v1` (niri and sway do), or lock by a key or
`loginctl lock-session` instead.
",
    },
    CodeInfo {
        code: "W0033",
        title: "kachel/keyboard cannot poll the Caps Lock light",
        explain: "\
W0033: kachel/keyboard cannot poll the Caps Lock light: REASON

`kachel/keyboard` reads the Caps Lock LEDs of the kernel (ADR 0121) on a thread of its own, while a binding or `shell.on_change`
follows `caps_lock()`. When the system refuses the thread, the warning gives the reason. The light then stays as it was when it
was first read, the run goes on, and the exit code is not changed.

Wrong: a system at its limit of threads, and a bar that shows Caps Lock, which never changes.

Corrected: stop other programs, or restart the shell when the limit is the cause.
",
    },
    CodeInfo {
        code: "W0034",
        title: "a system thread ended by a panic",
        explain: "\
W0034: a system thread ended by a panic

The measurements of `kachel/system` (CPU, memory, disks, processes, and the rest) run on a thread of their own, which a reader
starts when it is first wanted. When that thread panics, the warning says so and the flag of the thread is cleared, so the next
reader starts a thread again. The run goes on; the value of the measurement stays as it was.

Wrong: a measurement whose thread panics, and a bar that shows it, which keeps the last value for ever.

Corrected: the next reader of the measurement starts its thread again, and the value is read again at once.
",
    },
    CodeInfo {
        code: "E0518",
        title: "a lock action outside `kachel lock`",
        explain: "\
E0518: lock.screen: this program does not run as a lock (use `kachel lock`)

`kachel/lock` (ADR 0117) has three actions that only the session lock of `kachel lock` can run: `screen`, which shows the lock
screens, `check`, which checks a password, and `linger`, which keeps the screens for a leaving motion after a grant. A program
that runs as a shell or with `kachel run` has no lock, so the call panics where it is made, with the name of the function that
was called. The panic is reported with this code.

Wrong: a shell that calls `lock.check` to test a password.

    import \"kachel/lock\"

    fn main()
      lock.check(\"secret\", fn(r) print(\"checked\") end)
    end

Corrected: run the program with `kachel lock`, or leave the check (or the linger) out of a shell that is not a lock.
",
    },
    CodeInfo {
        code: "E0519",
        title: "the password cannot be checked here, so nothing is locked",
        explain: "\
E0519: the password cannot be checked here, so nothing is locked

`kachel lock` on a display checks the password with PAM before it locks the session (ADR 0117). When PAM cannot check it here,
the command refuses and locks nothing: the message says why. On NixOS the libpam of Nix needs the helper
`/run/wrappers/bin/unix_chkpwd`, and PAM needs the service `kachel` or `login`. Outside NixOS the libpam of Nix refuses every
password. Nothing is checked and nothing is unlocked.

Wrong: `kachel lock` on a NixOS system that has no PAM service for the lock.

Corrected: add `security.pam.services.kachel = {};` to the NixOS configuration, rebuild, and run `kachel lock` again.
",
    },
    CodeInfo {
        code: "E0520",
        title: "the compositor does not let this program lock",
        explain: "\
E0520: the compositor does not let this program lock

`kachel lock` takes the session with the protocol `ext_session_lock_manager_v1`. The error comes when the compositor has no such
protocol, or when another program holds the session lock: this program then locked nothing. It also comes when the compositor
ends the lock while it holds, or when the unlock after a granted check does not reach it: the session may then stay locked. The
command exits with 1.

Wrong: `kachel lock` under a compositor without the session lock protocol, or while another locker runs.

Corrected: run it under a compositor that has the protocol (niri has it), and when no other locker holds the session.
",
    },
    CodeInfo {
        code: "W0029",
        title: "lock.screen has a screen already",
        explain: "\
W0029: lock.screen: the lock has a screen already; the second one is not shown

`lock.screen` shows its screens once per run: the first call makes them, one for each output. A second call of `screen` in the same
run is not shown, and this warning says so. The run goes on and the exit code is not changed.

Wrong: two calls of `lock.screen` in `main`.

Corrected: call `lock.screen` once, in `main`.
",
    },
    CodeInfo {
        code: "W0030",
        title: "the lock program failed; the built-in lock screen is shown",
        explain: "\
W0030: the lock program failed; the built-in lock screen is shown

`kachel lock DIR` runs the program of DIR on the locked session. When that program fails while it runs, the built-in lock screen
(one colour and one password field) takes over in place: the session stays locked, the render side is the same, and the password
is checked as before. The warning gives the reason, and the exit code is that of the built-in screen's run.
The reason is one of: a component panicked, `main` panicked, the program ended without a lock screen, or Ctrl+Alt+Escape was
pressed. `lock.status` names the same reason in its field `fallback`.

On a display there are three more: the program did not answer for 5 s, it showed nothing for 5 s, or its process ended (by a
signal or with a code). Then a new process shows the built-in lock screen; the session stays locked in between.

Wrong: a component whose content panics on a state change, a `main` that panics, or a program that ends without a grant
(`lock.screen` never shown). A program that has no field to type a password into can be left with Ctrl+Alt+Escape.

Corrected: fix the component or `main` that panicked, and make sure the program shows its password field; the fallback is the
last resort, not the design.
",
    },
];

/// The registry entry for `code`, if the code is defined.
pub fn lookup(code: &str) -> Option<&'static CodeInfo> {
    CODES.iter().find(|info| info.code == code)
}

/// Codes that lack coverage: an empty explain text, or no golden test in `golden_texts` that
/// contains the code as `"code": "<CODE>"` (JSON) or `[<CODE>]` (text). `golden_texts` are the
/// contents of the expected `stdout` and `stderr` files. Returns the code strings, in table order.
pub fn missing_coverage(codes: &[CodeInfo], golden_texts: &[String]) -> Vec<String> {
    codes
        .iter()
        .filter(|info| {
            let json = format!("\"code\": \"{}\"", info.code);
            let text = format!("[{}]", info.code);
            let covered = golden_texts.iter().any(|t| t.contains(&json) || t.contains(&text));
            info.explain.trim().is_empty() || !covered
        })
        .map(|info| info.code.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e0001_is_file_not_found_with_wrong_and_corrected_examples() {
        let info = lookup("E0001").expect("E0001 is registered");
        assert_eq!(info.title, "file not found");
        assert!(info.explain.contains("Wrong:"), "explain needs a wrong example");
        assert!(info.explain.contains("Corrected:"), "explain needs a corrected example");
    }

    #[test]
    fn every_explain_has_a_wrong_and_a_corrected_example() {
        for info in CODES {
            assert!(info.explain.contains("Wrong:"), "{} lacks a wrong example", info.code);
            assert!(info.explain.contains("Corrected:"), "{} lacks a corrected example", info.code);
        }
    }

    #[test]
    fn unknown_code_is_not_found() {
        assert!(lookup("E9999").is_none());
    }

    #[test]
    fn coverage_counts_json_and_text_golden_mentions() {
        let codes =
            [CodeInfo { code: "E1", title: "t", explain: "e" }, CodeInfo { code: "E2", title: "t", explain: "e" }];
        let golden = vec![r#"{"diagnostics": [{"code": "E1"}]}"#.to_string(), "x.kl:1:1: error[E2]: m\n".to_string()];
        assert!(missing_coverage(&codes, &golden).is_empty());
        assert_eq!(missing_coverage(&codes, &[]), vec!["E1", "E2"]);
    }
}
