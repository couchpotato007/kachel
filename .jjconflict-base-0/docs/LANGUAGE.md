<!--
Code blocks in this file and in the guides of docs/guides/*.md are checked by crates/kachel-cli/tests/language_md.rs (ADR 0061).
- A fenced block with the info string `kachel check` must check with no diagnostics; `kachel error=CODE,CODE` must produce exactly these codes.
- A fenced block with the info string `kachel run` is run on the JIT, the default backend, and on the interpreter (ADR 0048, ADR 0059)
  and must exit 0 with the same output both times. It must be followed directly by a fenced block with the info string `output`, which holds the exact expected stdout.
- A `kachel run fake=NAME` block also gets `--fake NAME=FILE`, FILE being the nearest preceding block with the info string `json fake=NAME`.
- A `kachel` block with any other mode fails the check. Other info strings (sh, text, json, output) are not checked.
-->

# Kachel language reference

The compact reference for Kachel: what the compiler accepts today.

**Finding things.** `kachel doc` lists the embedded packages, `kachel doc PKG` one package's functions, types and enums,
and `kachel doc PKG.NAME` one item; `kachel doc guides` lists the feature guides, `kachel doc guide NAME` prints one.
Each takes `--json`. Numbers such as ADR 0121 or #351 and paths such as `examples/bar` or `tests/golden/...` are of Kachel's source repository:
they say where a rule comes from, and no program needs them. The guides explain concepts across packages:
- `styles`: the properties, paints and modifiers of the elements. `theming`: a theme package. `widgets`: a foreign widget as a package. `monitors`: arranging them, files for niri. `motion`: values that glide (`~`), the frame clock and stepping through animations.
- `surfaces`: bars and backgrounds on the outputs of a shell, and `--headless`.
- `services`: `std/json`, `std/re`, `std/time`, `std/proc`, `std/fs` and `kachel/niri`. `dbus`: calls, properties, names, signals and served objects of `kachel/dbus` (`own`, `serve`, `serve_on` on either bus, methods that answer later with `answer`, `owns`, a descriptor of an answer held with `hold` and closed with `release`), and `kachel dbus`, which makes a package from an interface, the client side or with `--serve` the serving side. `icons`: `kachel/icons` finds the file of an icon name (`kachel doc guide icons`). `notifications`: `kachel/notifications`, the notification service of the shell (`kachel doc guide notifications`). `tray`: `kachel/tray`, the tray of the shell with its items, clicks and wheel (`kachel doc guide tray`); `media`: `kachel/media`, the media players of the session with their tracks, places, actions and covers (`kachel doc guide media`); `kachel/markup`, the plain text of a body with markup.
- `inspector`: `kachel inspect` and `kachel call` (`calls`), the requests and the functions of a running shell. `lock`: `kachel lock` and `kachel/lock`, the session lock and its setup with PAM. `idle`: `kachel/idle`, whether the user has done nothing for a time.
- `tools`: `kachel render`, `kachel dump`, `kachel query`, `kachel bench` and hot reload.
- `vectors`: `Vec2`, `Vec3` and `Vec4`: making, components, swizzles and operators.

This file explains the language and its concepts.

**Diagnostics.** Every diagnostic has a stable code, a span (1-based lines, Unicode-scalar columns), labels, notes and
some a fix. `kachel check --json` reports all errors in one run, of syntax and of types; `kachel explain CODE` gives
the rule with a wrong and a corrected example. Codes: `E00xx` driver, `E01xx` syntax, `E02xx` names, `E03xx` types,
`E04xx` patterns, `E05xx` panics at run time, `W0xxx` warnings (they do not stop the program).

## Functions, values and operators

A function is `fn NAME(PARAMS) [: TYPE] ... end`; without a result type it returns `()`. `pub fn main()` is run by
`kachel run`. `if`, `match` and `do ... end` blocks are expressions: a block has its last expression's value, or `()`
after a statement. An `if` without `else` has type `()`.

Integers are `int` (64-bit signed): `42`, `1_000`, `0xff`, `0b1010`. Operators are `+ - * / %` and unary `-`; `/`
truncates toward zero, `%` has the dividend's sign. Comparisons `== != < <= > >=` need one type. `and`, `or`, `not` work
on `bool` and short-circuit. `print` writes a value and a newline; `return` leaves a function only.

Integer overflow (`E0501`) and division by zero (`E0502`) panic at run time: earlier output stays on stdout, the panic
goes to stderr with location and stack, exit code 101 (`--json`: see Option, Result, pipes, panics and tests).

Line rules: a line starting with `(`, `[` or `-` begins a new statement (or `match` arm), so `a` and `- b` on separate
lines are two statements. A trailing `-` continues on the next line (`a -` newline `b`).

```kachel run
fn fib(n: int): int
  if n < 2 then
    return n
  end
  fib(n - 1) + fib(n - 2)
end

pub fn main()
  print(fib(10))
  print(1 < 2 and not false)
  let x = -4
  let sign = if x < 0 then -1 else 1 end
  let doubled = do
    let y = x * 2
    y + 1
  end
  print([sign, doubled])
  let a = 5
  let b = 2
  print(a)
  - b
  let d = a -
    b
  print(d)
end
```

```output
55
true
[-1, -7]
5
3
```

## Floats and strings

A `float` is an IEEE 754 double: `1.0`, `1e-3`, `2.5e10`; `1.` is an error. Float arithmetic never panics: division by
zero gives `inf` or `NaN`. `int` and `float` never convert implicitly; the fix is `1.0`:

```kachel error=E0301
pub fn main()
  print(1 + 1.0)
end
```

A `string` is `"..."` on one line. Escapes: `\n`, `\t`, `\\`, `\"`, `\{` (a literal brace), `\u{HEX}`. `{expr}` is
replaced by its value; `..` joins strings, `+` does not. No raw strings: a regex backslash is doubled (`"\\d"`).

```kachel run
pub fn main()
  let n = 3
  print("{n} items: \"ok\" \u{2713} \{n}")
  print("a" .. "b" .. "{n}")
end
```

```output
3 items: "ok" ✓ {n}
ab3
```

```kachel error=E0310
pub fn main()
  print("a" + "b")
end
```

`float(i)` and `int(f)` convert between numeric types; `int(f)` panics (`E0507`) for NaN or an out-of-range value.
`show(x)` gives any value's text; interpolation uses it, so an `Option` shows as `Some(80)`.

## Units and colors

`8px` is a `Length` (a float), `200ms` and `2s` a `Duration` (whole milliseconds, an int), `#rrggbb` and `#rrggbbaa` a
`Color`. A unit follows its number without space (`3em` is `E0109`, `1.5ms` is `E0110`, `#fff` is `E0111`). `Length` and
`Duration` are `num`, but units never mix with other types. `px(f)` and `ms(i)` make them; `float` takes an int, a
`Length` or a `Duration`. `Vec2`..`Vec4`: `Vec * float` is a vector, `float / Vec` is E0301 (`kachel doc guide vectors`).

```kachel run
pub fn main()
  let gap: Length = 8px
  print([show(gap - 1.5px), show(1.5s + 200ms), show(float(gap))])
end
```

```output
["6.5px", "1700ms", "8.0"]
```

```kachel error=E0301
pub fn main()
  print(8px + 200ms)
end
```

## Variables and loops

`var x [: TYPE] = e` declares a mutable local in a function body. `x = e` replaces its value; `x += e`, `-=`, `*=`,
`/=` apply the operator first. Only a `var` can be assigned (`E0203`); a `var` outside a function is `E0106`.
`while cond do ... end` has type `()`. `break` leaves the innermost loop, `continue` starts its next round; outside a
loop they are `E0105`.

```kachel run
pub fn main()
  var i = 0
  var sum = 0
  while i < 10 do
    i += 1
    if i % 2 == 0 then
      continue
    end
    if i > 5 then
      break
    end
    sum += i
  end
  print(sum)
end
```

```output
9
```

```kachel error=E0203
pub fn main()
  let x = 1
  x = 2
end
```

## Top-level lets

A top-level `let` is set before `main` runs, after the lets its value needs (also through the functions it calls).
Items may appear in any order; a cycle is `E0204`.

```kachel error=E0204
let a = b
let b = a

pub fn main()
  print(a)
end
```

## Lambdas, closures and polymorphism

A lambda is `fn(PARAMS) [: TYPE] ... end`, typed `fn(int, string) -> bool`. It captures the names around it at creation
(a captured `var` keeps its value then). Assigning a captured variable is `E0206`; its own `var`s are fine. A function
value prints as `<fn>`. A `where serde a` function may decode into `a` (ADR 0124, `kachel doc guide services`).

Functions and `let`s whose value is a lambda or literal are polymorphic (each use gets its own copy of the type); other
`let`s and `var`s are fixed by first use. A parameter has one type in its body. Top-level functions may come in any
order and call each other.

```kachel run
fn adder(n: int): fn(int) -> int
  fn(x: int): int
    x + n
  end
end

fn id(x) x end

fn is_even(n)
  if n == 0 then true else is_odd(n - 1) end
end

fn is_odd(n)
  if n == 0 then false else is_even(n - 1) end
end

pub fn main()
  let add3 = adder(3)
  var total = 10
  let show_total = fn() total end
  total = 20
  print([add3(1), show_total(), total])
  print(id(1))
  print(id("a"))
  print(is_even(4))
end
```

```output
[4, 10, 20]
1
a
true
```

```kachel error=E0206
pub fn main()
  var count = 0
  let next = fn()
    count += 1
    count
  end
  print(next())
end
```

A type that would contain itself (`fn self_apply(x) x(x) end`) is `E0311`. The type of `fn add(a, b) a + b end` prints
as `fn(a, a) -> a where num a` (see Constraints).

## Packages

A package is a directory; its `.kl` files share one namespace (no import needed, in any order). A single file is its own
package. `kachel check DIR` checks all packages below `DIR`; `kachel run DIR` runs its `pub fn main()`.

An item is `pub` (importers can use it), unmodified (the whole package can use it), or `local` (only its file; another
file gets `E0209`). Using a non-`pub` item of another package is `E0208`; an item name used twice is `E0202`. A `---`
comment above an item is its doc comment (`query symbols` shows it); each of its lines is `--- Text`.

`import "PATH"` binds the last segment of PATH; `import "PATH" as NAME` binds NAME. Access is always qualified
(`NAME.item`). Imports are top-level and visible in their file only; a local of the same name shadows one. `std/...` is
the standard library; other paths are relative to the project root (the command-line directory, or the file's
directory). Unknown path `E0207`, import cycle `E0205`, name imported twice in a file `E0212`.

An unqualified import is `E0201`, a missing item `E0210`, and an import used as a value or `.` after a local `E0211`:

```kachel error=E0201
import "std/math"

pub fn main()
  print(sqrt(16.0))
end
```

```kachel error=E0210,E0211
import "std/math"

pub fn main()
  print(math.tau)
  print(math)
end
```

## Tuples and records

A tuple is `(a, b)` (two or more items); `()` is the unit value, `(x)` only groups, `(x,)` is `E0108`. A record is
`{x = 1.0, y = 2.0}`; `{x}` is `{x = x}`. Fields print alphabetically; `e.x` reads one (`x` on the line of the `.`).
Records are structural: `p.x` takes any record with that field (printed as `{x: float | r}`). A record literal is closed
(`E0312` for a missing field); a label appears once (`E0313`). `{e with x = v}` copies `e` with a field replaced
(`E0314` if missing or type-changing). In a `var`, `r.x = v` and `r.x += v` set a field (on a `let`: `E0203`). `let`
destructures: `let (a, b) = pair`, `let {x, y = yy} = p`.

```kachel run
fn norm(p)
  p.x * p.x + p.y * p.y
end

pub fn main()
  let pair = (1, "a")
  let (n, s) = pair
  print(pair)
  print((s, n + 1))
  let p = {x = 3.0, y = 4.0, label = "p"}
  print(norm(p))
  print(p)
  print({p with x = 0.0})
  var q = {x = 1.0, y = 0.0}
  q.y += 2.5
  let {x, y} = q
  print(x + y)
end
```

```output
(1, "a")
("a", 2)
25.0
{label = "p", x = 3.0, y = 4.0}
{label = "p", x = 0.0, y = 4.0}
3.5
```

```kachel error=E0312,E0313
pub fn main()
  let p = {x = 1.0}
  print(p.y)
  print({x = 1, x = 2})
end
```

```kachel error=E0314,E0203
pub fn main()
  let p = {x = 1.0}
  print({p with x = "s"})
  p.x = 2.0
end
```

## Enums and match

An enum lists variants with optional positional payloads; its parameters are lower-case (`enum Tree[a]`). A payload-less
variant is a value, one with payload a function. Enums are nominal and may be recursive; `Tree[int]` needs the right
number of arguments (`E0315`); an unknown type name is `E0215`. A bare variant name must be unique in its package
(`E0213`; fix: `Tree.Leaf`); `Enum.Variant` names a variant of that enum (`E0214` if none).

`Option[a]` (`Some`, `None`) and `Result[a, e]` (`Ok`, `Err`) are in the prelude, visible without import; a variant of
your own package shadows a prelude variant of the same name.

`match` gives the value of the first arm that matches. An arm is a pattern, an optional `if` guard and `=>` with one
expression (an assignment such as `n = 5` is no arm body, `E0101`); patterns are `_`, a name (binds), an int (`-1` too), string or bool literal, a tuple, a record, or a variant
with sub-patterns (a float literal is `E0404`; a list is no pattern, `[a, b]` is `E0101`). All arms have one type. The match must cover every value (`E0401`, with a
missing value such as `Rect(_, _)`); infinite types need a `_` or name arm, and guarded arms do not count.

A negative int literal is a pattern. An int match needs a `_` or name arm, since int literals never cover `int`:

```kachel run
enum Shape
  Circle(float)
  Rect(float, float)
  Dot
end

enum Tree[a]
  Leaf
  Node(Tree[a], a, Tree[a])
end

fn size(t)
  match t
    Leaf => 0
    Node(l, _, r) => size(l) + 1 + size(r)
  end
end

fn classify(n: int): string
  match n
    -1 => "minus one"
    x if x > 0 => "positive"
    _ if n < 0 => "negative"
    _ => "zero"
  end
end

pub fn main()
  print(Circle(1.0))
  print(Dot)
  print(Rect(2.0, 3.0))
  let t = Node(Leaf, 1, Node(Leaf, 2, Leaf))
  print(size(t))
  print([classify(5), classify(-2), classify(0), classify(-1)])
end
```

```output
Circle(1.0)
Dot
Rect(2.0, 3.0)
2
["positive", "negative", "zero", "minus one"]
```

```kachel error=E0401
enum Shape
  Circle(float)
  Rect(float, float)
end

fn area(s: Shape): float
  match s
    Circle(r) => r
  end
end
```

An arm no value can reach is the warning `W0001`; `kachel check` still exits 0.

```kachel error=W0001
pub fn main()
  let n = 1
  match n
    _ => print(0)
    1 => print(1)
  end
end
```

A `let` binds a pattern that must match every value: a refutable one such as `Some(x)` needs `match` (`E0402`). A
variant pattern gives one sub-pattern per payload field (`E0403`).

## Constraints, comparisons and show

There are no user-defined type classes. A type variable carries the constraints `num` (`+ - * / %`, unary `-`), `eq`
(`== !=`), `ord` (`< <= > >=`) and `hash` (`Map` keys), derived from the operators. Every type has `show`. A function
type shows its constraints after `where`: `fn(a, a) -> a where ord a`.

`eq` and `ord` follow a value's structure: tuples compare items in order, enums by variant declaration order, then
payloads. A record has `==` but no `<`, and so has `()`. Comparing functions is `E0316`, also inside a record or enum; a
comparison whose type is not known yet is ambiguous (`E0317`, as in `None == None`).

Floats follow IEEE 754 for `==`: `NaN` is unequal to itself (also inside tuples, records and variants), and
`0.0 == -0.0`. For `<` and the other orders, `-0.0` is below `0.0`, every NaN is above every other float (`+inf`
included) and equal to every other NaN (ADR 0015 refines SPEC 6.5).

```kachel run
fn larger(a, b)
  if a > b then a else b end
end

enum Tree
  Leaf
  Node(left: Tree, value: string, right: Tree)
end

pub fn main()
  print(larger(3, 7))
  print(larger("pear", "apple"))
  print([larger(false, true), (1, "a") < (1, "b"), {x = 1, y = 2} == {y = 2, x = 1}, Leaf < Node(Leaf, "a", Leaf)])
  let nan = 0.0 / 0.0
  print([nan == nan, 1.0 < nan])
end
```

```output
7
pear
[true, true, true, true]
[false, true]
```

```kachel error=E0310,E0316
fn inc(x: int): int
  x + 1
end

pub fn main()
  print({x = 1} < {x = 2})
  print(inc == inc)
end
```

`show` writes an `int` in decimal, a `float` as `print` does, `true`/`false`, and `()`. A string is shown bare at the
top level, and in double quotes with `\n`, `\t`, `\\` and `\"` escaped inside a tuple, record or variant. A tuple is
`(1, "a")`, a record `{x = 1.0, y = 2.0}` in label order, a variant `Some(1)` or `None`, a function `<fn>`.

## Annotations, aliases and `kachel annotate`

Parameters, return types, `let`, `var` and lambda parameters may carry a type. An annotation is checked when present and
never required; a missing one is never a warning, but `pub` functions should have one. Types: `int`, `float`, `bool`,
`string`, `()`, `(int, string)`, `{x: float, y: float}`, open `{x: float | r}`, `fn(int) -> int`, `Option[int]`,
`shapes.Shape`, aliases and type variables `a`.

```kachel run
type Point = {x: float, y: float}
type Pair[a] = (a, a)

fn norm2(p: Point): float
  p.x * p.x + p.y * p.y
end

fn larger(a: a, b: a): a where ord a
  if a > b then a else b end
end

fn wrap(n: int, x: a): string
  if n == 0 then show(x) else wrap(n - 1, (x, n)) end
end

pub fn main()
  let p: Point = {x = 3.0, y = 4.0}
  print(norm2(p))
  let pair: Pair[int] = (1, 2)
  print(larger(3, 7))
  print(wrap(1, "s"))
end
```

```output
25.0
7
("s", 1)
```

A lower-case type variable in an annotation belongs to its top-level item and is rigid there: the body may not use it as
one particular type. A fully annotated function has its declared type before inference, so it may call itself at another
type (`wrap`); without the annotations `wrap` is an infinite type.

```kachel error=E0318
fn first(x: a): a
  1
end
```

A rigid variable is not compared or added unless its `where` clause says so (`E0319`):

```kachel error=E0319
fn max2(a: a, b: a): a
  if a > b then a else b end
end
```

A local `let` with a lower-case variable in its annotation shares the variable with the item: `let f: fn(a) -> a`
makes `f` rigid in its function. Annotate the function instead.

**Aliases.** `type Name[params] = type` names a type; it is structural (`Point` is the record it stands for). `pub type`
exports it as `pkg.Point`; messages print the alias name when the annotation wrote it. An alias cannot refer to itself,
directly or through others (`E0216`); recursive data is an enum.

**`kachel annotate PATH [--pub] [--dry-run] [--json]`** adds the inferred signature to each function without one
(existing annotations stay; variables are `a`, `b`, ..., rows `r`, `r2`, ...). A package with errors is not changed;
`--pub` only touches `pub` functions; `--dry-run --json` lists the edits without writing. `kachel fmt PATH` formats code.

## Arrays, ranges, maps and `for`

`[a]` is an array (`[1, 2, 3]`, or `[]` with its element type from use). `xs[i]` is the element at the 0-based index
`i`; an index outside `0..len(xs)` panics with `E0503`. Built-ins: `len(xs)`, `append(xs, v)` (a new array),
`range(a, b)` (the ints `a` up to `b`, excluding `b`). Arrays compare with `==`, order lexicographically with `<`, are
hashable when their elements are, and show as `[1, 2]`. A `Range` compares with `==` only; it shows as `range(0, 3)`.

`Map[k, v]` maps keys to values; keys need `hash` (a `float` key is `E0310`). Build one with `std/map`; there is no
literal. Maps are equal when their keys and values match, in any order; they are not ordered. A map shows as
`map{1: "a", 2: "b"}` and keeps insertion order (an update keeps the place; remove and insert moves the key last).

`for pattern in e do ... end` runs the body per element: an array its elements, a `Range` its ints, a `Map[k, v]` the
pairs `(k, v)` in insertion order. `break` and `continue` work as in `while`; the pattern is irrefutable. An iterable of
unknown type is taken as an array; any other non-iterable is `E0320`. A `var` can be assigned through indexes and fields
(`grid[y][x] = 0`, `r.items[0] += 1`); assigning below a `let` is `E0203`.

```kachel run
import "std/array"
import "std/map"

pub fn main()
  let xs = [10, 20, 30]
  print([xs[1], len(append(xs, 40))])
  for x in range(0, 5) do
    if x == 1 then continue end
    if x == 3 then break end
    print(x)
  end
  var m = map.from([("b", 2)])
  m = map.insert(m, "a", 1)
  for (k, v) in m do
    print(k)
  end
  print(m)
  var grid = [[0, 0], [0, 0]]
  grid[1][0] = 7
  print(grid)
end
```

```output
[20, 4]
0
2
b
a
map{"b": 2, "a": 1}
[[0, 0], [7, 0]]
```

```kachel error=E0203,E0320
pub fn main()
  let xs = [1]
  xs[0] = 2
  for x in 3 do
    print(x)
  end
end
```
## Option, Result, pipes, panics and tests

`try e` takes the value out of an `Option` or `Result`; on `None` or `Err(x)` the enclosing function returns it at once.
The function must return `Option[b]` or `Result[b, E]` with the same `E` (else `E0322`); top-level `let` and `test`
blocks are not functions, so `try` is `E0322` there too.

`x |> f(a)` is `f(x, a)`; `x |> e` for other `e` is `e(x)`. `|>` binds loosest: `2 + 3 |> add(1)` is `add(2 + 3, 1)`.
A parenthesised call is not a call: `x |> (f(a))` is `(f(a))(x)`. A wrong piped value is reported at its left side.

```kachel run
import "std/array"

fn half(n: int): Option[int]
  if n % 2 == 0 then Some(n / 2) else None end
end

fn quarter(n: int): Option[int]
  let h = try half(n)
  Some(try half(h))
end

fn add(a: int, b: int): int
  a + b
end

pub fn main()
  print([quarter(8), quarter(6)])
  [1, 3] |> array.insert(1, 2) |> array.set(0, 9) |> print
  print(2 + 3 |> add(1))
end
```

```output
[Some(2), None]
[9, 2, 3]
6
```

`assert(cond)` panics with `E0504` (`assertion failed: cond`) when `cond` is false; `panic(msg)` panics with `E0505`.
A panic stops `kachel run` with exit code 101; `--json` prints one line of JSON with code, message, location and stack.

A `test "name" ... end` block is not a function. `kachel test [--json] [--filter TEXT] [PATH]` runs each test whose name
contains `TEXT`, alone, with its output captured; it prints `PASS`/`FAIL name` and `N passed, M failed`, and exits 1 on
failure. `--json` gives
`{"tests": [{"name", "file", "span", "status", "duration_ms", "panic", "output"}], "passed", "failed"}`.

```kachel check
fn double(n: int): int n * 2 end

test "doubles two"
  assert(double(2) == 4)
end
```

## Standard library

`import "std/NAME"` and call `NAME.f(...)`; built-ins need none. Each function takes its subject first, so
`xs |> array.map(f)` works. String indexes and lengths count Unicode scalar values (`std/str` `len` is for strings, the
built-in `len` for arrays). `where` gives a type variable's constraint. Panics: `slice` (E0503) for a range out of
bounds or `start > end`; `unwrap` of `None` or `Err` (E0505); `abs` of the smallest int (E0501). Wrapping functions
never panic.

`sort(xs: [a]): [a] where ord a` and `min(a, b)`, `max(a, b): a where ord a` are built-ins; with vectors they work per component (`kachel doc guide vectors`).
Reference: `kachel doc std/str`, `std/math`, `std/array`, `std/map`, `std/option`, `std/result`, `std/color`, `kachel/material` and `std/fuzzy`'s `search(list, query, texts)` (ADR 0112; `kachel doc guide fuzzy`), `std/time`'s `current()`, `between(a, b)` and `plus(t, d)` (ADR 0107), `kachel/audio` (ADR 0113, #287, #288): `connected()`, the sources `outputs()`, `microphones()` and `streams()`, and `output()` and `microphone()` (`Option[Device]`, the default); `Device` and `Stream` are records; the actions `set_volume(id, volume)`, `set_muted(id, muted)` and `set_default(id)` (`Result[(), string]`, E0510 in a binding; `kachel doc guide audio`), `kachel/brightness` (ADR 0114, #291): `displays()` and `display()` (`Display` is a record with `name`, `value` from 0.0 to 1.0 and `levels`), and the action `set(name, value, callback)` (E0510 in a binding; its callback runs once with `Result[(), string]`; `kachel doc guide brightness`), `kachel/clipboard` (ADR 0115, #292): `entries()` is the source of the history, newest first (`Entry` is a record with `id`, `kind` (`Text` or `Picture`), `size`, `text`, `width`, `height` and `preview`, an `Option[Bytes]`), and the actions `put(id)`, `remove(id)`, `clear()` and `set_limits(limits)` (E0510 in a binding; `kachel doc guide clipboard`), and `kachel/apps` (ADR 0112, #285): `list()` is the source of the installed programs (`App` with `id`, `name`, `icon`, `terminal`, `actions`, and more), `start(id, terminal)` and `start_action(id, action, terminal)` are actions (E0510 in a binding; `kachel doc guide apps`); `kachel/icons` (ADR 0106): `find(name, size, scale)` is the file of an icon, `set_theme` an action (E0510 in a binding); `icons.pixels`, `icons.png` and `icons.broken` make pictures from raw pixels, a PNG or a reason, which `Image` takes as `Bytes` (`kachel doc guide icons`). `kachel/notifications` (ADR 0103): `start(options)` an action in `main`, `defaults()`, the sources `shown()`, `history()`, `do_not_disturb()` and `waiting(id)`, and the actions `hold`, `release`, `dismiss`, `dismiss_all`, `invoke`, `set_do_not_disturb`; `Verdict` (`Show`, `Keep`, `Drop`) is what a rule returns. `kachel/shell`'s `activation_token(f)` (ADR 0103) is an action: `f` gets `Some(token)` or `None` later, as a handler; only a click, key, drag, edit or submit handler gets a token. `kachel/calls` (ADR 0111): `offer(target, name, f)` is an action in `main` (E0510 in a binding) that offers `f` to `kachel call`; its parameters are `string`, `int`, `float` or `bool`, its result `()`, one of them or `Result[r, string]` (E0349, E0350; `kachel doc guide calls`).

## Components, elements and kachel render

A `component` is a function from a closed props record to an `Element` (ADR 0022). `Name { ... }` builds one, a
built-in one or one of the package; an imported `pub` one is `pkg.Name { ... }`. A named entry sets a prop
(`name = value`, or `name` alone); other entries are children. The props record has no type annotations (`{text: string}` is `E0101`). `Element` has no `==` and no ordering.

```kachel check
component Label({text = "default", color = #00ff00, size = 20px})
  Text { text, color, size }
end

component Greeting({name = "world"})
  Row { gap = 6px, Text { text = "Hello" }, Label { text = name } }
end
```

Children may be control flow: `if`, `match` (no commas between arms), `for ... key k` (a `for` places one element per item). A call giving an element is made
again when an argument changes, or the function when it is a value (`page.body()`); a component body that is an `if` or `match` follows its state (ADR 0108). The key is
required (`E0112`), `eq` and `hash`, and unique (`E0508` at run time). A property inside control flow is `E0113`.

A `for` pattern that destructures the item binds each name as a derived value, as in `for (i, w) in rows key i` and
`for {id, name} in rows key id` (the key closure gets the whole item). A kept item keeps its instances and `state` when
its value changes; only readers of changed names rerun. Unbound names are not made (ADR 0028, amendment).

```kachel check
component Tabs({names = ["a", "b"], on = 1})
  Row {
    gap = 4px,
    if on == 1 then
      Text { text = "first" },
    else
      Text { text = "other" },
    end,
    for n in names key n do
      Text { text = n },
    end,
    match on
      1 => Text { text = "one" }
      _ => Text { text = "more" }
    end,
  }
end
```

| Element | Props besides the common ones | Children |
|---|---|---|
| `Text` | `text: string` (required) | none |
| `Row`, `Column` | `gap`, `justify`, `align`, `wrap` | any, in a line |
| `Box` | as `Row` | any, in a column; `place`, `x` and `y` place one freely |
| `Scroll` | as `Row`, `horizontal`, `bar_width`, `bar_color` | any, in a column or a row; it shows a part of them (`surfaces` guide) |
| `TextField` | `text: string` and `on_change: fn(string)` (required), `on_submit`, `placeholder`, `autofocus`, `secret` (ADR 0119), `placeholder_color`, `cursor_color`, `selection_color`; as `Text`, without `on_click`, `on_drag`, `on_right_click`, `on_middle_click` and `on_wheel` | none; one line, `on_change` gives each edit |
| `Popup`, `Panel`, `Window` | the `surfaces` guide; `Window`: `on_close: fn()` (required), `title`, `app_id` | any, a surface of its own |

Every element takes these optional props (exceptions above): `on_click`, `on_right_click`, `on_middle_click`, `on_wheel`, `on_hover`, `on_drag`, `on_key`, `on_load`, `id`, `focusable` (Tab
reaches it; default: it has `on_click`), `in_view` (ADR 0100); spacing, sizes, flex; the inherited `color`, `size`, `weight`, `font`; `paint`, `radius`,
`opacity`, transforms; the blocks `hover`, `focused`, `pressed`, `starting`, `exiting`. A button is a component on `Box`. An `id`
is unique in a surface (W0015); an unknown prop is `E0306`. Looks: `kachel doc guide styles` (`Shader`, `Image`, `effect`, `font`).
A shader is a Kachel function, `Shader(gloss, {strength = 0.6})` (ADR 0083; `fn gloss(input, p)` returns a `Vec4`; E0345 and
E0346 refuse what the GPU lacks), or a WGSL file, `Shader("gloss.wgsl")`.

`value ~ motion` makes the shown value glide to each new value: `width = if open then 200px else 40px end ~ Bouncy` (the
`motion` guide). It stands only at a property, an entry of a block or an argument of a paint (`E0327`).

```kachel check
component Chip({text, active = false, on_click})
  Box {
    on_click, padding = 6px, radius = 4px, paint = [Fill(if active then #5e81ac else #333333 end)] ~ Ease(150ms),
    hover = { paint = [Fill(#4c566a)] },
    Text { text, color = #ffffff },
  }
end
```

A component that panics while built shows an `Error` node (ADR 0023). `kachel render` draws one to a PNG (`tools` guide).

## State, derived values and bindings

A component body may declare `state` and `derived` (ADR 0024): a `state` is written by a lambda of the body (an `on_click`,
say), a `derived` value is computed and read-only. Both are statements directly in the body (`E0325`); the body itself
cannot write a state (`E0326`), and a lambda that writes one while a binding or a `for` key is computed fails with `E0510`.

```kachel check
component Counter({start = 0})
  state count = start
  derived doubled = count * 2
  Column {
    Text { text = "{count} x 2 = {doubled}" },
    Text { text = "up", on_click = fn() count = count + 1 end },
  }
end
```

**Package state** (ADR 0090): `state` and `derived` at the top level, with `pub`, package or `local` visibility; every
package that sees the name reads it, only its own package writes it, from its functions (`E0347`). A top-level `let` cannot
read it (`E0348`: use `derived`), a shader cannot (`E0346`), and the type must be known (`E0317`). Each `test` starts fresh.

```kachel check
pub state dark = true
pub derived name = if dark then "dark" else "light" end
pub fn toggle() dark = not dark end
```

Every element prop is a binding: re-evaluated when what it reads changes; only what it feeds updates. `if`, `match` and
`for` follow their selector and items: a branch is rebuilt on selection change; a `for` keeps unchanged items' instances.

`kachel render PATH --component NAME --state PATH.NAME=JSON` sets a `state` before the render; the path is the root
component, then instances (`Counter/Badge[0]`) or a package (`theme`, `main`). Missing: `E0008`; wrong type: `E0006`.

## Calls, the stack limit and limits

**Tail calls** do not grow the stack, on either backend, also when the callee is a function value (`f(x)` for a
parameter `f`). A tail call is one in the body of a function, the tail of a block, an `if` branch, a `match` arm, a
`return` operand or `x |> f(...)` there; calls in loops, operands, arguments, conditions and `try` are not. A tail call
replaces its caller's frame, which is then not in a trace.

**The stack limit.** Other calls nest up to 20 000 frames; a deeper call panics with `E0506` (`stack overflow (depth 20000)`),
exit code 101, and the trace shows the first and the last frames.

**Limits.** The JIT compiles the language except two constructs. A run without `--backend` takes a program with one of them
on the interpreter, which prints the same output, and says so with the warning `W0011` on stderr at the construct: a dynamic
function (a function with polymorphic recursion) used as a value, a component or a root; and a let-polymorphic local function
that a lambda captures. A shell reloaded without the construct goes back to the JIT.
