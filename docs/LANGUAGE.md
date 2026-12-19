<!--
Code blocks in this file are checked by crates/kachel-cli/tests/language_md.rs.
- A fenced block with the info string `kachel check` must check with no diagnostics.
- A fenced block with the info string `kachel error=CODE,CODE` must produce exactly these diagnostic codes.
- A fenced block with the info string `kachel run` is run and must exit 0. It must be followed directly by a
  fenced block with the info string `output`, which holds the exact expected stdout.
- A `kachel` block with any other mode fails the check. Other info strings (sh, text, json, output) are not checked.
-->

# Kachel language reference

This is the compact reference for Kachel: what the compiler accepts today, in one file small enough for an
agent's context.

**Diagnostics.** Every diagnostic has a stable code, a span (1-based lines, Unicode-scalar columns), labels and
notes; some carry machine-applicable fixes. `kachel check --json` reports all errors of a project in one run.
`kachel explain CODE` gives the rule behind a code with a wrong and a corrected example. Code ranges: `E00xx`
driver (files, usage), `E01xx` syntax, `E02xx` names and packages, `E03xx` types, `E04xx` patterns, `E05xx`
panics at run time, `W0xxx` warnings (they do not stop the program).

## Functions, values and operators

A program is a file of items. A function is `fn NAME(PARAMS) [: TYPE] ... end`. Parameters and the result take
an optional annotation (see Annotations); a function without a result type returns `()`. `pub fn main()` is run by
`kachel run`. `if`, `match` and blocks are expressions. A block (`do ... end`) has the value of its last expression,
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

Integers are `int` (64-bit signed): `42`, `1_000`, `0xff`, `0b1010`. Operators are `+ - * / %` and unary `-`;
`/` truncates toward zero and `%` has the sign of the dividend. Comparisons `== != < <= > >=` need two values of one
type. `and`, `or` and `not` work on `bool` and short-circuit. `print` writes a value and a newline. Arguments
are in parentheses, and their number must match.

`return` leaves the function with a value (or `()`). It can only appear inside a function.

Integer overflow (`E0501`) and division by zero (`E0502`) panic at run time. The output printed so far stays on
stdout; the panic goes to stderr with its location and the call stack, and the exit code is 101. With `--json` the
panic is one line of JSON on stderr (see Option, Result, pipes, panics and tests).

```text
panic[E0502]: division by zero
  at half (divzero.kl:2:3)
  at main (divzero.kl:6:9)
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

```kachel run
pub fn main()
  let n = 3
  print("{n} items: \"ok\" \u{2713} \{n}")
  print("a" .. "b" .. "{n}")
  print(float(3) / 2.0)
  print(int(-2.9))
  print(show(true) .. "!")
end
```

```output
3 items: "ok" ✓ {n}
ab3
1.5
-2
true!
```

```kachel error=E0310
pub fn main()
  print("a" + "b")
end
```

`float(i)` and `int(f)` convert between the numeric types; `int(f)` panics (`E0507`) for NaN or a value outside
`int`. `show(x)` gives the text of any value; interpolation uses it.

## Units and colors

`8px` is a `Length` (pixels, a float), `200ms` and `2s` a `Duration` (whole milliseconds, an int), and `#rrggbb`
or `#rrggbbaa` a `Color`. A unit follows its number with no space (`3em` is `E0109`); `1.5ms` is `E0110` and `#fff`
is `E0111`. `Length` and `Duration` are `num` (`2px * 3px` is fine), but units never mix with other types.
`px(f)` and `ms(i)` make them; `float` takes an int, a `Length` or a `Duration`; `show` prints `2s` or `1500ms`.

```kachel run
pub fn main()
  let gap: Length = 8px
  print(show(gap - 1.5px))
  print(show(1.5s + 200ms))
  print(show(px(2.5) * 2px))
  print(show(float(gap)))
end
```

```output
6.5px
1700ms
5px
8.0
```

```kachel error=E0301
pub fn main()
  print(8px + 200ms)
end
```

## Variables and loops

`var x [: TYPE] = e` declares a mutable local in a function body. `x = e` replaces its value, and `x += e`, `-=`,
`*=`, `/=` apply the operator first. Only a `var` can be assigned (`E0203`); a `var` outside a function is `E0106`.
`while cond do ... end` runs its body while `cond` holds and has type `()`. `break` leaves the innermost loop,
`continue` starts its next round; outside a loop they are `E0105`.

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

A lambda is a function value, `fn(PARAMS) [: TYPE] ... end`, with the same optional annotations as a named function.
Its type is written `fn(int, string) -> bool`. A lambda captures the names around it when it is created: a captured
`var` keeps the value it had then, and later changes on either side do not affect the other. A lambda cannot assign
to a captured variable (`E0206`); it can assign to its own `var`s. A function value prints as `<fn>`.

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
A `let` whose value is anything else (a call, a name) is not generalised, and neither is a `var`: its type is fixed
by its first use. A parameter has one type in its function body. Top-level functions may be declared in any order
and may call each other.

```kachel run
fn id(x) x end

fn is_even(n)
  if n == 0 then true else is_odd(n - 1) end
end

fn is_odd(n)
  if n == 0 then false else is_even(n - 1) end
end

pub fn main()
  let pair = fn(x) x end
  print(id(1))
  print(id("a"))
  print(pair(true))
  print(is_even(4))
end
```

```output
1
a
true
true
```

A type that would contain itself (`fn self_apply(x) x(x) end`) is `E0311`. The type of `fn add(a, b) a + b end`
prints as `fn(a, a) -> a where num a`; the `where` clause is the constraint of the variable (see Constraints).

## Packages

A package is a directory. Its `.kl` files share one namespace: an item of one file is used in the other files
without an import, in any order. A single file given on the command line is a package of its own. `kachel check DIR`
checks every package below `DIR`, and `kachel run DIR` runs the `pub fn main()` of the package in `DIR`.

A top-level item is `pub` (other packages that import this one can use it), has no modifier (the whole package can
use it), or is `local` (only its own file can use it; another file gets `E0209`). Another package's item that is not
`pub` is `E0208`. An item name used twice in a package is `E0202`, also across files. A `---` comment above an item
is its doc comment; `query symbols` shows it.

`import "PATH"` binds the package under the last segment of PATH; `import "PATH" as NAME` binds NAME. Access is
always qualified: `NAME.item`. An import is allowed at the top level only and is visible in its file only. A local
variable with the same name shadows the import. A path that starts with `std/` is a standard package. Any other path
is a directory below the project root (the directory given on the command line, or the directory of the file). An
unknown path is `E0207`, a cycle of imports is `E0205`, and a name imported twice in one file is `E0212`.

```kachel run
import "std/math"

pub fn main()
  print(math.sqrt(16.0))
  print(math.pi)
end
```

```output
4.0
3.141592653589793
```

An imported name used without its qualifier is `E0201`, a missing item is `E0210`, and an import name used as a
value, or `.` after a local, is `E0211`:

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

A tuple is `(a, b)` with two or more items. `()` is the unit value, and `(x)` only groups; `(x,)` is `E0108`.
A tuple prints its items in order, and a string inside a tuple or record is shown in quotes.

```kachel run
pub fn main()
  let pair = (1, "a")
  let (n, s) = pair
  print(pair)
  print((s, n + 1))
end
```

```output
(1, "a")
("a", 2)
```

A record is `{x = 1.0, y = 2.0}`, and `{x}` is short for `{x = x}`. Its fields print in alphabetical order, and
`e.x` reads a field. A record type is structural: a function that reads `p.x` and `p.y` takes any record with those
fields, and its type prints with a row variable `r`, as in `fn({x: float, y: float | r}) -> float`. A record literal is
closed, so reading a field it does not have is `E0312`. A label appears once (`E0313`).

`{e with x = v}` is a copy of `e` with `x` replaced; the field must exist and keep its type (`E0314`). In a `var`
record, `r.x = v` and `r.x += v` replace a field; on a `let` that is `E0203`. A `let` pattern destructures a tuple,
`let (a, b) = pair`, or a record, `let {x, y = yy} = p`, which matches any record with those fields.

```kachel run
fn norm(p)
  p.x * p.x + p.y * p.y
end

pub fn main()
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

An enum lists its variants, each with an optional payload of positional fields. Its type parameters are lower-case
names in brackets: `enum Tree[a]`. A variant without a payload is a value; a variant with one is a function that
builds it. An enum is nominal: two enums with the same shape are different types. A type with parameters is written
`Tree[int]` in an annotation; the number of arguments must match (`E0315`), and an unknown type name is `E0215`.
Enum types can be recursive. A bare variant name must be unique among the enums of its package (otherwise `E0213`;
the fix writes `Tree.Leaf`). `Enum.Variant` names a variant of that enum (`E0214` when it has none), and
`pkg.Variant` names a variant of an imported package.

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
  print(Option.Some(Leaf))
end
```

```output
Circle(1.0)
Dot
Rect(2.0, 3.0)
2
Some(Leaf)
```

`Option[a]` (`Some(a)`, `None`) and `Result[a, e]` (`Ok(a)`, `Err(e)`) are in the prelude, which every package sees
without an import. A variant of your own package shadows a prelude variant of the same name.

`match` tries its arms in order and gives the value of the first one that matches. An arm is a pattern, an optional
`if` guard and `=>` with one expression. A pattern is `_`, a name (which binds the value), an int, string or bool
literal, a tuple, a record, or a variant with a pattern for each payload field. A guard can use the names the pattern
binds. A float literal is not a pattern (`E0404`).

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

Every arm must give the same type. A `match` must cover every value of its scrutinee: an arm without a guard must
cover what it matches, otherwise the program is rejected with `E0401`. The message gives a missing value, such as
`Rect(_, _)`, where `_` stands for any part; when several values are missing, a note lists up to three. A type with
infinitely many values, such as `int` or `string`, needs an arm that is `_` or a name. A guarded arm does not count
towards coverage.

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

An arm that no value can reach is the warning `W0001`; it does not stop the program, and `kachel check` exits with 0.

```kachel error=W0001
pub fn main()
  let n = 1
  match n
    _ => print(0)
    1 => print(1)
  end
end
```

A `let` binds a pattern that must match every value. A pattern that can fail, such as `Some(x)`, needs `match` (`E0402`).
A variant pattern gives one sub-pattern per payload field (`E0403`).

## Constraints, comparisons and show

There are no user-defined type classes. A type variable carries one of the constraints `num`, `eq`, `ord`, `hash` and `serde`;
the compiler derives them from the operators. `num` is `+ - * / %` and unary `-`, `eq` is `==` and `!=`, `ord` is
`< <= > >=`, and `hash` is for the keys of a `Map`. Every type has `show`, so `print`, `show` and interpolation take
any value. A function's type shows its constraints after `where`.

```kachel run
fn larger(a, b)
  if a > b then a else b end
end

pub fn main()
  print(larger(3, 7))
  print(larger("pear", "apple"))
  print(larger(false, true))
end
```

```output
7
pear
true
```

Messages show the constraints of a function's type, as in `fn(a, a) -> a where ord a`.

`eq` and `ord` follow the structure of a value. A tuple compares its items in order. An enum compares its variants in
declaration order, and two values of one variant compare their payloads in order. A record has `==` but no `<`, and
`()` has `==` but no `<`. Comparing two functions is `E0316`, also inside a record or an enum.

```kachel run
enum Tree
  Leaf
  Node(left: Tree, value: string, right: Tree)
end

pub fn main()
  print((1, "a") < (1, "b"))
  print({x = 1, y = 2} == {y = 2, x = 1})
  print(Leaf < Node(Leaf, "a", Leaf))
  print(Node(Leaf, "a\"b\n", Leaf))
end
```

```output
true
true
true
Node(Leaf, "a\"b\n", Leaf)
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

A comparison of two values whose type is not known is ambiguous (`E0317`, as in `None == None`); give one a type.

Floats follow IEEE 754 for `==`: `NaN` is not equal to itself, also inside a tuple, record or variant, and `0.0 == -0.0`.
For `<` and the other orders, floats are ordered by value: `-0.0` is below `0.0`, and every NaN is above every other
float, `+inf` included, and equal to every other NaN. This refines the IEEE total order of SPEC 6.5; see ADR 0015.

```kachel run
pub fn main()
  let nan = 0.0 / 0.0
  print(nan == nan)
  print(0.0 == -0.0)
  print(nan < 1.0)
  print(1.0 < nan)
  print(-0.0 < 0.0)
end
```

```output
false
true
false
true
true
```

`show` writes an `int` in decimal, a `float` as `print` shows it, a `bool` as `true` or `false`, and `()`. A string
is shown as it is at the top level, and in double quotes with `\n`, `\t`, `\\` and `\"` escaped inside a tuple,
record or variant. A tuple is `(1, "a")`, a record `{x = 1.0, y = 2.0}` with its fields in label order, a variant
`Some(1)` or `None`, and a function `<fn>`.

## Annotations, aliases and `kachel annotate`

Every name that is introduced can carry a type: parameters, return types, `let`, `var` and lambda parameters. An
annotation is checked when it is present and never required; a missing annotation is never a warning. `pub` functions
should be annotated, because the annotation is the contract other packages read; `kachel annotate --pub` writes the
inferred one.

Types in annotations: `int`, `float`, `bool`, `string`, `()`, tuples `(int, string)`, records `{x: float, y: float}`,
open records `{x: float | r}` (at least field `x`), functions `fn(int) -> int`, enums `Option[int]` and `shapes.Shape`,
aliases, and lower-case type variables such as `a`. A function can constrain its type variables after the return type
with `where`, using the constraints of the previous section.

```kachel run
type Point = {x: float, y: float}
type Pair[a] = (a, a)

fn norm2(p: Point): float
  p.x * p.x + p.y * p.y
end

fn larger(a: a, b: a): a where ord a
  if a > b then a else b end
end

fn x_of(p: {x: float | r}): float
  p.x
end

fn wrap(n: int, x: a): string
  if n == 0 then show(x) else wrap(n - 1, (x, n)) end
end

pub fn main()
  let p: Point = {x = 3.0, y = 4.0}
  print(norm2(p))
  let pair: Pair[int] = (1, 2)
  print(larger(3, 7))
  print(x_of({x = 1.0, y = 2.0}))
  print(wrap(1, "s"))
end
```

```output
25.0
7
1.0
("s", 1)
```

A lower-case type variable in an annotation belongs to the top-level item that contains it. Inside that item it is
rigid: it stands for any type, so the body may not use it as a particular type. A function whose parameters and
return type are all annotated has its declared type before inference, so it can call itself at another type (`wrap`
above). Without the annotations `wrap` would be an infinite type.

```kachel error=E0318
fn first(x: a): a
  1
end
```

A rigid variable is not compared or added unless its `where` clause says so (`E0319`). The fix adds the constraint:

```kachel error=E0319
fn max2(a: a, b: a): a
  if a > b then a else b end
end
```

A local `let` with a lower-case variable in its annotation shares the variable with the item: the annotation
`let f: fn(a) -> a` makes `f` rigid in its function. Annotate the function instead.

**Aliases.** `type Name[params] = type` names a type. An alias is structural: `Point` and the record it stands for are
the same type, and `pub type` makes it visible to other packages as `pkg.Point`. Messages print the alias name when the
annotation wrote it. An alias cannot refer to itself, directly or through other aliases (`E0216`); recursive data is an enum.

**`kachel annotate PATH [--pub] [--dry-run] [--json]`** inserts the inferred signature of every function that lacks a
parameter or return annotation. Existing annotations stay. Type variables are named `a`, `b`, ..., row variables `r`,
`r2`, ..., and the new `where` clause follows the return type. A package with errors is not changed; `--pub` only
annotates `pub` functions, and `--dry-run --json` lists the edits without writing (`kachel annotate --pub --dry-run
--json shapes/`).

```kachel run
fn add(a, b) a + b end

pub fn twice(f, x) f(f(x)) end

pub fn main()
  print(add(1, 2))
  print(twice(fn(n) n + 1 end, 1))
end
```

```output
3
3
```

## Arrays, ranges, maps and `for`

`[a]` is an array, written `[1, 2, 3]`, or `[]` for the empty array (its element type comes from its use). `xs[i]` is
the element at the 0-based index `i`; an index below 0, or `len(xs)` or more, panics with `E0503`. The built-ins are
`len(xs)`, `append(xs, v)` (a new array with `v` at the end) and `range(a, b)`, the `Range` of the ints from `a` up to,
not including, `b`. Arrays compare with `==`, are ordered lexicographically with `<` and are hashable when their
elements are; they show as `[1, 2]`. A `Range` compares with `==`, but is not ordered; it shows as `range(0, 3)`.

`Map[k, v]` maps keys to values. Its keys need `hash`: a `float` key is `E0310`. There is no literal syntax; build a map
with `std/map`. Two maps are equal when they have the same keys with equal values, whatever their order. A map is not
ordered and not hashable. It shows as `map{1: "a", 2: "b"}`, or `map{}`. Its entries keep their insertion order:
updating a key keeps its place, and removing a key and inserting it again puts it last.

`for pattern in e do ... end` runs the body once for each element: an array gives its elements, a `Range` its ints, a
`Map[k, v]` the pairs `(k, v)` in insertion order. `break` and `continue` work as in `while`. The pattern is
irrefutable, as in a `let`. An iterable whose type is not known yet is taken to be an array; any other type is `E0320`.

A `var` can be assigned through its indexes and fields: `grid[y][x] = 0`, `r.items[0] += 1`. The variable then holds an
updated copy. Assigning to a place below a `let` is `E0203`, with the fix to use `var`.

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
  print(array.insert([1, 3], 1, 2))
  print(array.get([1], 4))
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
[1, 2, 3]
None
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

`std/array` (`import "std/array"`) has `get(xs, i): Option[a]`, `set(xs, i, v): [a]` (`E0503` when out of bounds),
`insert(xs, i, v): [a]` (`i` may equal the length), `remove(xs, i): [a]` (`E0503` when out of bounds) and
`repeat(v, n): [a]`. `std/map` (`import "std/map"`) has `new()`, `from(pairs)`, `get`, `has`, `insert`, `remove`, `len`,
`keys` and `values`; each needs `hash k`, and the map is always the first argument.

## Option, Result, pipes, panics and tests

`try e` takes the value out of an `Option` or a `Result`. On `None` or `Err(x)` the enclosing function returns that value at once.
The function must return `Option[b]` or `Result[b, E]` with the same `E`, else `E0322`; a top-level `let` and a `test` block are not functions, so `try` is `E0322` there too.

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

`x |> f(a)` is the call `f(x, a)`, and `x |> e` for any other `e` is `e(x)`. A parenthesised call is not a call here:
`x |> (f(a))` is `(f(a))(x)`. `|>` binds loosest of all operators:
`2 + 3 |> add(1)` is `add(2 + 3, 1)`. A wrong piped value is reported at the value on the left.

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

`assert(cond)` panics with `E0504` and the message `assertion failed: cond` when `cond` is false. `panic(msg)`
panics with `E0505`. A panic stops `kachel run` with exit code 101, and with `--json` it prints one line of JSON with
its code, message, location and stack. A call stack deeper than 20 000 frames panics with `E0506`.

A `test "name" ... end` block is not a function. `kachel test [--json] [--filter TEXT] [PATH]` runs every test of the
packages below `PATH` (default `.`) whose name contains `TEXT`, each alone with its output captured. Text mode prints
`PASS name` or `FAIL name` (with the panic), then `N passed, M failed`. `--json` prints `{"tests": [{"name", "file",
"span", "status", "duration_ms", "panic", "output"}], "passed", "failed"}`. The exit code is 1 when a test fails. In a
`kachel` block, `test` items are only checked.

```kachel check
fn double(n: int): int
  n * 2
end

test "doubles two"
  assert(double(2) == 4)
end
```

## Standard library

Import a package with `import "std/NAME"` and call its functions as `NAME.f(...)`. Built-ins need no import. Each
function takes its subject first, so `xs |> array.map(f)` works. Indexes and lengths of strings count Unicode scalar
values; `std/str` has `len` for strings, while the built-in `len` is for arrays. The signatures below are the ones the
compiler checks; `where` names the constraint of a type variable.

```text
built-ins
  sort(xs: [a]): [a] where ord a
  min(a: a, b: a): a where ord a
  max(a: a, b: a): a where ord a

std/str
  len(s: string): int
  is_empty(s: string): bool
  contains(s: string, sub: string): bool
  starts_with(s: string, prefix: string): bool
  ends_with(s: string, suffix: string): bool
  find(s: string, sub: string): Option[int]
  slice(s: string, start: int, end: int): string
  split(s: string, sep: string): [string]
  lines(s: string): [string]
  join(parts: [string], sep: string): string
  trim(s: string): string
  trim_start(s: string): string
  trim_end(s: string): string
  upper(s: string): string
  lower(s: string): string
  replace(s: string, from: string, to: string): string
  repeat(s: string, n: int): string
  chars(s: string): [string]
  parse_int(s: string): Option[int]
  parse_float(s: string): Option[float]

std/math
  pi: float
  e: float
  inf: float
  nan: float
  sqrt(x: float): float
  pow(x: float, y: float): float
  floor(x: float): float
  ceil(x: float): float
  round(x: float): float
  trunc(x: float): float
  fabs(x: float): float
  sin(x: float): float
  cos(x: float): float
  tan(x: float): float
  exp(x: float): float
  ln(x: float): float
  log10(x: float): float
  atan2(y: float, x: float): float
  abs(x: int): int
  clamp(x: a, lo: a, hi: a): a where ord a
  is_nan(x: float): bool
  is_finite(x: float): bool
  wrapping_add(a: int, b: int): int
  wrapping_sub(a: int, b: int): int
  wrapping_mul(a: int, b: int): int

std/array
  get(xs: [a], i: int): Option[a]
  set(xs: [a], i: int, v: a): [a]
  insert(xs: [a], i: int, v: a): [a]
  remove(xs: [a], i: int): [a]
  repeat(v: a, n: int): [a]
  map(xs: [a], f: fn(a) -> b): [b]
  filter(xs: [a], pred: fn(a) -> bool): [a]
  fold(xs: [a], init: b, f: fn(b, a) -> b): b
  find(xs: [a], pred: fn(a) -> bool): Option[a]
  any(xs: [a], pred: fn(a) -> bool): bool
  all(xs: [a], pred: fn(a) -> bool): bool
  contains(xs: [a], x: a): bool where eq a
  index_of(xs: [a], x: a): Option[int] where eq a
  first(xs: [a]): Option[a]
  last(xs: [a]): Option[a]
  reverse(xs: [a]): [a]
  concat(xs: [a], ys: [a]): [a]
  slice(xs: [a], start: int, end: int): [a]
  take(xs: [a], n: int): [a]
  drop(xs: [a], n: int): [a]
  enumerate(xs: [a]): [(int, a)]
  zip(xs: [a], ys: [b]): [(a, b)]
  sort_by(xs: [a], less: fn(a, a) -> bool): [a]
  min(xs: [a]): Option[a] where ord a
  max(xs: [a]): Option[a] where ord a
  sum(xs: [int]): int
  sum_float(xs: [float]): float

std/map
  new(): Map[k, v] where hash k
  from(pairs: [(k, v)]): Map[k, v] where hash k
  get(m: Map[k, v], key: k): Option[v] where hash k
  get_or(m: Map[k, v], key: k, default: v): v where hash k
  has(m: Map[k, v], key: k): bool where hash k
  insert(m: Map[k, v], key: k, value: v): Map[k, v] where hash k
  remove(m: Map[k, v], key: k): Map[k, v] where hash k
  update(m: Map[k, v], key: k, f: fn(Option[v]) -> v): Map[k, v] where hash k
  len(m: Map[k, v]): int where hash k
  keys(m: Map[k, v]): [k] where hash k
  values(m: Map[k, v]): [v] where hash k
  entries(m: Map[k, v]): [(k, v)] where hash k

std/option
  is_some(o: Option[a]): bool
  is_none(o: Option[a]): bool
  unwrap(o: Option[a]): a
  unwrap_or(o: Option[a], default: a): a
  map(o: Option[a], f: fn(a) -> b): Option[b]
  and_then(o: Option[a], f: fn(a) -> Option[b]): Option[b]
  or_else(o: Option[a], other: Option[a]): Option[a]
  to_result(o: Option[a], err: e): Result[a, e]

std/result
  is_ok(r: Result[a, e]): bool
  is_err(r: Result[a, e]): bool
  unwrap(r: Result[a, e]): a
  unwrap_or(r: Result[a, e], default: a): a
  map(r: Result[a, e], f: fn(a) -> b): Result[b, e]
  map_err(r: Result[a, e], f: fn(e) -> g): Result[a, g]
  and_then(r: Result[a, e], f: fn(a) -> Result[b, e]): Result[b, e]
  ok(r: Result[a, e]): Option[a]
  err(r: Result[a, e]): Option[e]

std/json
  encode(v: a): string where serde a
  decode(s: string): Result[a, string] where serde a

std/re
  compile(pattern: string): Result[Regex, string]
  is_match(r: Regex, s: string): bool
  find(r: Regex, s: string): Option[string]
  find_all(r: Regex, s: string): [string]
  captures(r: Regex, s: string): Option[[Option[string]]]
  named(r: Regex, s: string): Option[Map[string, string]]
  replace(r: Regex, s: string, with: string): string
  split(r: Regex, s: string): [string]
```

Panics: `slice` of `std/str` and `std/array` (E0503) for a range out of bounds or `start > end`; `unwrap` of an `Option`
or `Result` (E0505); `abs` of the smallest int (E0501). Wrapping functions never panic. `or_else` is named so because `or` is a keyword.

## std/json and serde

`serde` holds for numbers, `bool`, `string`, `()`, `Length`, `Duration`, `Color`, tuples, records, arrays, maps with
string keys and enums. Functions, ranges and other map keys do not hold it (`E0310`). `json.encode(v)` is compact JSON.
`json.decode(s)` returns `Result[a, string]` for the type its call expects, which must be known there (`E0323`) and
be called (`E0324`). Records are objects in label order; a `None` field is left out, and a missing `Option` field is
`None`. `None` is `null`, `Some(x)` is `x`. Enums are tagged by name: `"Dot"`, `{"Circle": 1.5}`. A wrong shape is
`Err` with the JSON path. ADR 0020 has the mapping.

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

`std/re` has regular expressions in the dialect of the Rust `regex` crate (ADR 0021). `Regex` is a built-in type with
no constraint: `==` on it is `E0310`. In a Kachel string write `\\d` for `\d` and `\{` for `{`. A bad pattern gives
`Err` with the parser's message on one line. `captures` has `None` for a group that did not take part; `named` lists
only the named groups that did.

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

A `component` is a function from a closed props record to an `Element` (ADR 0022). `Name { ... }` is an element:
`Text` and `Row` are built in, and a component of the package is one too. A named entry sets a prop (`name = value`,
or `name` alone for `name = name`). Any other entry is a child, and `Row`, `Column` and `Box` take children. `Element`
has no `==` and no ordering. A component of an imported package is `pkg.Name { ... }` if it is `pub`.

```kachel check
component Label({text = "default", color = #00ff00, size = 20px})
  Text { text, color, size }
end

component Greeting({name = "world"})
  Row { spacing = 6px,
    Text { text = "Hello" },
    Label { text = name },
  }
end
```

Children may be control flow. `if` gives the children of the branch taken, `match` the child of the arm taken (arms
are not separated by commas), and `for ... key k` one set of children per item. The key is required (E0112), must be
`eq` and `hash`, and must differ between items (E0508 at run time). A property inside control flow is E0113.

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
| `Text` | `text: string` (required), `color: Color = #ffffff`, `size: Length = 14px` | none |
| `Row` | `spacing: Length = 0px`, `padding: Length = 0px`, `align: Align = Center` | any |
| `Column` | `spacing: Length = 0px`, `padding: Length = 0px`, `align: Align = Start` | any |
| `Box` | `padding: Length = 0px`, `background: Color = #00000000`, `radius: Length = 0px`, `align: Align = Start` | any, stacked with no spacing |
| `Button` | `text: string` (required), `active: bool = false`, `on_click: fn() -> ()` (optional), `color = #ffffff`, `background = #333333`, `active_background = #5e81ac`, `padding = 4px`, `radius = 4px`, `size = 14px` | none |

Every element also takes `width` and `height: Length`; left out, the size comes from the content, and a root element
fills the surface. `align` is the cross axis; `Align` is the prelude enum `Start | Center | End`. A component that
panics while it is built is shown as an `Error` node in its place, and the panic is reported (ADR 0023).

`kachel render PATH --component NAME [--props JSON] --size WxH --out FILE.png [--scale N] [--background COLOR]`
draws one component of the root package to a PNG and writes the scene next to it as `FILE.json`. `--props` is JSON in
the std/json mapping (ADR 0020); omitted props take their defaults. `--json` prints diagnostics as JSON.

## State, derived values and bindings

A component body may declare `state` and `derived` values (ADR 0024). A `state` holds a value that a lambda of the
body may write; a `derived` value is computed from other values and is read-only. Both are statements directly in the
body of a component (E0325), and the body cannot write a state (E0326). A `state` is written in a lambda, such as an
`on_click`, and a lambda that writes a state while an element prop, a `derived` value or a `for` key is computed fails
with E0510 at run time.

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

Every element prop is a binding: the tree reads it when it is shown, and a change updates only what it feeds. A prop of
a child component follows the value its parent gives it, so a parent's state reaches the child. `if`, `match` and
`for` follow their selector and items the same way: a branch is rebuilt when its selection changes, and a `for` keeps
the instances of the items whose key and value are unchanged.

`kachel render PATH --component NAME --state PATH.NAME=JSON` sets a `state` before the render (repeat the option for
more). The path is the root component's name, then the child instances (`Counter/Badge[0]`). The scene lists the
`state` and `derived` values of each component and the `bindings` of each element. A state that is not a `state` of
that component, or a value that does not fit its type, is an error (E0008, E0006).

## Async, sources and std/time

`Async[a]` is `Pending | Done(a)` (prelude), the value of a slow source (SPEC 9.2). A source changes over time: calling its
function opens it once per call site and owner, and reading it is tracked like a `state` (ADR 0025).

`Time` is a built-in type: UTC milliseconds since the epoch, shown as RFC 3339.
- `time.now(interval: Duration): Time`: a source, aligned to multiples of the interval; zero or less panics (E0511).
- `time.format(t: Time, fmt: string): string`: strftime in the zone of `TZ` or `--fake time`; a bad format gives `<invalid format>`.
- `time.after(d: Duration, callback: fn() -> ()): ()`: runs the callback once, as a handler; not in a binding (E0510).

```kachel run
import "std/time"

pub fn main()
  print("before")
  time.after(200ms, fn() print("later") end)
end
```

```output
before
later
```

A run ends when `main` has returned and no timer is pending; a live source keeps it running. `--fake time=FILE` (for
`run` and `render`) replaces the clock with `{"start": RFC 3339, "tz": IANA name, "until": RFC 3339}`; `tz` defaults to
UTC and `until` to start plus 60s. The loop then does not wait: it jumps to the next timer and stops after `until`.
A panic in a callback is reported and aborts only that callback; the exit code is 101.

## Processes (`std/proc`)

A command is an argv array, never a shell string (`["sh", "-c", s]` runs a shell line; SPEC 9.3, ADR 0026).
- `proc.Options = {stdin, env: [(string, string)], cwd}`; `proc.defaults` is empty stdin, no extra env, the current dir.
- `proc.Output = {stdout, stderr, status}`: `status` is the exit code, or `-N` for signal N; a non-zero status is `Ok`.
- `proc.run(argv, opts): Async[Result[Output, string]]`: a source, `Pending` until the process exits.
- `proc.spawn(argv, opts, callback): ()`: an action; the callback runs as a handler. Not in a binding (E0510).
- `proc.lines(argv, opts, keep): [string]`: the last `keep` stdout lines; an exited process restarts after 1s, doubling
  to 30s. An empty argv panics (E0512).
- `Err`: `proc: NAME: OS error` (missing program), `proc: empty command`, or non-UTF-8 output (one-shot runs).

```kachel run
import "std/proc"

pub fn main()
  proc.spawn(["echo", "hi"], proc.defaults, fn(r) print("done") end)
  print("started")
end
```

```output
started
done
```

Under `--fake time` the clock waits while a child runs; children still running at the end are killed.

## kachel/niri

`import "kachel/niri"` is the niri compositor (SPEC 9.4, ADR 0027). Its types follow niri's IPC types; outputs are given
in their logical layout. Disabled outputs are not listed.
- `niri.Output = {name, make, model, x, y, width, height, scale}`: `niri.outputs`, by name.
- `niri.Workspace = {id, idx, name: Option[string], output: Option[string], is_active, is_focused, is_urgent, active_window_id: Option[int]}`: `niri.workspaces`, by output, then index.
- `niri.Window = {id, title: Option[string], app_id: Option[string], pid: Option[int], workspace_id: Option[int], is_focused, is_floating, is_urgent}`: `niri.windows`, by id.
- `niri.focused_window: Option[niri.Window]`. The four are sources: read them without parentheses, tracked like a `state`.
- `niri.focus_workspace(id: int): ()` and `niri.focus_window(id: int): ()`: actions; not in a binding (E0510).

```kachel run
import "kachel/niri"

pub fn main()
  print(show(len(niri.workspaces)))
end
```

```output
0
```

Without `--fake niri=FILE` the state comes from the niri socket `$NIRI_SOCKET` (ADR 0029): its event stream, and actions on a
connection of their own. Without that variable there is no backend (W0002): the sources are empty and the actions do nothing.
A lost or missing connection is reported once (W0004) and retried after 1s, doubling to 30s. A refused action is W0005; a line
that cannot be used is skipped with W0006.
`--fake niri=FILE` (for `run` and `render`) gives the state of a file with niri's JSON shapes: `outputs` (by name),
`workspaces`, `windows`, and `events` as `{"after_ms": N, "event": ...}`, which arrive on the loop's clock. An event for
an unknown id is ignored with W0003. Actions are applied as niri applies them and recorded with `--fake-log FILE`, one
JSON line per action, such as `{"FocusWorkspace":{"reference":{"Id":3}}}`. `kachel render --advance MS` runs the loop
for MS ms before the snapshot, so scripted events show in the scene.

## Shells: `shell.bar` and `--headless`

`import "kachel/shell"` opens surfaces (SPEC 10.6, ADR 0030). `Anchor` is a prelude enum: `Top` or `Bottom`.
- `shell.Options = {output: string, anchor: Anchor, height: Length}`.
- `shell.bar(opts, root: Element): ()`: an action; a bar as wide as the output and `height` tall, its root built in a scope
  of its own. An output that niri does not list gives W0007 and no bar. Not in a binding (E0510).
- `shell.each_output(f: fn(niri.Output) -> ()): ()`: calls `f` for each output and again when one appears. The surfaces
  opened in the call for an output close when it disappears. One bar per output: `each_output` with `bar` in `f`.
- An open surface keeps the run alive (a finite run needs `--fake time=FILE` with `until`). Without a Wayland display,
  `shell.bar` gives E0016 and no bar, and the run exits with code 1.
- `kachel run DIR` (no `--headless`) shows the bars on `$WAYLAND_DISPLAY`: layer-shell surfaces, one per output, with the
  outputs of the display (ADR 0032). A click on a button runs its `on_click`. `--headless` renders offscreen without one.
- `kachel run --headless [--snapshot DIR]`: the surfaces are rendered offscreen. Without `--fake niri` (and without
  `$NIRI_SOCKET`) there is one output, `HEADLESS-1`, 1920 by 1080. `--snapshot DIR` writes `bar-OUTPUT.png` and
  `bar-OUTPUT.json` (the scene as `render` writes it, and `frames`) when the run ends.
- A surface is rendered only when a binding in its tree changed, or when it opens: an idle shell renders nothing.

```kachel check
import "kachel/shell"

component Bar({output})
  Text { text = output }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
```

## Inspector (`kachel inspect`)

A shell answers requests on a socket (SPEC 11.2, ADR 0031, ADR 0032). It opens with its first surface, at
`$XDG_RUNTIME_DIR/kachel/PID.sock` (`/tmp/kachel-UID/` without it) or at the path of `--inspect-socket`.

```sh
kachel run --headless --inspect-socket s.sock --fake time=clock.json shell.kl &
kachel inspect --socket s.sock tree
kachel inspect --socket s.sock click surface=bar-DP-1 node=0/0/2
kachel inspect --socket s.sock screenshot surface=bar-DP-1 --out bar.png
kill %1
```

- `kachel inspect [--socket PATH | --pid PID] METHOD [key=value ...] [--out FILE] [--json]`: without a socket, the only
  one in the directory is used (E0011 if none, E0012 if several). A value is JSON, else a string. `--json` prints the result.
- `tree [surface=NAME]`: the scene of each open surface, named `bar-OUTPUT`; the text form is an outline.
- `state.get path=P` and `state.set path=P name=N value=JSON`: the `state` and `derived` values of the component at `P`
  (its `path` in the scene), as `--state` writes them.
- `screenshot surface=NAME [node=P] --out FILE.png`: the frame, or the part a node covers. A node path is `0` (the surface
  root), then child indices: `0/0/2` is the third child of the root's first child.
- `click surface=NAME x=X y=Y` or `click surface=NAME node=P`: runs the `on_click` of the topmost node at the point (logical
  pixels), or of the node. A handler that panics has its state writes undone and is reported; its actions stay.
- `fake.log service=niri`: the actions the fake niri recorded so far. `time.advance ms=N`: moves a fake clock (E0014 with a
  real one). With `--inspect-socket` the fake clock moves only this way; such a run ends when killed.

## Hot reload

A shell reloads when its project changes (SPEC 10.6, ADR 0034). From its first surface on, `kachel run` watches the `.kl`
files of the project directory (or of the file's directory) and checks them again 100 ms after the last change.
- No errors: `main` runs again in a new generation. A bar on the same output and anchor is the same surface, and its
  frames go on counting. A surface that the new `main` does not open is closed.
- A component keeps its `state` if its path (`Bar/Counter`, `[key]` for a `for` item), its name, the state's name and its
  printed type are unchanged; otherwise the state starts from its initializer. A state without a JSON form starts again.
- Errors: the running version stays, and the diagnostics go to stderr (JSON with `--json`).
- `kachel inspect ... reload.status`: `{"generation", "pending", "ok", "diagnostics"}`. Tree results carry `"generation"`.
- `--no-reload` turns the watch off.

## Queries (`kachel query`)

`kachel query` answers questions about a project for tools and agents (ADR 0010). The project is the directory given by
`--root` (default: the current directory); every package under it is analysed, even when it has errors. Positions are
`FILE:LINE:COL`, 1-based, with the column in Unicode scalar values. `--json` prints one line.

- `type-at FILE:LINE:COL`: the innermost expression or pattern at the position, with its type. Type variables are named as
  in the item's signature, with a `where` clause if constrained; aliases are shown by name.
- `symbols PATH`: the top-level items, tests and intrinsics of the packages under PATH (a directory or a file), or of a
  standard package (`symbols std/option`), with kind, visibility, type, span and the `---` doc comment above.
- `defs FILE:LINE:COL`: the definition of the name at the position (a use or the definition itself). A record field has
  no definition.
- `refs FILE:LINE:COL`: the symbol at the position and all its references in the project, its definition included.

Errors: E0003 (position outside the file) and E0004 (malformed position); a missing file is E0001, and a source file
that is not valid UTF-8 or cannot be read is E0005.
