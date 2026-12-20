<!--
Code blocks in this file are checked by crates/kachel-cli/tests/language_md.rs.
- A fenced block with the info string `kachel check` must check with no diagnostics.
- A fenced block with the info string `kachel error=CODE,CODE` must produce exactly these diagnostic codes.
- A fenced block with the info string `kachel run` is run on the JIT, the default backend, and on the interpreter (ADR 0048,
  ADR 0059) and must exit 0 with the same output both times. It must be followed directly by a fenced block with the info string `output`, which
  holds the exact expected stdout.
- A `kachel` block with any other mode fails the check. Other info strings (sh, text, json, output) are not checked.
-->

# Kachel language reference

The compact reference for Kachel: what the compiler accepts today.

**Diagnostics.** Every diagnostic has a stable code, a span (1-based lines, Unicode-scalar columns), labels and
notes; some carry machine-applicable fixes. `kachel check --json` reports all errors of a project in one run.
`kachel explain CODE` gives the rule behind a code with a wrong and a corrected example. Code ranges: `E00xx`
driver (files, usage), `E01xx` syntax, `E02xx` names and packages, `E03xx` types, `E04xx` patterns, `E05xx`
panics at run time, `W0xxx` warnings (they do not stop the program).

## Functions, values and operators

A function is `fn NAME(PARAMS) [: TYPE] ... end`; without a result type it returns `()`. `pub fn main()` is run by
`kachel run`. `if`, `match` and blocks are expressions: a block (`do ... end`) has the value of its last expression,
or `()` if it ends in a statement. An `if` without `else` has type `()`.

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
  print(sign)
  print(doubled)
end
```

```output
55
true
-1
-7
```

Integers are `int` (64-bit signed): `42`, `1_000`, `0xff`, `0b1010`. Operators are `+ - * / %` and unary `-`; `/`
truncates toward zero and `%` has the sign of the dividend. Comparisons `== != < <= > >=` need values of one type. `and`, `or` and
`not` work on `bool` and short-circuit. `print` writes a value and a newline. `return` leaves the function (in functions
only).

Integer overflow (`E0501`) and division by zero (`E0502`) panic at run time: earlier output stays on stdout, the panic
goes to stderr with location and stack, exit code 101 (`--json`: see Option, Result, pipes, panics and tests).

Line rules: a line that starts with `(`, `[` or `-` begins a new statement (or a new `match` arm) and never continues
the expression above it, so `a` on one line and `- b` on the next are two statements. A `-` at the end of a line
continues on the next line (`a -` newline `b` is one subtraction).

```kachel run
pub fn main()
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
5
3
```

## Floats and strings

A `float` is an IEEE 754 double: `1.0`, `1e-3`, `2.5e10`. A float literal has a digit after its dot or an exponent,
so `1.` is an error. Float arithmetic never panics: division by zero gives `inf` or `NaN`. `int` and `float` are
never converted implicitly; the fix is `1.0`:

```kachel error=E0301
pub fn main()
  print(1 + 1.0)
end
```

A `string` is written `"..."` on one line. Its escapes are `\n`, `\t`, `\\`, `\"`, `\{` (a literal brace) and
`\u{HEX}`. `{expr}` inside a string is replaced by the value of `expr`. `..` joins two strings; `+` does not.
There are no raw strings: a regex backslash is doubled (`"\\d"`) and a literal `{` is `\{`.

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

`float(i)` and `int(f)` convert between the numeric types; `int(f)` panics (`E0507`) for NaN or a value outside
`int`. `show(x)` gives the text of any value; interpolation uses it.

## Units and colors

`8px` is a `Length` (pixels, a float), `200ms` and `2s` a `Duration` (whole milliseconds, an int), and `#rrggbb` or
`#rrggbbaa` a `Color`. A unit follows its number with no space (`3em` is `E0109`); `1.5ms` is `E0110` and `#fff` is
`E0111`. `Length` and `Duration` are `num` (`2px * 3px` is fine), but units never mix with other types. `px(f)` and
`ms(i)` make them; `float` takes an int, a `Length` or a `Duration`.

```kachel run
pub fn main()
  let gap: Length = 8px
  print(show(gap - 1.5px))
  print(show(1.5s + 200ms))
  print(show(float(gap)))
end
```

```output
6.5px
1700ms
8.0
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

A lambda is `fn(PARAMS) [: TYPE] ... end`; its type is written `fn(int, string) -> bool`. It captures the names around
it when it is created: a captured `var` keeps the value it had then. A lambda cannot assign to a captured variable
(`E0206`); it can assign to its own `var`s. A function value prints as `<fn>`.

```kachel run
fn adder(n: int): fn(int) -> int
  fn(x: int): int
    x + n
  end
end

pub fn main()
  let add3 = adder(3)
  var total = 10
  let show_total = fn() total end
  total = 20
  print(add3(1))
  print(show_total())
  print(total)
end
```

```output
4
10
20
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

Functions and `let`s whose value is a lambda or a literal are polymorphic: each use gets its own copy of the type.
A `let` whose value is anything else (a call, a name) and a `var` are not generalised: their type is fixed by first
use. A parameter has one type in its body. Top-level functions may be declared in any order and call each other.

```kachel run
fn id(x) x end

fn is_even(n)
  if n == 0 then true else is_odd(n - 1) end
end

fn is_odd(n)
  if n == 0 then false else is_even(n - 1) end
end

pub fn main()
  print(id(1))
  print(id("a"))
  print(is_even(4))
end
```

```output
1
a
true
```

A type that would contain itself (`fn self_apply(x) x(x) end`) is `E0311`. The type of `fn add(a, b) a + b end` prints
as `fn(a, a) -> a where num a` (see Constraints).

## Packages

A package is a directory; its `.kl` files share one namespace (no import needed between them, in any order). A single
file is its own package. `kachel check DIR` checks all packages below `DIR`; `kachel run DIR` runs its `pub fn main()`.

An item is `pub` (importers can use it), unmodified (the whole package can use it), or `local` (only its file; another
file gets `E0209`). Using a non-`pub` item of another package is `E0208`; an item name used twice is `E0202`. A `---`
comment above an item is its doc comment (`query symbols` shows it).

`import "PATH"` binds the last segment of PATH; `import "PATH" as NAME` binds NAME. Access is always qualified
(`NAME.item`); imports are top-level and visible in their file only, and a local of the same name shadows one. `std/...`
is the standard library; other paths are relative to the project root (the command-line directory, or the file's
directory). An unknown path is `E0207`, an import cycle `E0205`, a name imported twice in one file `E0212`.

An unqualified import is `E0201`, a missing item is `E0210`, and an import used as a value, or `.` after a local, is
`E0211`:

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

A tuple is `(a, b)` with two or more items; `()` is the unit value, `(x)` only groups, `(x,)` is `E0108`. A record is
`{x = 1.0, y = 2.0}`; `{x}` is `{x = x}`. Fields print alphabetically; `e.x` reads one. A record type is structural: a
function reading `p.x` takes any record with that field (its type prints with a row variable, `{x: float | r}`). A
record literal is closed (`E0312` for a missing field); a label appears once (`E0313`). `{e with x = v}` copies `e` with
a field replaced (`E0314` if it is missing or changes type). In a `var`, `r.x = v` and `r.x += v` set a field (on a `let`:
`E0203`). `let` destructures: `let (a, b) = pair`, `let {x, y = yy} = p`.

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

An enum lists variants with optional positional payloads; its parameters are lower-case names (`enum Tree[a]`). A
payload-less variant is a value, a variant with payload a function. Enums are nominal and may be recursive; `Tree[int]`
needs the right number of arguments (`E0315`), and an unknown type name is `E0215`. A bare variant name must be unique
in its package (`E0213`; fix: `Tree.Leaf`). `Enum.Variant` names a variant of that enum (`E0214` if none).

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

pub fn main()
  print(Circle(1.0))
  print(Dot)
  print(Rect(2.0, 3.0))
  let t = Node(Leaf, 1, Node(Leaf, 2, Leaf))
  print(size(t))
end
```

```output
Circle(1.0)
Dot
Rect(2.0, 3.0)
2
```

`Option[a]` (`Some`, `None`) and `Result[a, e]` (`Ok`, `Err`) are in the prelude, visible without import; a variant of
your own package shadows a prelude variant of the same name.

`match` gives the value of the first arm that matches. An arm is a pattern, an optional `if` guard and `=>` with one
expression; patterns are `_`, a name (binds), an int (`-1` too), string or bool literal, a tuple, a record, or a variant
with sub-patterns (a float literal is `E0404`). All arms have one type. The match must cover every value (`E0401`, with a
missing value such as `Rect(_, _)`); infinite types need a `_` or name arm, and guarded arms do not count.

```kachel run
fn classify(n: int): string
  match n
    x if x > 0 => "positive"
    _ if n < 0 => "negative"
    _ => "zero"
  end
end

pub fn main()
  print(classify(5))
  print(classify(-1))
  print(classify(0))
end
```

```output
positive
negative
zero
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

A negative int literal is a pattern. An int match needs a `_` or name arm, since int literals never cover `int`:

```kachel run
fn sign(n: int): string
  match n
    -1 => "minus one"
    _ => "other"
  end
end

pub fn main()
  print(sign(-1))
  print(sign(2))
end
```

```output
minus one
other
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
(`== !=`), `ord` (`< <= > >=`) and `hash` (keys of a `Map`), derived from the operators. Every type has `show`. A
function type shows its constraints after `where`, as in `fn(a, a) -> a where ord a`.

`eq` and `ord` follow the structure of a value: tuples compare items in order, enums by declaration order of variants
and then payloads. A record has `==` but no `<`, and so has `()`. Comparing two functions is `E0316`, also inside a
record or enum; a comparison whose type is not known yet is ambiguous (`E0317`, as in `None == None`).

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
  print(larger(false, true))
  print((1, "a") < (1, "b"))
  print({x = 1, y = 2} == {y = 2, x = 1})
  print(Leaf < Node(Leaf, "a", Leaf))
end
```

```output
7
pear
true
true
true
true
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

Floats follow IEEE 754 for `==`: `NaN` is not equal to itself, also inside a tuple, record or variant, and `0.0 == -0.0`.
For `<` and the other orders, `-0.0` is below `0.0`, and every NaN is above every other float, `+inf` included, and
equal to every other NaN (ADR 0015 refines SPEC 6.5).

```kachel run
pub fn main()
  let nan = 0.0 / 0.0
  print(nan == nan)
  print(1.0 < nan)
end
```

```output
false
true
```

`show` writes an `int` in decimal, a `float` as `print` does, `true`/`false`, and `()`. A string is shown bare at the
top level, and in double quotes with `\n`, `\t`, `\\` and `\"` escaped inside a tuple, record or variant. A tuple is
`(1, "a")`, a record `{x = 1.0, y = 2.0}` in label order, a variant `Some(1)` or `None`, a function `<fn>`.

## Annotations, aliases and `kachel annotate`

Parameters, return types, `let`, `var` and lambda parameters may carry a type. An annotation is checked when present and
never required, and a missing one is never a warning; `pub` functions should have one, as other packages read it. Types:
`int`, `float`, `bool`, `string`, `()`, tuples `(int, string)`, records `{x: float, y: float}`, open records
`{x: float | r}`, functions `fn(int) -> int`, enums `Option[int]`, `shapes.Shape`, aliases and type variables `a`.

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

A lower-case type variable in an annotation belongs to the top-level item containing it and is rigid there: the body may
not use it as a particular type. A function whose parameters and return type are all annotated has its declared type
before inference, so it may call itself at another type (`wrap`); without the annotations `wrap` is an infinite type.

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

**Aliases.** `type Name[params] = type` names a type; it is structural (`Point` is the record it stands for), and
`pub type` exports it as `pkg.Point`. Messages print the alias name when the annotation wrote it. An alias cannot refer
to itself, directly or through others (`E0216`); recursive data is an enum.

**`kachel annotate PATH [--pub] [--dry-run] [--json]`** adds the inferred signature to each function lacking one (existing
annotations stay; variables are `a`, `b`, ..., rows `r`, `r2`, ...). A package with errors is not changed; `--pub` only
touches `pub` functions; `--dry-run --json` lists the edits without writing.

## Arrays, ranges, maps and `for`

`[a]` is an array (`[1, 2, 3]`, or `[]` whose element type comes from its use). `xs[i]` is the element at the 0-based
index `i`; an index outside `0..len(xs)` panics with `E0503`. Built-ins: `len(xs)`, `append(xs, v)` (a new array), and
`range(a, b)`: the ints `a` to `b`, excluding `b`. Arrays compare with `==`, order lexicographically with `<`, are
hashable when their elements are, and show as `[1, 2]`. A `Range` compares with `==` only; it shows as `range(0, 3)`.

`Map[k, v]` maps keys to values; keys need `hash` (a `float` key is `E0310`). Build one with `std/map`; there is no
literal. Maps are equal when their keys and values match, in any order; they are not ordered. A map shows as
`map{1: "a", 2: "b"}` and keeps insertion order (an update keeps the place; remove and insert moves the key last).

`for pattern in e do ... end` runs the body for each element: an array its elements, a `Range` its ints, a `Map[k, v]`
the pairs `(k, v)` in insertion order. `break` and `continue` work as in `while`; the pattern is irrefutable. An
iterable of unknown type is taken as an array; any other non-iterable is `E0320`.

A `var` can be assigned through indexes and fields (`grid[y][x] = 0`, `r.items[0] += 1`); assigning below a `let` is
`E0203`.

```kachel run
import "std/array"
import "std/map"

pub fn main()
  let xs = [10, 20, 30]
  print(xs[1])
  print(len(append(xs, 40)))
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
20
4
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

```kachel run
fn half(n: int): Option[int]
  if n % 2 == 0 then Some(n / 2) else None end
end

fn quarter(n: int): Option[int]
  let h = try half(n)
  Some(try half(h))
end

pub fn main()
  print(quarter(8))
  print(quarter(6))
end
```

```output
Some(2)
None
```

`x |> f(a)` is `f(x, a)`; `x |> e` for other `e` is `e(x)`. `|>` binds loosest: `2 + 3 |> add(1)` is `add(2 + 3, 1)`.
A parenthesised call is not a call: `x |> (f(a))` is `(f(a))(x)`. A wrong piped value is reported at its left side.

```kachel run
import "std/array"

fn add(a: int, b: int): int
  a + b
end

pub fn main()
  [1, 3] |> array.insert(1, 2) |> array.set(0, 9) |> print
  print(2 + 3 |> add(1))
end
```

```output
[9, 2, 3]
6
```

`assert(cond)` panics with `E0504` (`assertion failed: cond`) when `cond` is false; `panic(msg)` panics with `E0505`.
A panic stops `kachel run` with exit code 101; `--json` prints one line of JSON with code, message, location and stack.

```kachel check
fn down(n: int): int
  if n == 0 then 0 else down(n - 1) end
end
```

A `test "name" ... end` block is not a function. `kachel test [--json] [--filter TEXT] [PATH]` runs each test whose name
contains `TEXT`, alone, with its output captured; it prints `PASS`/`FAIL name` and `N passed, M failed`, and exits 1 when
a test fails. `--json` gives `{"tests": [{"name", "file", "span", "status", "duration_ms", "panic", "output"}], "passed",
"failed"}`.

```kachel check
fn double(n: int): int
  n * 2
end

test "doubles two"
  assert(double(2) == 4)
end
```

## Standard library

`import "std/NAME"` and call `NAME.f(...)`. Built-ins need no import. Each function takes its subject first, so
`xs |> array.map(f)` works. String indexes and lengths count Unicode scalar values (`std/str` has `len` for strings; the
built-in `len` is for arrays). `where` names the constraint of a type variable. Each line is one module's functions.
Panics: `slice` (E0503) for a range out of bounds or `start > end`; `unwrap` of `None` or `Err` (E0505); `abs` of the
smallest int (E0501). Wrapping functions never panic.

```text
built-ins   sort(xs: [a]): [a] where ord a; min(a, b), max(a, b): a where ord a
std/str     len, is_empty(s), contains(s, sub), starts_with(s, p), ends_with(s, p): bool;
            find(s, sub): Option[int]; slice(s, start: int, end: int): string; split(s, sep), lines(s): [string];
            join(parts: [string], sep): string; trim, trim_start, trim_end, upper, lower(s): string;
            replace(s, from, to), repeat(s, n: int): string; chars(s): [string];
            parse_int(s): Option[int]; parse_float(s): Option[float]
std/math    pi, e, inf, nan: float; sqrt, floor, ceil, round, trunc, fabs, sin, cos, tan, exp, ln, log10(x: float): float;
            pow(x, y: float): float; atan2(y, x: float): float; abs(x: int): int; clamp(x, lo, hi: a): a where ord a;
            is_nan, is_finite(x: float): bool; wrapping_add, wrapping_sub, wrapping_mul(a, b: int): int
std/array   get(xs, i: int): Option[a]; set(xs, i, v): [a] (E0503 out of bounds); insert(xs, i, v): [a] (i may equal
            the length); remove(xs, i): [a] (E0503); repeat(v, n: int): [a]; map(xs, f: fn(a) -> b): [b];
            filter(xs, pred): [a]; fold(xs, init: b, f: fn(b, a) -> b): b; find(xs, pred): Option[a];
            any, all(xs, pred): bool; contains(xs, x): bool where eq a; index_of(xs, x): Option[int] where eq a;
            first, last(xs): Option[a]; reverse(xs): [a]; concat(xs, ys): [a]; slice(xs, start, end): [a];
            take, drop(xs, n: int): [a]; enumerate(xs): [(int, a)]; zip(xs, ys): [(a, b)];
            sort_by(xs, less: fn(a, a) -> bool): [a]; min, max(xs): Option[a] where ord a; sum(xs: [int]): int;
            sum_float(xs: [float]): float
std/map     new(): Map[k, v]; from(pairs: [(k, v)]); get(m, key): Option[v]; get_or(m, key, default: v): v;
            has(m, key): bool; insert(m, key, value): Map[k, v]; remove(m, key): Map[k, v];
            update(m, key, f: fn(Option[v]) -> v): Map[k, v]; len(m): int; keys(m): [k]; values(m): [v];
            entries(m): [(k, v)]. All need `hash k`; the map is the first argument.
std/option  is_some, is_none(o): bool; unwrap(o): a (E0505 on None); unwrap_or(o, default: a): a;
            map(o, f: fn(a) -> b): Option[b]; and_then(o, f: fn(a) -> Option[b]): Option[b];
            or_else(o, f: fn() -> Option[a]): Option[a] (f runs only for None); to_result(o, err: e): Result[a, e]
std/result  is_ok, is_err(r): bool; unwrap(r): a (E0505 on Err); unwrap_or(r, default: a): a;
            map(r, f: fn(a) -> b): Result[b, e]; map_err(r, f: fn(e) -> g): Result[a, g];
            and_then(r, f: fn(a) -> Result[b, e]): Result[b, e]; ok(r): Option[a]; err(r): Option[e]
```

## std/json and serde

`serde` holds for numbers, `bool`, `string`, `()`, `Length`, `Duration`, `Color`, tuples, records, arrays, maps with
string keys and enums; functions, ranges and other map keys do not (`E0310`). `json.encode(v)` is compact JSON.
`json.decode(s): Result[a, string]` takes its type from the expected type, which must be known (`E0323`) and must be a
call (`E0324`). Records are objects; a `None` field is left out; enums are tagged by name (`{"Circle": 1.5}`). A wrong
shape is `Err` with the JSON path (ADR 0020).

```kachel run
import "std/json"

type Item = {id: int, hint: Option[string]}

pub fn main()
  let item: Item = {id = 1, hint = None}
  print(json.encode(item))
  let back: Result[Item, string] = json.decode("\{\"id\": 2}")
  print(back)
end
```

```output
{"id":1}
Ok({hint = None, id = 2})
```

```kachel error=E0310
import "std/json"

fn twice(n: int): int
  n * 2
end

pub fn main()
  print(json.encode(twice))
end
```

## std/re

`std/re` uses the dialect of the Rust `regex` crate (ADR 0021). `Regex` is a built-in type: `==` on it is `E0310`.
A bad pattern gives `Err` with the parser's one-line message. `captures` has `None` for a group that did not take part;
`named` lists only the named groups that did.

```kachel run
import "std/re"
import "std/result"

pub fn main()
  let wifi = result.unwrap(re.compile("^(?P<active>[^:]*):(?P<ssid>[^:]*):(?P<signal>\\d+)"))
  print(re.named(wifi, "yes:Home WiFi:78:WPA2"))
end
```

```output
Some(map{"active": "yes", "ssid": "Home WiFi", "signal": "78"})
```

## Components, elements and kachel render

A `component` is a function from a closed props record to an `Element` (ADR 0022). `Name { ... }` builds an element:
`Text`, `Row`, `Column`, `Box`, `Button` are built in, and a component of the package is one too. A named entry sets a
prop (`name = value`, or `name` alone). Other entries are children; `Row`, `Column` and `Box` take them. `Element` has
no `==` and no ordering. A component of an imported package is `pkg.Name { ... }` if it is `pub`.

```kachel check
component Label({text = "default", color = #00ff00, size = 20px})
  Text { text, color, size }
end

component Greeting({name = "world"})
  Row { spacing = 6px, Text { text = "Hello" }, Label { text = name } }
end
```

Children may be control flow: `if` gives the children of the branch taken, `match` the child of the arm taken (arms are
not separated by commas), and `for ... key k` one set of children per item. The key is required (`E0112`), must be
`eq` and `hash`, and must differ between items (`E0508` at run time). A property inside control flow is `E0113`.

A `for` pattern that destructures the item behaves like a name: `for (i, w) in rows key i` and `for {id, name} in rows key
id` both give each name a derived value of the item (the key closure still gets the whole item). An item whose key is
kept keeps its instances and their `state` when its value changes, and only the bindings that read the changed names
run again. The two forms behave alike; a name the pattern does not bind is not made (ADR 0028, amendment).

```kachel check
component Tabs({names = ["a", "b"], on = 1})
  Row { spacing = 4px,
    if on == 1 then
      Text { text = "first" },
    else
      Text { text = "other" },
    end,
    for n in names key n do
      Button { text = n },
    end,
    match on
      1 => Text { text = "one" }
      _ => Text { text = "more" }
    end,
  }
end
```

| Element | Props (default) | Children |
|---|---|---|
| `Text` | `text: string` (required), `color = #ffffff`, `size = 14px` (≥ 1px) | none |
| `Row` | `spacing = 0px`, `padding = 0px`, `align = Center` | any |
| `Column` | `spacing = 0px`, `padding = 0px`, `align = Start` | any |
| `Box` | `padding = 0px`, `background = #00000000`, `radius = 0px`, `align = Start` | any, stacked, no spacing |
| `Button` | `text: string` (required), `active = false`, `on_click: fn() -> ()` (optional), `color = #ffffff`, `background = #333333`, `active_background = #5e81ac`, `padding = 4px`, `radius = 4px`, `size = 14px` | none |

Every element also takes `width` and `height: Length` (else the size comes from the content; a root fills the surface).
`align` is the cross axis; `Align` is the prelude enum `Start | Center | End`. There is no main-axis alignment: a Row
puts its children one after another. A component that panics while built shows an `Error` node (ADR 0023).

`kachel render PATH --component NAME [--props JSON] --size WxH --out FILE.png [--scale N] [--background COLOR]` draws one
component of the root package to a PNG and writes the scene next to it as `FILE.json`. `--props` is JSON in the
std/json mapping; omitted props take their defaults.

## State, derived values and bindings

A component body may declare `state` and `derived` (ADR 0024). A `state` is written by a lambda of the body (an
`on_click`, say); a `derived` value is computed and read-only. Both are statements directly in a component body
(`E0325`), and the body itself cannot write a state (`E0326`). A lambda that writes a state while an element prop, a
`derived` value or a `for` key is computed fails with `E0510` at run time.

```kachel check
component Counter({start = 0})
  state count = start
  derived doubled = count * 2
  Column {
    Text { text = "{count} x 2 = {doubled}" },
    Button { text = "up", on_click = fn() count = count + 1 end },
  }
end
```

Every element prop is a binding: it is re-evaluated when what it reads changes, and only what it feeds is updated. A
child's prop follows the value its parent gives it. `if`, `match` and `for` follow their selector and items: a branch is
rebuilt when its selection changes, and a `for` keeps the instances of unchanged items.

`kachel render PATH --component NAME --state PATH.NAME=JSON` sets a `state` before the render; the path is the root
component, then child instances (`Counter/Badge[0]`). A missing state or a value of the wrong type is `E0008` or `E0006`.

## Async, sources and std/time

`Async[a]` is `Pending | Done(a)` (prelude), the value of a slow source (SPEC 9.2). A source is opened once per call site and
owner; reading it is tracked like a `state` (ADR 0025).

`Time` is a built-in type: UTC milliseconds since the epoch, shown as RFC 3339.
- `time.now(interval: Duration): Time`: a source aligned to multiples of the interval; zero or less panics (`E0511`).
- `time.format(t: Time, fmt: string): string`: strftime in the zone of `TZ` or `--fake time`; a bad format gives
  `<invalid format>`.
- `time.after(d: Duration, callback: fn() -> ()): ()`: runs the callback once, as a handler; not in a binding (`E0510`).

A run ends when `main` has returned and no timer is pending; a live source keeps it running. `--fake time=FILE` (for
`run` and `render`) replaces the clock with `{"start", "tz", "until"}` (RFC 3339 times, IANA zone; `tz` defaults to UTC,
`until` to start plus 60s); the loop jumps from timer to timer and stops after `until`. A panic in a callback aborts only
that callback and is reported; the exit code is 101.

## Processes (`std/proc`)

A command is an argv array, never a shell string (`["sh", "-c", s]` runs a shell line; SPEC 9.3, ADR 0026).
- `proc.Options = {stdin, env: [(string, string)], cwd}`; `proc.defaults` is empty stdin, no extra env, the current dir.
- `proc.Output = {stdout, stderr, status}`: `status` is the exit code, or `-N` for signal N; a non-zero status is `Ok`.
- `proc.run(argv, opts): Async[Result[Output, string]]`: a source, `Pending` until the process exits.
- `proc.spawn(argv, opts, callback): ()`: an action; the callback runs as a handler; not in a binding (`E0510`).
- `proc.lines(argv, opts, keep): [string]`: the last `keep` stdout lines; an exited process restarts after 1s, doubling
  to 30s. An empty argv panics (`E0512`).
- `Err` texts: `proc: NAME: OS error` (missing program), `proc: empty command`, or non-UTF-8 output.

Under `--fake time` the clock waits while a child runs; children still running at the end are killed.

## kachel/niri

`import "kachel/niri"` is the niri compositor (SPEC 9.4, ADR 0027). Types follow niri's IPC; outputs are in their logical
layout; disabled outputs are not listed.
- `niri.Output = {name, make, model, x, y, width, height, scale}`: `niri.outputs`, by name.
- `niri.Workspace = {id, idx, name: Option[string], output: Option[string], is_active, is_focused, is_urgent,
  active_window_id: Option[int]}`: `niri.workspaces`, by output, then index.
- `niri.Window = {id, title, app_id: Option[string], pid: Option[int], workspace_id: Option[int], is_focused,
  is_floating, is_urgent}`: `niri.windows`, by id; `niri.focused_window: Option[niri.Window]`. These are sources, read
  without parentheses and tracked like a `state`.
- `niri.focus_workspace(id: int): ()` and `niri.focus_window(id: int): ()`: actions; not in a binding (`E0510`).

Without `--fake niri=FILE` the state comes from the niri socket `$NIRI_SOCKET` (ADR 0029): its event stream, and actions
on a connection of their own. Without the variable there is no backend (`W0002`): the sources are empty and actions do
nothing. A lost connection is reported once (`W0004`) and retried after 1s, doubling to 30s; a refused action is
`W0005`; an unusable line is skipped with `W0006`.

`--fake niri=FILE` (for `run` and `render`) gives the state of a file in niri's JSON shapes: `outputs`, `workspaces`,
`windows`, and `events` as `{"after_ms": N, "event": ...}` on the loop's clock (an unknown id is `W0003`). Actions are
recorded with `--fake-log FILE`, one JSON line each, such as `{"FocusWorkspace":{"reference":{"Id":3}}}`.
`kachel render --advance MS` runs the loop for MS ms before the snapshot.

## Shells: `shell.bar` and `--headless`

`import "kachel/shell"` opens surfaces (SPEC 10.6, ADR 0030). `Anchor` is a prelude enum: `Top` or `Bottom`.
- `shell.Options = {output: string, anchor: Anchor, height: Length}`.
- `shell.bar(opts, root: Element): ()`: an action; a bar as wide as the output and `height` tall, its root built in a
  scope of its own. An output that niri does not list gives `W0007`, a height below 1px `W0009`; neither opens a bar. Not in a binding (`E0510`).
- `shell.each_output(f: fn(niri.Output) -> ()): ()`: calls `f` for each output and again when one appears; the surfaces
  opened for an output close when it disappears.
- An open surface keeps the run alive; a finite run needs `--fake time=FILE` with `until`. Without a Wayland display
  `shell.bar` gives `E0016` and no bar, and the run exits with code 1.
- `kachel run DIR` shows the bars on `$WAYLAND_DISPLAY` (layer-shell, ADR 0032); a click runs its `on_click`.
  `kachel run --headless [--snapshot DIR]` renders offscreen: without niri there is one output, `HEADLESS-1`, 1920 by
  1080, and `--snapshot DIR` writes `bar-OUTPUT.png` and `.json` at the end.
- A surface is rendered only when a binding in its tree changed or it opens: an idle shell renders nothing.

The sample shell `examples/bar` (a bar per output with workspaces and a clock) is the reference for a shell project;
`kachel check examples/bar` is clean.

## Inspector (`kachel inspect`)

A shell answers requests on a socket (SPEC 11.2, ADR 0031, ADR 0032), opened with its first surface at
`$XDG_RUNTIME_DIR/kachel/PID.sock` or at `--inspect-socket`. The golden `tests/golden/inspect/sample_bar` is a session of
the sample bar (`examples/bar`): its `cmd` starts the shell, its `steps` file runs the requests one per line.

- `kachel inspect [--socket PATH | --pid PID] METHOD [key=value ...] [--out FILE] [--json]`: without a socket the only
  one in the directory is used (`E0011` if none, `E0012` if several). A value is JSON, else a string.
- `tree [surface=NAME]`: the scene of each open surface, named `bar-OUTPUT`, as an outline.
- `state.get path=P` and `state.set path=P name=N value=JSON`: the `state` and `derived` values of the component at `P`.
- `screenshot surface=NAME [node=P] --out FILE.png`: the frame, or the part a node covers. A node path is `0` (the
  surface root), then child indices: `0/0/2` is the third child of the root's first child.
- `click surface=NAME x=X y=Y` or `node=P`: runs the `on_click` of the topmost node at the point (logical pixels), or of
  the node. A panicking handler has its state writes undone and is reported; its actions stay.
- `fake.log service=niri`: the actions the fake niri recorded so far. `time.advance ms=N`: moves a fake clock (`E0014`
  with a real one). With `--inspect-socket` the fake clock moves only this way, and the run ends when killed.

## Hot reload

A shell reloads when its project changes (SPEC 10.6, ADR 0034). From its first surface on, `kachel run` watches the
`.kl` files and checks them again 100 ms after the last change.
- No errors: `main` runs again in a new generation; a bar on the same output and anchor is the same surface.
- A component keeps its `state` by value if its path (`Bar/Counter`, `[key]` for a `for` item), name and type are
  unchanged: the printed type and every enum the type reaches (its name, its variants and their payload types) must
  match, so an enum that gains or renames a variant resets the states that hold it. Records, arrays, maps and regexes
  are kept. A state whose type reaches an element or a signal starts over. A closure in state is kept on the JIT:
  its code stays loaded while the state holds it, so the closure of the old generation keeps running until the state is
  replaced, even when its function was edited. On the interpreter (see Limits) such a state starts over. Errors keep
  the running version and go to stderr.
- The JIT keeps its compiled code across reloads: a reload compiles only the functions whose keys are new or changed
  (`reload.status` `"compiled"`).
- The fake clock and the fake niri (`--fake`) go on across a reload: the virtual time and the scripted events continue.
- `kachel inspect ... reload.status` gives `{"generation", "pending", "ok", "diagnostics", "ms", "compiled"}` (`ms`: the
  time of the last reload, from the debounce to the start of the new `main`; `compiled`: the instances the last reload
  compiled on the JIT, `null` on the interpreter and before the first reload); both are `null` before the first reload.
  `--no-reload` turns the reload off.

## Inspecting code (`kachel dump`)

`kachel dump PATH --stage=mono|low|clif [--function NAME] [--json]` prints the program after one stage (ADR 0041, ADR 0054):
`mono` the instances of each function with their types, `low` the reference counting plan of each instance (`owned` or
`borrowed` parameters, `dup`, `move`, `borrow`, `drop`, `drop_reuse`, `reuse`, `tail call`), `clif` the Cranelift IR the JIT
makes of it. `--function NAME` shows one function. A construct the JIT refuses is E0017 at `low` and `clif`.

## Calls, the stack limit and limits

**Tail calls** do not grow the stack, on either backend, also when the callee is a function value (`f(x)` for a parameter
`f`). A call in tail position is the body of a function, the tail of a block, an `if` branch, a `match` arm, a `return`
operand or `x |> f(...)` there. Calls in loops, operands, arguments, conditions and `try` are not. A tail call replaces its
caller's frame, which is then not in a trace.

**The stack limit.** Other calls nest up to 20 000 frames; a deeper call panics with `E0506` (`stack overflow (depth 20000)`),
exit code 101, and the trace shows the first and the last frames.

**Limits.** The JIT compiles the language except two constructs. A run without `--backend` takes a program with one of them
on the interpreter, which prints the same output, and says so with the warning `W0011` on stderr at the construct: a dynamic
function (a function with polymorphic recursion) used as a value, a component or a root; and a let-polymorphic local function
that a lambda captures. A shell reloaded without the construct goes back to the JIT.

## Queries (`kachel query`)

`kachel query` answers questions about a project for agents (ADR 0010). The project is the `--root` directory (default:
the current one), analysed even with errors. Positions are `FILE:LINE:COL` (1-based, columns in Unicode scalars).
- `type-at FILE:LINE:COL`: the innermost expression or pattern there, with its type.
- `symbols PATH`: the top-level items, tests and intrinsics under PATH, or of a standard package (`symbols std/option`),
  with kind, visibility, type, span and the `---` doc comment.
- `defs FILE:LINE:COL`: the definition of the name at the position. A record field has no definition.
- `refs FILE:LINE:COL`: the symbol at the position and all its references, its definition included.

Errors: `E0003` (position outside the file), `E0004` (malformed position); a missing file is `E0001`, and a source file
that is not valid UTF-8 or cannot be read is `E0005`.

## Benchmarks (`kachel bench`)

`kachel bench [--json] [--runs n] [--compile-only] PATH` measures each benchmark program at PATH on the JIT (ADR 0056, ADR 0059):
PATH is a program, or a directory of programs whose subdirectories each have a `main`. It reports the compile time and the
min and median of `--runs` runs (default 5). `--compile-only` measures the compile alone, which is
the way to time a program with a shell. No program at PATH is `E0021`. The repo keeps the benchmarks in `bench/`, each with
a C reference `ref.c`.
