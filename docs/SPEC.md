# Kachel specification

Language **Kachel**, source files `.kl`, one binary `kachel`.

Status: draft, 2026-12-19, rewritten after a review of every decision with the user. Sections marked **normative for
M1**, **normative for M2** or **normative for M3** are precise enough to implement. Sections marked **provisional** record the direction and
the decisions made so far; they are reviewed with the user before their milestone starts. Small details that Claude
fixed while writing this text are listed in `docs/STATUS.md` for review.

## 1. Purpose

A small, statically typed language with Lua-like syntax, Hindley-Milner type inference and native speed, built for one
domain: **desktop shells for Wayland tiling compositors**, starting with **niri**. The target is a full shell on the
level of Noctalia or Dux Modular Shell (bar, launcher, notifications, control center, lock screen, settings), plus the
**monitor management** those shells do not offer (ADR 0001).

Guiding principles:

1. **The language stays minimal.** It brings what a shell needs built in (Odin's approach) so that users never need to
   build their own abstractions: no type classes, no operator overloading, no macros, no FFI. The effort goes into
   **services**: good, typed connections to niri, D-Bus services, PipeWire, CLI tools and the rest of the system.
2. **Agent-first.** Most code is written by agents. Compiler, renderer and running shell can be inspected, queried and
   driven by an agent: JSON output, stable diagnostic codes with explanations, headless rendering, live inspection,
   fake services (ADR 0010).
3. **Fast.** Native code via Cranelift (M3), unboxed values, monomorphization. A shell idles at 0 % CPU and a few MB
   of memory and redraws only what changed.
4. **One language** for shell, widgets, configuration, plugins and user-written services. Only the built-in services
   and the runtime are written in Rust.

Non-goals: Lua compatibility (only the look of the syntax is borrowed), general application development, platforms
other than Linux and Wayland, a package ecosystem, calling C.

## 2. Plan and pipeline

The project is built as a **vertical slice** (ADR 0003): every milestone runs end to end, and later milestones widen
and deepen it. Execution started with an interpreter; from M3 on the Cranelift JIT is the only backend of the product
(ADR 0035), and the interpreter stays as the oracle of differential tests (ADR 0003, amended). There is no AOT
compilation. Both backends share one runtime value layout (`kachel-rt`, ADR 0036). From M14 on (M14, normative, ADR 0110) a shell
started without `--backend` starts on the interpreter and changes to compiled code in place once the compilation is ready;
`--backend=jit` or `--backend=interp` fix one backend from the first frame.

```
source ──lex/parse──▶ AST (spans) ──resolve──▶ resolved AST ──infer──▶ typed AST ──lower──▶ typed IR
       ──▶ interpreter                                   (M1, M2: the only backend; from M3: test oracle)
       ──▶ monomorphize ──▶ mono IR ──closure convert, insert RC──▶ low IR ──▶ Cranelift JIT   (M3)
```

The front end (parse, resolve, infer) is a library with a query API (section 11). Every stage reports errors as
`Diagnostic` values and recovers, so one run reports all errors of a package.

## 3. Lexical structure (normative for M1)

- Source is UTF-8. Newlines are whitespace; statements need no separator; `;` is optional.
- Comments: `-- line`. Doc comments: `---` lines directly above a declaration. There are no block comments.
- Identifiers: `[A-Za-z_][A-Za-z0-9_]*`. Convention: values and functions `snake_case`; types, enum variants and
  components `PascalCase`; type variables lowercase (`a`, `item`).
- Keywords: `let var fn return if then elseif else end while for in do break continue match with type enum pub local
  import as and or not true false try test where`. Added in M2: `component state derived key`.
- Constraint names (`num eq ord hash show serde`) are only special after `where`.
- Literals:
  - `int`: `42`, `1_000`, `0xff`, `0b1010`
  - `float`: `1.0`, `1e-3`, `2.5e10`. A float literal has a `.` followed by a digit, or an exponent; `1.` is an error.
  - `string`: `"..."` with escapes `\n \t \\ \" \{ \u{1F600}` and interpolation `"x = {expr}"`; `\{` is a literal
    brace. Strings do not span lines; `\n` is the way to write a newline.
  - M2: `8px`, `1.5px` (`Length`), `200ms`, `2s` (`Duration`), `#rrggbb` and `#rrggbbaa` (`Color`). A unit suffix
    follows the number without a space.
- Operators and punctuation: `+ - * / % ..` `== != < <= > >=` `=` `+= -= *= /=` `|>` `=>` `->` `.` `,` `:` `|`
  `( ) [ ] { }`.

## 4. Syntax (normative for M1; elements and components normative for M2)

The grammar is expression-oriented: blocks, `if` and `match` are expressions; a block's value is its last expression,
or `()` if it ends in a statement.

```
file      = item*
item      = [vis] (let | fn_decl | type_decl | enum_decl | component) | import | test
vis       = "pub" | "local"                       -- default: visible in the package (section 5)
import    = "import" STRING ["as" IDENT]          -- import "std/str"   or   import "std/str" as s
test      = "test" STRING block "end"

let       = "let" pattern [":" type] "=" expr
var       = "var" IDENT [":" type] "=" expr       -- only inside function and component bodies
fn_decl   = "fn" IDENT "(" params ")" [":" type] [where] block "end"
params    = [param ("," param)*]
param     = IDENT [":" type]
where     = "where" constraint ("," constraint)*
constraint = CONSTRAINT_NAME IDENT_lower          -- where num a, eq b

block     = stmt*
stmt      = let | var | assign | expr | "return" [expr] | "break" | "continue"
assign    = place ("=" | "+=" | "-=" | "*=" | "/=") expr   -- place: a var, or xs[i] / r.f below a var

expr      = pipe_expr
pipe_expr = or_expr ("|>" or_expr)*               -- lowest precedence, left-assoc
or_expr   = and_expr ("or" and_expr)*
and_expr  = cmp_expr ("and" cmp_expr)*
cmp_expr  = cat_expr [("==" | "!=" | "<" | "<=" | ">" | ">=") cat_expr]   -- non-associative
cat_expr  = add_expr [".." cat_expr]              -- string concatenation, right-assoc
add_expr  = mul_expr (("+" | "-") mul_expr)*
mul_expr  = unary (("*" | "/" | "%") unary)*
unary     = ("-" | "not" | "try") unary | postfix
postfix   = primary ( "(" args ")" | "[" expr "]" | "." IDENT )*
args      = [expr ("," expr)* [","]]
primary   = literal | IDENT | "(" expr ")" | tuple | array | record | record_update | lambda
          | if | match | while | for | "do" block "end" | element

tuple     = "(" ")" | "(" expr "," expr ("," expr)* [","] ")"   -- () is unit; no 1-tuples
array     = "[" [expr ("," expr)* [","]] "]"
record    = "{" [field ("," field)* [","]] "}"
field     = IDENT "=" expr | IDENT                -- {x} is short for {x = x}
record_update = "{" expr "with" field ("," field)* "}"
lambda    = "fn" "(" params ")" [":" type] block "end"     -- the only lambda form
if        = "if" expr "then" block ("elseif" expr "then" block)* ["else" block] "end"
match     = "match" expr arm+ "end"
arm       = pattern ["if" expr] "=>" expr         -- one expression; use do ... end for more
while     = "while" expr "do" block "end"
for       = "for" pattern "in" expr "do" block "end"

pattern   = "_" | IDENT | literal | "(" pattern "," pattern ("," pattern)* ")"
          | "{" fpat ("," fpat)* "}"              -- record pattern: matches any record with these fields
          | [IDENT "."] PascalIdent ["(" pattern ("," pattern)* ")"]   -- enum variant, optionally qualified
fpat      = IDENT ["=" pattern]

type      = "int" | "float" | "bool" | "string" | "(" ")" | IDENT_lower
          | [IDENT "."] PascalIdent ["[" type ("," type)* "]"]     -- Option[int], shapes.Shape
          | "[" type "]"                                          -- array
          | "(" type "," type ("," type)* ")"                     -- tuple
          | "{" [IDENT ":" type ("," IDENT ":" type)*] ["|" IDENT_lower] "}"   -- record, optional row
          | "fn" "(" [type ("," type)*] ")" "->" type
type_decl = "type" PascalIdent ["[" IDENT_lower ("," IDENT_lower)* "]"] "=" type   -- structural alias
enum_decl = "enum" PascalIdent ["[" IDENT_lower ("," IDENT_lower)* "]"] variant+ "end"
variant   = PascalIdent ["(" vfield ("," vfield)* ")"]
vfield    = [IDENT ":"] type                      -- payload types are always written
```

M2 adds elements and components (section 10):

```
element   = [IDENT "."] PascalIdent "{" [entry ("," entry)* [","]] "}"
entry     = IDENT "=" expr                        -- property
          | expr                                  -- child
          | "if" expr "then" entries ("elseif" expr "then" entries)* ["else" entries] "end"
          | "for" pattern "in" expr "key" expr "do" entries "end"
          | "match" expr (pattern ["if" expr] "=>" entry)+ "end"
entries   = [entry ("," entry)* [","]]
component = "component" PascalIdent "(" [props] ")" cblock "end"
props     = "{" prop ("," prop)* [","] "}" [":" type]
prop      = IDENT ["=" expr]                      -- with "= expr": optional, with that default
cblock    = (stmt | "state" IDENT [":" type] "=" expr | "derived" IDENT [":" type] "=" expr)*
```

Rules:
- Top-level items of a package may refer to each other in any order and across files. Inside a block, names are in
  scope from their declaration on.
- `if` without `else` has type `()`; its branches must have type `()`.
- `x |> f(a, b)` means `f(x, a, b)`; `x |> e` for any other expression `e` means `e(x)`. The standard library and
  services take the *subject* as their first parameter so that pipes fit everywhere.
- `for x in e`: `e` is an array `[a]`, a `Range` (`range(0, n)`, exclusive end) or a `Map[k, v]` (yields `(k, v)` in
  insertion order).
- Indexing is 0-based and bounds-checked. Strings cannot be indexed; use `std/str`.
- `var` is only allowed in function and component bodies and is never captured by reference: a closure captures the
  current value. Shared mutable state is `state` (section 10).
- Assigning to `xs[i]` or `r.f` requires `xs` or `r` to be a `var`; it replaces the value of the `var` with an updated
  copy (in place when unshared, section 7).
- A program's entry point is `pub fn main()` in the root package.

Example:

```lua
import "std/array"
import "std/math"

enum Shape
  Circle(radius: float)
  Rect(w: float, h: float)
end

fn area(s: Shape): float
  match s
    Circle(r) => 3.14159 * r * r
    Rect(w, h) => w * h
  end
end

fn norm(p) math.sqrt(p.x * p.x + p.y * p.y) end     -- inferred: fn({x: float, y: float | r}) -> float

pub fn main()
  let shapes = [Circle(1.0), Rect(2.0, 3.0)]
  let total = shapes |> array.map(area) |> array.sum_float
  print("total = {total}, norm = {norm({x = 3.0, y = 4.0, label = "p"})}")
end

test "area of a rectangle"
  assert(area(Rect(2.0, 3.0)) == 6.0)
end
```

## 5. Packages (normative for M1)

ADR 0007.

- A **package** is a directory. All `.kl` files directly in it form one package and share one namespace: top-level
  items of one file are visible in the others without `import`.
- Visibility of a top-level item:
  - `pub`: visible to other packages that import this one;
  - no modifier: visible in the whole package;
  - `local`: visible only in its file.
- `import "path"` binds the package under the last segment of its path; `import "path" as name` renames it. Access is
  always qualified: `str.split(s, ",")`, `shapes.Circle(1.0)`. There are no unqualified or wildcard imports.
- Paths: `std/...` is the standard library, `kachel/...` the built-in services (M2), every other path is relative to
  the **project root**: the directory given to `kachel` (or the directory of the file given). A single `.kl` file
  given on the command line is a package of its own.
- Import cycles between packages are an error (`E0205`). Within a package, items may be mutually recursive.
- `import` is only allowed at the top level; imports are visible in their file only.

## 6. Type system (normative for M1)

ADR 0005.

### 6.1 Types
- Primitive: `int` (i64), `float` (f64), `bool`, `string` (immutable UTF-8), `()`.
- Constructed: functions `fn(a, b) -> c`, tuples `(a, b)`, arrays `[a]`, records `{x: a, y: b}`, enums, and the
  built-in generic types `Option[a]`, `Result[a, e]`, `Map[k, v]`, `Range`. M2: `Length`, `Duration`, `Color`,
  `Element`, `Async[a]`. M8: `Vec2`, `Vec3`, `Vec4`, vectors of `float` made by `vec2`, `vec3` and `vec4` (ADR 0084).
- No `nil`, no subtyping, no implicit conversions. Conversions are functions: `float(i)`, `int(f)` (truncates toward
  zero; panics if out of range or NaN), `str.parse_int(s): Option[int]`.
- Literals are monomorphic: `1` is `int`, `1.0` is `float`.

### 6.2 Inference and annotations
- Hindley-Milner with let-polymorphism, union-find and level-based generalization.
- **Value restriction:** a `let` is generalized only if its right-hand side is a syntactic value (lambda, literal,
  constructor applied to values, record or tuple of values). `var` is never generalized.
- Top-level items are inferred per strongly connected component of the reference graph across the package. Within an
  SCC, uses are monomorphic, except that an annotated item is used at its annotated (possibly polymorphic) type.
- **Annotations are optional everywhere** a name is introduced (parameters, return types, `let`, `var`, lambda
  parameters) and checked when present. The annotation syntax can express every inferred type, including row
  variables (`{x: float | r}`) and constraints (`where num a`).
- A missing annotation is never a warning. `kachel annotate` inserts inferred signatures (section 11.1);
  `docs/LANGUAGE.md` recommends annotating `pub` functions.
- **Type aliases** (`type Point = {x: float, y: float}`) are structural names for types, not new types. Diagnostics
  print the alias name when a type was written with it.
- Diagnostics for type errors carry labels that show where each conflicting type came from (the chain of
  constraints), because without annotations an error can surface far from its cause.
- Polymorphic recursion is only possible through an annotation.

### 6.3 Records and rows
- Records are **structural**. A record type is a set of labeled fields plus an optional row variable:
  `{x: float | r}` means "at least field `x`".
- Field access `e.x` infers `e : {x: a | r}`. Record update `{e with x = v}` keeps the type of `e`; the field must
  exist and keep its type.
- Row unification as in Rémy / Leijen; a label appears at most once (no scoped labels).
- After monomorphization every record type is closed, so field access compiles to a fixed offset.

### 6.4 Enums
- Nominal, possibly generic: `enum Tree[a] Leaf  Node(Tree[a], a, Tree[a]) end`. Enum declarations are the only
  place where payload types must be written.
- Variants are constructors in the package scope (`Some(1)`, `None`); `Option.Some` resolves ambiguity; variants of
  another package are qualified with it (`shapes.Circle`).
- `match` must be **exhaustive**; a missing case is reported with an example of an unmatched value. Redundant arms are
  warnings.

### 6.5 Built-in constraints instead of type classes
There are no user-defined type classes, traits, instances or overloads. A type variable can carry constraints from a
**closed set**, which the compiler derives structurally:

| Constraint | Satisfied by | Gives |
|---|---|---|
| `num`  | `int`, `float`; M2: `Length`, `Duration` | `+ - * / %`, unary `-` |
| `eq`   | every type except functions; compound types if all parts are `eq` | `==`, `!=` |
| `ord`  | `int float bool string`; tuples, arrays and enums of `ord` parts (lexicographic, variants in declaration order) | `< <= > >=`, `sort`, `min`, `max` |
| `hash` | like `eq`, but not `float` | keys of `Map` |
| `show` | every type (functions show as `<fn>`) | `print`, string interpolation, `show(x)` |
| `serde` | like `eq`, without functions; `Option` fields are optional (M2) | `json.encode` / `json.decode` |

- Constraints appear in printed types as `where`: `fn(a, a) -> a where num a`.
- Unifying a constrained variable with a concrete type checks the constraint immediately, e.g.
  `E0310: string does not support +; use .. to concatenate strings`.
- An unresolved `num` variable at the top of `main` or a test defaults to `int`; any other unresolved constrained
  variable there is an error.
- After monomorphization every use is concrete, and the compiler emits specialized equality, ordering, hashing and
  printing. There is no runtime dictionary passing; the interpreter dispatches on runtime values with the same result.
- Different behavior is passed as a function (`array.sort_by(xs, f)`, `map.with_hash(f)`); the built-in one cannot be
  overridden.
- `float` equality follows IEEE 754 (`NaN != NaN`); `ord` on `float` is the IEEE total order.

## 7. Semantics and runtime (normative for M1; event loop normative for M2)

- **Values** are immutable, except `var` locals and `state` cells. Strings, arrays, maps, closures and enums with
  payload live on the heap; primitives, tuples and small records are unboxed once compiled (ADR 0004).
- **Memory:** non-atomic reference counting. The interpreter uses Rust's `Rc`; the compiled code later gets
  compiler-inserted counting with borrowed parameters and in-place reuse when the count is 1 (Perceus), so
  `{p with x = 1.0}` and `xs[i] = v` mutate in place when unshared. Immutable values cannot form cycles; there is no
  cycle collector. `state` cells are owned by a component scope and released with it.
- **Evaluation** is strict, left to right. Arguments are evaluated before the call.
- **Arithmetic:** `int` overflow panics (`E0501`), integer division or remainder by zero panics (`E0502`). `/` on `int`
  truncates toward zero; `%` has the sign of the dividend. Wrapping arithmetic is explicit (`math.wrapping_add`).
  `float` follows IEEE 754.
- **Panics:** overflow, division by zero, an index out of bounds (`E0503`), a failed `assert` (`E0504`), `panic(msg)`
  (`E0505`) and stack overflow (`E0506`, more than 20 000 frames of calls that are not tail calls). A panic in `kachel run` or a test stops it with code, message, source
  location and stack trace. In the running shell, a panic in an event handler aborts the handler and discards its
  state writes; a panic while building a component replaces that component with an error placeholder (section 10).
- **Tail calls (M3, normative):** a call in tail position does not grow the stack, in every backend: self-recursion,
  mutual recursion and calls of closures (ADR 0035). A call is in tail position if it is the body of a function, the
  tail expression of a block in tail position, a branch of an `if` or an arm of a `match` in tail position, the
  operand of `return`, or a pipe `x |> f(...)` in one of these places. Calls inside loops, operands of operators and
  the operand of `try` are not in tail position. A frame left by a tail call does not appear in a stack trace.
- **Backends (M3, normative):** the JIT and the interpreter produce the same output, the same panics (code, message,
  location, stack trace) and the same exit codes for every program. `int` overflow checks are on in every backend;
  there is no mode without them. (M14, normative) Without `--backend` a shell starts on the interpreter and changes to compiled code
  in place, as ADR 0110 describes; `--backend` fixes one backend.
- **`try e`** returns early from the enclosing function with the `None` / `Err(x)` of `e`; the function's return type
  must be an `Option` resp. a `Result` with the same error type.
- **Threads:** program code runs on one thread. The runtime owns worker threads (process I/O, image decoding) and
  posts results back to the event loop. Isolated parts are an open question (section 14).
- **Event loop (M2):** one poll-based loop; Wayland, the niri socket, D-Bus, processes, inotify and timers are fd
  sources. Program code never blocks: every slow operation is asynchronous (section 9.2).

## 8. Standard library

M1 (normative): built-ins `print`, `show`, `assert`, `panic`, `len`, `append`, `range`, `sort`, `min`, `max`, `float`,
`int`, `Some`, `None`, `Ok`, `Err`, and the packages `std/str`, `std/math`, `std/array`, `std/map`, `std/option`,
`std/result`. Built-ins are visible in every package without import. The exact function lists are part of the M1
tickets and documented in `docs/LANGUAGE.md`.

M2 (normative): `std/json` (encode and decode for `serde` types), `std/re` (regular expressions), `std/time`,
`std/proc` (section 9.3), `std/fs` (ADR 0093): `read` and `write` as functions and actions, `watch` and `list` as sources.

M17 (normative): `json.decode` in a generic function: a function with `where serde a` may decode into `a`; the type comes from the
call that knows it, through any number of generic functions, across packages, and for a generic function used as a value where its
type is known. The syntax does not change; a type variable that nothing fixes is E0323 (ADR 0124, amending ADR 0020).

M14 (normative): `std/fuzzy` (ADR 0112, #284): `search(list, query, texts)` ranks any list by a fuzzy match of the texts of its entries; the matching is native.

M10 (normative): `kachel/material` (`from_color`, ADR 0092) and `std/color` (`mix`, `opacity`, `lighter`, `darker` and `parse`, ADR 0092).

## 9. Services

ADR 0008.

### 9.1 Model (normative for M2)
- A **service** connects the shell to one system component. It offers **sources** (reactive values and event
  streams) and **actions** (operations). Some services also act as servers (later: notification daemon, tray host).
- **Built-in services** are written in Rust and imported from `kachel/...` (`import "kachel/niri"`). They are typed
  packages like any other; their documentation is generated from their types.
- **User services** are written in Kachel on top of a few generic primitives: processes (`std/proc`), JSON and regular
  expressions, later Unix sockets, file watching and D-Bus clients generated from introspection XML. A wrapper around
  a CLI tool (`nmcli`, `wpctl`, `brightnessctl`) is a user service.
- There is no C FFI.
- Every built-in service has a **fake implementation** driven by a JSON file, used by `kachel render`, tests and
  agents (`--fake niri=workspaces.json`). Recording and replaying real event streams comes later.

### 9.2 Asynchrony (normative for M2)
There is no `async`, `await` or coroutine. A slow operation is offered in two forms:
- as a **source**: reading it yields `Async[a]` (`Pending` or `Done(a)`), which a binding can match on and which
  updates when the result arrives;
- as an **action with a callback**: `proc.run(cmd, fn(result) ... end)`, for event handlers.

Reading a source or a `state` looks like reading a plain value; inside a binding or `derived` value the read is
tracked as a dependency (section 10). A source is opened inside a component (owned by its scope) or in `main`.

### 9.3 Processes (normative for M2)
- Commands are argv arrays (`["nmcli", "-t", "device"]`); there is no shell string. `["sh", "-c", s]` is written
  explicitly.
- One-shot: run a command with optional stdin, environment and working directory; the result is
  `Result[{stdout: string, stderr: string, status: int}, string]`, as source or with a callback.
- Long-running: a source of stdout lines from a command that keeps running (`pactl subscribe`), restarted with backoff
  when it exits.
- Parsing helpers: `std/str`, `std/re`, `std/json`.

### 9.4 niri (normative for M2)
Through the IPC socket (`$NIRI_SOCKET`, JSON event stream), using the `niri-ipc` crate. M2 needs sources for outputs,
workspaces, windows and the focused window, and actions to focus a workspace and a window and to start a program
(`spawn`, ADR 0082). `niri.monitors` lists the connected monitors, also those that are off, and `niri.change_monitor`
changes one (ADR 0094); `niri.power_off_monitors` switches all of them off until the next input (ADR 0118). The exact API is fixed in the M2 tickets.

## 10. UI and reactivity (normative for M2)

ADR 0009.

### 10.1 Elements and components
```lua
import "kachel/niri"
import "std/array"
import "std/time"

component Workspaces({output})
  Row {
    gap = 6px,
    for ws in niri.workspaces |> array.filter(fn(w) w.output == Some(output) end) key ws.id do
      Box {
        padding = 4px, radius = 4px, paint = [Fill(if ws.is_focused then #5e81ac else #333333 end)] ~ Ease(300ms),
        hover = { paint = [Fill(#4c566a)] },
        on_click = fn() niri.focus_workspace(ws.id) end,
        Text { text = "{ws.idx}" },
      },
    end,
  }
end

component Clock({format = "%H:%M", color = #ffffff})
  Text { text = time.format(time.now(1s), format), color = color }
end
```
- `Name { ... }` is an element: named entries are properties, unnamed entries are children; `if`, `for ... key` and
  `match` are allowed as children. Elements are ordinary values of type `Element`.
- A **component** is declared with `component`. Its props are a record pattern; a prop with `= expr` is optional with
  that default, the others are required. The props type is inferred and may be annotated. A component is used as an
  element: `Clock { format = "%H:%M:%S" }`.
- A component call creates a **scope** that owns its `state`, `derived` values, opened sources and child scopes.
  Destroying the scope releases all of them. `state` and `derived` are only allowed in component bodies.
- The built-in elements are `Text`, `Row`, `Column`, `Box`, `Popup`, `Panel`, `Window` and `Scroll`; their properties
  are in section 10.7, and `Scroll` (ADR 0100) in section 10.12.

### 10.2 State, derived values and bindings
- `state x = e` declares a reactive cell; `x = e`, `x += e` write it, but only in event handlers and in `main`.
  From M10 on `state` and `derived` are also allowed at the top level of a package (10.10, ADR 0090).
- `derived x = e` is a named value recomputed when its dependencies change.
- A **binding** is a property expression of an element. It is re-evaluated when a state, derived value or source it
  read changes; then the node is updated and layout or redraw is requested.
- Semantics are those of fine-grained signals (like SolidJS): glitch-free, updates in topological order, batched per
  frame. Dependencies are tracked at runtime; resolving them statically at compile time is a later optimization with
  the same semantics.
- A binding in the branch of an `if` or `match`, or in an item of a `for`, never fails its component because its guard
  turned false or its item went away: a failure counts only when the tree has settled and the binding is still there.
- **No effect system.** A binding or `derived` value that writes `state` or calls an action panics with `E0510`, with
  the location of the write and of the binding.
- A value glides to each new value with `~` (section 10.7).
- A call of a function that returns an `Element`, written as a child, is a region (ADR 0108): its arguments that are
  not elements and not function literals are compared, and the call is made again only when one of them changed; the
  instances and state in it stay otherwise. A call with no argument to compare, or only literals, is made once.
- The body of a component that is an `if`, a `match` or such a call is a region, and so is the last expression of each
  of its branches, so a nested `if` follows too (ADR 0108).
- What is still made once: an element bound with `let` (ADR 0108); a `let` binds its value when the component is made,
  so the `if` reads the prop itself; and a plain function reads its state only through its arguments.

### 10.3 Units and colors
`px` (`Length`), `ms` and `s` (`Duration`) and `#rrggbb[aa]` (`Color`) are literals of distinct types; `8px + 200ms`
is a type error. `Length` and `Duration` are `num`. Conversions: `px(f)`, `ms(i)`, `float(l)`. `em`, `%` and `deg` come
when layout or animation needs them.

### 10.4 Frame model
Per frame, in order: source events and handlers → binding updates → layout → render. Layout and scene mutation during
render are forbidden. Only surfaces with damage are rendered; an idle shell renders nothing. A hover, a press and a running
motion are drawn from the render tree without the program (ADR 0078). From M7 on the render tree has its own thread on a
display (10.8).

### 10.5 Rendering (M2)
M2 renders on the CPU into `wl_shm` buffers, with the same rasterizer that `kachel render` uses headless, and with
bundled fonts so that headless output is identical on every machine. A spike at the start of M2 picks the rasterizer
(tiny-skia or vello_cpu), text (parley or cosmic-text) and layout (taffy). From M4 on, wgpu is the only renderer;
headless it draws offscreen on Mesa's lavapipe, pinned in the flake (ADR 0037). Everything stays usable headless
without a compositor or host access (ADR 0038).

### 10.6 The shell as a project
A shell is an ordinary Kachel project whose `pub fn main()` opens surfaces, e.g.
`shell.bar({output = o, anchor = Top, height = 30px}, Bar {})`. `shell.background({output = o}, Root {})` opens a surface
behind all windows of an output that covers it, with any element as its root (ADR 0091). `shell.window(Root {})` shows the
`Window`s that an element renders by package state; they belong to no output (ADR 0099). It runs with
`kachel run ~/.config/kachel`. Hot reload
watches the project: on a change the project is checked again; with errors the running version stays and the
diagnostics are reported; otherwise the tree is rebuilt, and a component keeps its `state` if its position in the
tree, its name and the state's name and type are unchanged. From M3 on the value itself is handed over (closures
included), and fake clocks and fakes keep running across a reload (ADR 0034, amended).

### 10.7 Look and motion (normative for M6)
ADR 0076, 0077 and 0078. It replaces the style utilities, the motion package and the button element of M4 and M5, which M6-10
(#141) removes from the code.

- **Properties.** Layout, text and behaviour are named properties, in any order. Every element takes `on_click`, `on_hover`,
  `on_drag` (ADR 0096), `on_key`, `on_right_click` and `on_middle_click` (the elements that take `on_click`, ADR 0109),
  `on_wheel` (every element but `Scroll` and `TextField`, ADR 0109), `on_load` (its pictures can be shown, or not; ADR 0091), `id`, `focusable` (ADR 0101), the modifiers, `paint`, `radius`, `opacity`, `translate_x`, `translate_y`, `scale`, sizes, spacing and the text
  values. `Row`, `Column` and `Box` are flex containers; a child of a `Box` can be placed with `place`, `x` and `y`.
- **Paint.** `paint: [Paint]` is painted from the first entry to the last, inside the element's box with its `radius`; a shadow
  is painted outside it. Paints take no room in the layout.
- **Text values** `color`, `size`, `weight` and `font` (M7-13) are inherited; nothing else is.
- **Modifiers.** `hover`, `focused`, `pressed`, `starting` and `exiting` are blocks of properties that replace the base values.
- **Motion.** `value ~ motion` at a property, a modifier entry or an argument of a paint in a `paint` list; elsewhere `E0327`.
  The grammar gains `motion_expr = pipe_expr ["~" pipe_expr]` as the value of an entry, a modifier entry or a paint's argument.
- **Render tree.** A frame computes only what moves and runs no program code.
- **Inspectable.** The scene JSON shows each node's `paint` stack, its `modifiers` with the active ones marked, its `computed`
  values with `inherited` marks, and its `animations` with property paths such as `paint[0].color`.

### 10.8 Freedom (normative for M7)
ADR 0078 and 0079, with the details in both; spec issue #151.

- **Render thread.** On a display, layout, motion, modifiers, hit testing and the GPU have a thread of their own that never waits for the
  program in a frame. Program code stays single-threaded and handles events in the order they were made. An event whose element is
  gone when it is delivered is dropped. Headless, both sides take turns on one thread, and every step runs to completion.
- **Shaders.** `Shader("gloss.wgsl", {strength = 0.5})` is a paint. The file has a function
  `paint(in: Input, p: Params) -> vec4f` and the struct `Params`, which is checked against the record; a paint without
  parameters, `paint(in: Input) -> vec4f`, is allowed too. `Input` has `pos`, `size`, `scale`,
  `time` and `pointer`. Colors are premultiplied. A `float`, a `Length` and a `Color` of the record can glide with `~`.
- **Effects.** `effect = Shader("dissolve.wgsl", {amount = 0.3}, {margin = 12px})` changes the picture of an element with its children. The
  file has `effect(in: Input, p: Params) -> vec4f` and reads the picture with `content(pos)`. Layout and hit testing do not change.
- **Images.** `Image("start.png", {slice = 6px, fit = Contain})` is a paint, for PNG, JPEG, WebP and SVG (ADR 0091). `fit` is `Stretch` (default), `Contain` or
  `Cover`. A literal path is checked; a computed one is loaded in the background and is empty until then.
- **Fonts.** `font = "Name"` is an inherited text value: a font of the project's `fonts/`, else of the system, else the bundled one.
  On a display system fonts fill in for missing characters. Headless only project and bundled fonts count.
- **Paths** of shaders and images are relative to the project root.
- **Cost.** Pipelines, decoders and font files are loaded at first use; a surface keeps drawing only for a motion or a visible
  shader that reads `in.time`.
- **Inspectable.** The scene JSON shows shaders, effects and images with their parameters and state, and the font used.

### 10.9 Shaders in Kachel (normative for M8)
ADR 0083 and 0084, with the details in both; spec issue #184.

- **A shader is a function.** `Shader(fade, {amount = 1.0 ~ Smooth})` takes the name of a top-level function in place of a path, also
  `looks.fade`. The function takes `(input)` or `(input, p)` and returns a premultiplied `Vec4`; the types of `p` are inferred. WGSL files
  (10.8) stay as the second way.
- **Input.** `input` has `pos`, `size`, `scale`, `time` and `pointer`, and in an effect `content(pos)`.
- **Conversion at the call.** A `Length` arrives as a `float` in logical pixels, a `Color` as a premultiplied `Vec4`.
- **Subset.** Every function a `Shader` call reaches may use numbers, `bool`, vectors, records, tuples, enums without payload, `let`, `var`, `if`,
  `match`, `while`, `for` over `range` and calls. Strings, arrays, maps, enums with payload, closures as values, recursion, `try`, `panic`,
  `state` and services are refused with a diagnostic at the code.
- **On the CPU** the same function is an ordinary one and can be tested with `kachel test`; `float` has 64 bits there and 32 on the GPU.
- **Vectors.** `Vec2`, `Vec3`, `Vec4` of `float` are types of the whole language, with components and swizzles.
  `Vec * float`, `float * Vec` and `Vec / float` are allowed; `float / Vec` is E0301 (ADR 0084). The functions,
  `math.noise` among them, are in `std/math`.
- **Popups.** `effect` is allowed on a `Popup`; its surface grows by `margin`, and a press in the margin counts as outside.

### 10.10 Theming (normative for M10)
ADR 0089 to 0093, with the details in each. Kachel ships capabilities; themes, pickers and transitions are program code.

- **Package state.** `state` and `derived` at the top level, read by everyone who sees the name, written only by the declaring package,
  kept across a hot reload.
- **Background.** `shell.background` opens a surface behind the windows of an output with any element as its root.
- **Pictures.** `Image` also reads JPEG and WebP.
- **Colors.** `kachel/material` gives the Material 3 roles, light and dark, from a picture or from one color, as an ordinary record, in the
  styles `TonalSpot`, `Vibrant`, `Content` and `Monochrome`. `std/color` mixes colors, sets their opacity, makes them lighter or
  darker and reads them from a text.
- **Files.** `std/fs` reads small text files directly, watches a file, writes one without leaving half a file, lists a directory and knows
  the user's directories. `--fake fs=DIR` replaces the real files.

### 10.11 Monitors (normative for M11)
ADR 0094 to 0096, with the details in each. Kachel gives the base; the editor, the monitor profiles and the files for niri are program
code in `examples/bar`.

- **Monitors.** `niri.monitors` lists the connected monitors with their modes, also those that are off. An action changes one at runtime:
  on or off, mode, scale, transform, position, VRR. Custom modes are not offered.
- **Reacting.** `shell.on_change(read, f)` calls `f` as a handler when the value of `read()` changed (ADR 0098).
- **Dragging.** `on_drag` is a prop of every element.
- **Keeping an arrangement.** A shell writes files of its own that niri's configuration includes; it never changes `config.kdl`.
- `--fake niri=FILE` applies the changes and can plug and unplug monitors.

### 10.12 Windows (normative for M12)
ADR 0099 to 0101, with the details in each; spec issue #246.

- **Windows.** `Window` is an element, open while it is rendered; the compositor moves, resizes and closes it like any window. Closing calls
  `on_close`, which is required and decides. `shell.window` in `main` holds windows that belong to no bar. All of it runs in the process and
  on the program thread of the shell.
- **Scrolling (ADR 0100, #252).** `Scroll` shows a part of its children along one axis (`horizontal`, vertical by
  default). The wheel and the touchpad move it; one notch of the wheel is 48 px. The innermost `Scroll` under the
  pointer that can still move in that direction takes the event. The offset belongs to the render side: it moves while a
  handler is busy, and a hot reload keeps it. The scene node of a `Scroll` carries `scroll: {axis, offset, visible,
  content, bar}`. The inspector method `scroll {surface, x, y | node, dx?, dy?}` replies `{"scrolled": {node, offset} or
  null, "hovered"}`.
- **Scrolling: bar and keys (ADR 0100, #253).** The bar is the thumb of a `Scroll`, shown only when its content is longer
  than its box. `bar_width` (length, default 4px; 0px hides it) and `bar_color` (default: the inherited `color` at 40 %
  of its alpha) style it. A press on the thumb drags the bar and clicks nothing; `scroll.bar` gives its place, or null.
  The arrows (48 px), Page Up and Page Down (90 % of the visible part), Home and End scroll the innermost `Scroll` of the
  focus that can still move that way, when no `on_key` took the key and no Ctrl, Alt, Super or Shift is down. The
  inspector `key` replies `scrolled` as `scroll` does. A focus that Tab moves is scrolled into view; a click is not.
  An element with `in_view = true` that is new as such (ADR 0100, settled in #286) is scrolled into view the same way,
  in the frame in which it became new; the focus does not move.
- **Text (ADR 0101, #254).** `TextField` is one line of text the user edits. Its text belongs to the program: `text` is shown, and
  each edit comes out through `on_change` with the whole new text; the cursor and the offset are the render side's. A focused
  field takes its keys before any `on_key` (letters, BackSpace, Delete, the arrows, Home, End, and Return with `on_submit`). A
  press focuses it and places the cursor; `autofocus` gives the focus to a new field. The inspector `type` types into it.
  Selection, copy and paste (ADR 0101, #255): Shift with Left, Right, Home and End selects, Ctrl+A selects all, a drag
  selects, and a double click selects a word. Typing, a paste, BackSpace and Delete replace or remove a selection.
  Ctrl+A, Ctrl+C, Ctrl+X and Ctrl+V are taken before any `on_key`. Copy and paste go through the clipboard of the
  backend: the user's on a display, the run's headless, where the inspector reads and sets it. `selection_color`
  (default: `color` at 30 % of its alpha) paints a selection while the field has the focus. The scene's
  `field.selection` is null or `{start, end}` in clusters. A pasted text becomes one line. The IME is not in M12.
- **Focus (ADR 0101, #251).** Tab and Shift+Tab move the focus over the elements with `focusable` (default: `on_click`, and a `TextField`), in the
  order of the tree, and wrap. A key that no `on_key` takes moves it; Enter and Space click the focused element. A held key repeats
  at the compositor's rate. The modifier `focused` gives the look while the focus is shown. The inspector `key` takes `repeat`
  and replies `clicked` when Enter or Space clicked; the scene lists `focused` under `modifiers`.
- Every part works headless and through the inspector.

### 10.13 D-Bus and the services on it (normative for M13)
ADR 0102 to 0106, with the details in each; spec issue #259.

- **D-Bus (ADR 0102).** `kachel/dbus` calls methods, reads properties and signals as sources, owns names, answers
  methods and sends signals. A command makes a `.kl` file from introspection XML. A served method returns its answer.
  Open types are the enum `dbus.Value`. The system bus is for clients only. A taken name is waited for, not taken away.
  Built in #262: the calls with their values, errors and time limits, `--fake dbus` and the real bus (ADR 0102, "Built
  (#262)"). Built in #263: properties, names and signals as sources and handlers, on the fake and on the real bus (ADR
  0102, "Built (#263)"). Built in #264: `kachel dbus` makes a checked-in `.kl` package from introspection XML, from a
  file or from a service (ADR 0102, "Built (#264)"). Built in #265: served objects (`own`, `serve`, `owns`), and `kachel
  dbus --serve`, which makes the serving side of a package (ADR 0102, "Built (#265)").
- **Notifications (ADR 0103).** `kachel/notifications` does the protocol, expiry, history and "do not disturb". A click hands an activation
  token to the program; `shell.activation_token` gives that token to a click's handler, and niri 26.04 accepts it (ADR 0103, "The check").
  Built in #268: pictures from pixels: `icons.pixels` makes the value of a picture from raw pixels (a `Bytes` with its own form),
  `Image` shows it, and a notification keeps its picture (`image-data`, `image_data`, `icon_data`; ADR 0106, "Built (#268)").
  Built in #267: `kachel/notifications` serves the interface, keeps the notifications and the history, and sends the signals; its
  goldens, the tests on a private bus with `notify-send` and the guide `notifications` are in place (ADR 0103, "Built (#267)").
- **Media (ADR 0104).** `kachel/media` lists the players and names the current one, with values, actions and the cover.
- **Tray (ADR 0105).** `kachel/tray` gives the items and their menus as data.
- **Icons (ADR 0106).** `kachel/icons` finds the file of an icon name by the freedesktop rules, in the theme of the GTK
  settings; `set_theme` and `find_in` as the guide `icons` says. Built in #266 (ADR 0106, "Built (#266)"). `Image` also
  takes pixels that a service received: built in #268 (ADR 0106).
- **Apps (ADR 0112).** `kachel/apps` lists the installed programs (`list`, a source: name in the user's language, icon,
  actions, the terminal flag) from the desktop files of the user and the system, or of `KACHEL_APP_DIRS` (a headless run
  reads only these); the list follows the directories while the shell runs. `start(id, terminal)` and
  `start_action(id, action, terminal)` start a program through `niri.spawn` (ADR 0082) or over D-Bus, and are actions (E0510
  in a binding). Built in #285 (ADR 0112, "Built (#285)"); the guide is `kachel doc guide apps`.
- **Audio (ADR 0113).** `kachel/audio` lists the outputs and microphones of PipeWire (`outputs`, `microphones`, `output`,
  `microphone`, with their volume as `wpctl` shows it and their default), and the streams of the applications (`streams`, with
  a flag for the ones that only listen); all sources, read on a thread of its own. `--fake audio=FILE` gives a fake with a
  script of events (E0513 for a file that is not valid), and `--real audio` connects a run to PipeWire. Built in #287 (ADR 0113,
  "Built (#287)"). Setting (#288): `set_volume(id, volume)` (0 to 1.5, limited without an error), `set_muted(id, muted)` and
  `set_default(id)` are actions (E0510 in a binding), each `Result[(), string]`; a reading after one gives the new value. The
  guide is `kachel doc guide audio`.
- **Backlight (ADR 0114).** `kachel/brightness` lists the displays of `/sys/class/backlight` (`displays`, `display`, with their value from
  0.0 to 1.0 and their maximum level) and sets a level with `set(name, value, callback)` through logind (`SetBrightness` on the system
  bus). The reading follows the kernel's backlight events (a netlink socket, no polling); its socket that cannot open is W0027. `set` is an
  action (E0510 in a binding), and its callback runs once. `--fake brightness=FILE` gives the fake (E0513 for a file that is not valid), and
  `--real brightness` connects a run to the kernel. External monitors (DDC/CI) are not part of it. The guide is `kachel doc guide brightness`.
- **Clipboard history (ADR 0115, #292).** `kachel/clipboard` keeps the texts and pictures copied while the shell runs, in memory: `entries()` is the
  source (newest first; a text's first 1000 characters, a picture's size and a preview of at most 256 pixels a side), and `put`, `remove`, `clear` and
  `set_limits` are actions (E0510 in a binding). Only a program that uses the package records, and a secret copy never. `--fake clipboard=FILE` gives the
  copies (E0513 for a file that is not valid); the inspector's `clipboard.history` answers the history; on a display it hides the content (no `text`, `width`, `height`), and the inspector hides a copied text from every other answer (ADR 0115, point 8; E0050 refuses pictures that show it). On a display it speaks `ext-data-control-v1`, else `wlr-data-control-unstable-v1`; without either W0028 and an empty history. The guide is `kachel doc guide clipboard`.
- The services are written in Kachel where possible and contain nothing that is seen (ADR 0089). `examples/bar` shows it.
- **Acceptance.** Tickets are accepted in the container: by goldens with fakes, against a private bus, and in a niri that runs nested in a
  headless sway. The user checks once, at the end, what needs a real GPU and real programs.

### 10.14 The complete shell (normative for M15)
ADR 0116 to 0118 and ADR 0089 ("Amended for M15"), with the details in each; spec issue #296.

- **D-Bus (ADR 0116).** Objects can be served on the system bus, a served method may answer later, and a program can hold and release a descriptor.
- **Session lock (ADR 0117).** `kachel lock DIR` locks the session first and then shows the Kachel program in `DIR`; a built-in fallback appears
  when the program fails. Only a successful PAM check unlocks. There is no hot reload and no inspector in a real lock.
- **Secret text (ADR 0119).** A `TextField` with `secret = true` shows one dot per character on the screen, and the inspector
  replaces its text by `<secret text>` in every answer. The last text is kept only while the field is there; a `png` is exempt.
- **Idle (ADR 0118).** `kachel/idle` has one source, `longer_than(time)`: whether the user has been idle for that time (at least 1 s). It respects
  programs that keep the session awake. `--fake idle=FILE` gives the times of input; a compositor without the protocol is W0031.
- **In `examples/bar`, as Kachel code:** the packages for power, network and Bluetooth, the control center, the settings window with its JSON file, the
  look of the lock screen, the idle stages and the battery warning.

### 10.15 System services (normative for M16)
ADR 0121 and 0122, with the details in each.

- **Built in, written in Kachel over `kachel/dbus`:** `kachel/network` (NetworkManager), `kachel/bluetooth` (BlueZ), `kachel/power` (UPower, the
  power profiles, logind). `kachel/audio` gains cards, profiles and ports.
- **Measure:** no other program is needed for the system settings of these four. What the system fixes is shown as read-only with its reason.
- **Secrets:** `kachel/network` is a secret agent; the program draws the question, and Kachel stores no secret.
- **Undo:** a change of address, DNS or routes on an active connection goes back after 15 s without a confirmation.
- A headless run changes nothing real. `--fake dbus` and `--fake audio` cover all of it.
- `examples/bar` uses the built-in packages and gets only a tiny demo of each new function. The full pages belong to `prompt` (M18).

## 11. Tooling and agent interfaces

ADR 0010. Every command writes JSON to stdout with `--json` and human-readable text otherwise.

### 11.1 M1 (normative)
- `kachel check [paths…]`: parses, resolves and type-checks.
  ```json
  {"diagnostics": [{
     "code": "E0301", "severity": "error",
     "message": "expected float, found int",
     "file": "bar.kl", "span": {"start": {"line": 3, "col": 14}, "end": {"line": 3, "col": 15}},
     "labels": [{"span": {...}, "message": "float expected because of this annotation"}],
     "notes": ["int and float are never converted implicitly"],
     "fixes": [{"message": "write 1.0", "edits": [{"file": "bar.kl", "span": {...}, "text": "1.0"}]}]
  }], "files_checked": 1}
  ```
  Lines and columns are 1-based; columns count Unicode scalar values; `end` is exclusive. Exit code 0 if there are no
  errors, 1 otherwise.
- `kachel query type-at FILE:LINE:COL`: the type of the innermost expression or pattern there, and its span.
- `kachel query symbols PATH`: top-level items with kind, visibility, inferred type, span and doc comment.
- `kachel query defs FILE:LINE:COL` / `kachel query refs FILE:LINE:COL`: definition and references.
- `kachel annotate PATH [--pub] [--dry-run]`: inserts the inferred signature into every function without one (only
  `pub` functions with `--pub`); with `--dry-run --json` it prints the edits instead.
- `kachel explain CODE`: a longer explanation with a wrong and a corrected example.
- `kachel run PATH`: runs `main`. Program output goes to stdout; a panic goes to stderr, as JSON with `--json`
  (`{"panic": {"code", "message", "file", "span", "stack": [{"function", "file", "span"}]}}`), exit code 101.
- `kachel test [PATH] [--filter s]`: runs `test` blocks; with `--json`
  `{"tests": [{"name", "file", "span", "status": "pass" | "fail", "duration_ms", "panic"}], "passed", "failed"}`.
- `docs/LANGUAGE.md`: a compact reference (target: under 1 000 lines) that fits an agent's context. Every code block in
  it is checked by the test suite, so it cannot drift from the compiler.

Diagnostic codes are stable once released: `E00xx` driver (files, arguments), `E01xx` syntax, `E02xx` names and
packages, `E03xx` types, `E04xx` patterns, `E05xx` runtime panics, `W0xxx` warnings. Every code has an `explain` text
and a golden test.

### 11.2 M2 (normative)
- `kachel render PATH --component Name --props JSON --state JSON --fake SERVICE=FILE --size WxH --out x.png
  [--scale 2]`: renders one component headless, and writes the scene tree as JSON (element type, bounds, properties,
  and for each bound property its current dependencies) next to the PNG.
- M5 (ADR 0067): `kachel render` takes `--at DURATION` (`150ms`, `2s`; E0010 otherwise) for the frame at that fake time,
  with the frames of the timers due on the way, and `--settle` to run the transitions until they end (E0032 after 60 s).
  `--advance MS` stays and means `--at MSms`.
- A running shell opens an inspector socket at `$XDG_RUNTIME_DIR/kachel/<pid>.sock` (JSON-RPC 2.0) with `tree`,
  `state` (read and write), `screenshot` (surface or node) and `click`; `kachel inspect METHOD [args]` is its CLI
  client.
- M5 (ADR 0067): `clock.advance` takes `by=N` (renamed from `time.advance` and `ms` in #122; the clock moves by frames, the motions show their state at each frame
  and at the target) or `settle=true` (frames until no motion runs, E0032 after 60 s); it replies `{"advanced": ms}`.
  A scene node whose motions run carries `animations`: `[{property, from, to, progress, kind}]`, with the property
  paths of section 10.7.
- M5 (ADR 0033 amendment, #117): the prop `on_hover` (`fn(bool) -> ()`) on every built-in element, beside `on_key`. The
  pointer calls it with `false` for each node it leaves (deepest first), then with `true` for each node it enters (root
  down). The same order on the headless inspector and on Wayland. The handlers are not told whether the pointer is over
  them.
- M5 (ADR 0071, #115): the prop `on_key` (`fn({name, text, ctrl, alt, shift, super}) -> bool`) on every built-in element,
  the focus set by clicks, and the bubbling of a key from the focused node to the root (ADR 0071). The inspector method
  `key {surface, key, text?, mods?}` replies `{"handled_by", "focused"}`; an unknown modifier is E0033. The scene marks the
  focused node with `"focused": true`.
- M5 (ADR 0072, #118): the element `Popup {placement, align, offset, on_dismiss, on_hover, on_key, width, height}` with the look of 10.7:
  its children are its content, it takes no room in its parent, and it is a surface anchored to its nearest non-component
  ancestor. The prelude enums `Placement` (`Below` default, `Above`, `Left`, `Right`) and `Align` (`Start`, `Center`
  default, `End`); `offset` is a length (default `0px`). A popup with `on_dismiss` grabs: an outside `click` or `pointer`
  `down` calls it and is consumed, and an unhandled `Escape` calls it. The scene of a popup surface carries `kind`
  `popup`, `parent`, `position` and `grab`; a bar carries `kind` `bar`. The replies of `click`, `pointer` and `key` carry
  `dismissed` (names, in call order) only when a popup was dismissed. On Wayland a popup is an `xdg_popup` (M5-12, #119);
  W0014 there only for a compositor without `xdg_wm_base`.
- M5 (ADR 0073, #120): the element `Panel {position, margin, keyboard, exclusive_zone, width, height, on_dismiss, on_hover, on_key}` with the look of 10.7 (`on_dismiss`: #125):
  a surface of its own, open while it is rendered (`if open then Panel { ... } end`), on the output of the surface that holds
  it. `position` is the prelude enum `Position` (nine places, `TopCenter` default), `keyboard` the prelude enum `Keyboard`
  (`Never`, `OnDemand` default, `Exclusive`), `margin` and `exclusive_zone` lengths (`0px` default: no space reserved; a negative zone
  ignores the zones of the others, #429). On
  Wayland a layer-shell surface; a changed panel moves in place. The scene of a panel surface carries `kind` `panel`,
  `parent`, `output`, `position`, `keyboard` and `exclusive_zone`. The panel is not `shell.panel`: a function called in `main`
  cannot see the state of a click (ADR 0073).
- M5 (ADR 0073 amendment, #125): the prop `on_dismiss` (`fn()`) on `Panel`, beside `on_key`, as on `Popup`. It runs once when
  the panel is dismissed: a press or `click` on another surface of the shell (the press is consumed), an `Escape` that no
  `on_key` handled, or the keyboard focus leaving the panel for a surface that is not the panel or its descendants. A
  leaving panel is never dismissed. The inspector's `dismissed` reply covers the press and the Escape.
- M12 (ADR 0099, #247): the element `Window {title, app_id, on_close, width, height, min_width, min_height}` with the look of
  10.7: an ordinary window of the compositor, open while it is rendered. `on_close` (`fn()`) is required and runs when the
  compositor asks the window to close; nothing else happens then. `width` and `height` are its first size (the size of the
  content without them), and the compositor has the last word on its size. The scene of a window carries `kind` `window`,
  `parent`, `output`, `title`, `app_id` and `min_size`. `shell.window` (#249) holds windows that belong to no output; its element
  is `host-N` with `kind` `host` in the scene. An open window keeps its surface, size and state across a hot reload.
- M5 (ADR 0070, #113): shadows and linear gradients, mixed in premultiplied OKLab, are paint only. They are written as paints
  (section 10.7).
- M5 (ADR 0068 amendment, #124): `KACHEL_REDUCED_MOTION=1` (read once when a shell or a render starts; any other value is off)
  turns Reduce Motion on: the colours and the opacity animate as before, every other animated field jumps to its target, and
  an `if`/`for` element with a `starting` or `exiting` change of geometry fades its opacity over 150 ms instead. The scene of a
  surface has `"reduced_motion": true` at its top level when it is on.
- M5 (ADR 0069, #112): the modifiers `starting` and `exiting` (blocks since M6): `starting` holds the values an element glides
  from when it appears (its first frame, or the `if` or `for` that builds it), `exiting` the values it glides to while it
  leaves. An exiting node stays in the layout with `"exiting": true` in the scene and takes no pointer input; `animations`
  entries of `kind` `starting` or `exiting` carry the same fields. It is removed when its glide is done. A node's identity in
  the scene is stable across frames (ADR 0069). From M10 (ADR 0091, #224), a `starting` glide waits while the element's
  own picture is loading.
- M5 (#111): transforms are paint only: the scene node adds `painted` `{x, y, w, h}` when it differs from `bounds`, `computed`
  shows `translate` (`["8px", "0px"]`) and `scale` when not default. `click`, `pointer node=`, `screenshot node=` and hit
  testing use the painted box.
- M5 (#114): the scene node's `computed` shows `align_self` when set, and a container shows `"wrap": true` when it wraps.
- M5 (#127): `fake.log {service}` replies with the actions the fake of that service recorded so far (E0010 for a service
  without a fake); `reload.status` replies `{generation, pending, ok, diagnostics, ms, compiled}` for the last reload.
- M14 (#277, ADR 0110): `backend` replies `{running, change, instances, reason}` for the engine of the shell;
  `backend.change` asks for the change to compiled code when the run is `KACHEL_CHANGE_AT=ask`.

### 11.3 M3 (normative)
- `--backend=jit|interp|both` on `run`, `test`, `render` and headless runs; `jit` is the default (from M14 on a shell without the
  option starts on the interpreter and changes to compiled code, ADR 0110). `interp` is the
  oracle for differential tests and not documented as a user feature in `docs/LANGUAGE.md`. `both` runs the program
  on both and reports the first difference (output, panic or exit code) as a diagnostic with a stable code and an
  `explain` text, showing both sides.
- `kachel dump PATH --stage=mono|low|clif [--function NAME]`: the program after that stage, as text or with `--json`,
  so that an agent can see what the JIT made of its code. `--stage=low` shows the reference counting plan of each
  instance (ADR 0054): its parameters `owned` or `borrowed`, `dup`/`move`/`borrow` at each read of a local, `drop` of the
  owned slots at exits, `drop_reuse` at a `match` with a reuse arm and `reuse` at the constructor it builds, `reuse` at
  an in-place record update, and `tail`/`tail call` at tail calls.
- `kachel bench PATH [--runs n] [--backend b]`: runs `main` of every program in PATH (a file or a directory of
  benchmark programs; no new syntax) n times and reports, with `--json`,
  `{"benches": [{"name", "backend", "runs", "compile_ms", "run_ms": {"min", "median"}}]}`. The repo keeps C references
  of the benchmarks, compiled with `-O2` in the devshell, for the 2× comparison. `--compile-only` measures `compile_ms` alone
  (`runs: 0`, `run_ms: null`), also for a program with a shell. A PATH without a benchmark program is E0021 (ADR 0056).
- `KACHEL_PERF_MAP=1` (ADR 0057, 83-A): the JIT appends a perf JIT map of the compiled functions to `/tmp/perf-<pid>.map`, for profiling a `kachel bench` or `kachel run --backend=jit` with `perf record`. Diagnostic only; it changes no output.
- `KACHEL_FRAME_LOG=FILE` (#126): `kachel run` appends one JSON line per frame that draws a surface (time, wall and CPU time, the presents' share, and the surfaces with their layout, whether they were presented and the number of nodes the program changed in them); see `docs/guides/tools.md`. Diagnostic only; it changes no output.

### 11.4 M4 (provisional until the M4 spec is done)
- Inspector `pointer {surface, x, y | node, action}` with `action` one of `move`, `down`, `up`, `leave`: sets the
  hover and pressed state that the modifiers of section 10.7 read, headless and on Wayland; `click` stays as a shorthand.
  `tree` and `screenshot` show the result; every scene node carries `hovered` and `pressed`.
- The scene JSON shows each node's properties and its computed values (inherited ones marked `inherited`), see 10.7.
- `kachel doc` (ADR 0061): the embedded packages, `kachel doc PKG[.NAME]` (E0027 for an unknown one); `kachel doc guides`
  and `kachel doc guide NAME` print the feature guides of `docs/guides/` (E0031 for an unknown name, ADR 0061 amendment).

### 11.5 Later (provisional)
An MCP server over the inspector
socket with `eval`, `reload`, `logs`, `perf`; recording and replaying source event streams;
`kachel snapshot` for image comparisons. With the MCP server (M5): `find` (nodes by text, key or a stable element id
instead of index paths) and a revision in `tree` results that `click` and `pointer` may send, so that an action on a
stale tree is refused (ideas from the rune framework, `.scratch/recherche.md`). Done in M5 (#121): `find`, the element `id`, the revision and E0034, see ADR 0031 (amendment of 2026-12-21) and `docs/guides/inspector.md`. Done in M5 (#123): `kachel mcp` with one tool per inspector method, attached or headless, see ADR 0074.
- `record` for a running shell on a real clock, and automatic findings (an element that jumps, siblings that change their order), after
  M8 (ADR 0085).

### 11.6 M8 (normative for M8)
- **`record`** (ADR 0085), an inspector method and an MCP tool: does an action and captures the surfaces on the fake clock until they
  rest, or for a fixed time with `for=2s`. It gives a film strip as one PNG (12 frames by default, at most 48, each with its time,
  cropped to what changes) and the course of the moving elements as JSON.
- **`kachel dump --stage=wgsl [--function NAME]`** prints the WGSL made from Kachel shaders (ADR 0083).
- **Command line.** The commands and flags stay as they are and are parsed with clap: `--help` for each command, `--version`, errors
  that name the argument and suggest a similar one. A malformed command line stays E0024 with exit code 2.
  `kachel completions bash|zsh|fish` prints the completions of a shell.
  Growth: the stripped release binary (`cargo build --release -p kachel-cli`, then `strip`) grows from 30,809,704 bytes
  (M8 before #185) to 31,602,184 bytes with clap, +792,480 bytes (+2.6 %), and to 32,214,488 bytes at the end of M8 (+4.6 %).

### 11.7 M9 (normative for M9)
- **`kachel lsp`** (ADR 0086): the language server over stdin and stdout. Its project root is the longest root that the client
  names in `initializationOptions.roots` and that contains the file; else the nearest directory upwards with a `main.kl`; else
  the file is a project of its own (checked as `kachel check FILE`). The unsaved texts of open buffers are checked; the quick
  fixes of a diagnostic are offered as `textDocument/codeAction`.
- **`kachel query complete FILE:LINE:COL`** and **`kachel query rename FILE:LINE:COL NAME`**, with `--json`: what the LSP offers, for
  agents. `rename` refuses record fields, a project with errors and a name that clashes.
- **`kachel fmt [--check] [--json] PATH`** (ADR 0088) keeps the line breaks and has no settings. `--check` has exit code 3 if a file is not
  formatted; 1 is an error.
- A syntax error does not hide the type errors of its function, its package or the packages that import it (ADR 0087). Queries answer in
  such a package too. The name after a `.` and the type after a `:` are on the same line as the `.` or `:` (ADR 0013).
- **Neovim plugin** `editors/nvim` (ADR 0086): file type, highlighting, indentation, folds and text objects, the client of `kachel lsp` and
  `:Kachel explain`, `annotate` and `run`; the package `kachel-nvim` (flake).
- Growth: the stripped release binary grows from 32,214,488 bytes (the end of M8) to 33,136,392 bytes at the end of M9 (+2.9 %).

### 11.8 M10 (normative for M10)
- `--fake fs=DIR` replaces the files that `std/fs` reads and writes, and the user's directories, by a directory (ADR 0093).
- `kachel inspect` shows the package state and sets it with `state.set`; `record` and `wait` wait for the pictures of the frame.
- Growth: the stripped release binary grows from 33,137,032 bytes to 34,326,712 bytes at the end of M10 (+3.6 %).

### 11.9 Functions of a running shell (ADR 0111, #283, normative)
- A program offers a function with `calls.offer(target, name, f)` from `kachel/calls`: an action, called directly, E0510 in a
  binding. The parameters of `f` are `string`, `int`, `float` or `bool`; its result is `()`, one of these, or `Result[r, string]`
  with `r` one of these five. Another type is E0349, `calls.offer` as a value E0350. A target or name that is empty, has white
  space or starts with `-` panics with E0517; a second offer of the same target and name panics with E0516.
- The offers belong to the generation of the program: a reload replaces them, and a request that waits during a reload is
  answered by the new generation. The offers are kept by the scheduler, and a change to compiled code carries them.
- The inspector methods are `call {target, name, args}`, with `args` strings as typed or JSON values of the type, and
  `call.list`, which answers `{"pid", "shell", "functions"}` (the absolute path of the program given to `kachel run`, and each
  offer's parameters with their names, null when unnamed, and result type). E0046 (no target or function), E0047 (the
  arguments), E0048 (the function answered `Err`). A panic is a panic error. A `call` whose caller has closed its connection,
  or has half-closed its writing side, is not run.
- `kachel call TARGET FUNCTION [ARGS...]` and `kachel call --list` are the client (`crates/kachel-cli/src/call.rs`). Options
  `--json`, `--shell PATH`, `--pid PID`, `--socket PATH` (the last three exclude each other). The shell is the only running one;
  with several, `--shell` (a program's path, or the directory of its project as `kachel run DIR` reads it) or `--pid` names one:
  E0011 when none runs or none matches, E0012 when several do. The answer waits 5 s; after that E0049.
- Its exit codes: 0 for an answer, 1 for an error, 2 for a usage error. A result `()` prints nothing; a string is printed as it
  is; other values as Kachel prints them, each with a line end. `--json` prints `{"result": VALUE}` or `{"error": {"code",
  "message"}}`.
- `kachel call` does not load the renderer or start the compiler: its start is the process of the command with the sockets of
  the shell (ADR 0111, "Measured").

### The session lock (ADR 0117)
- `kachel lock [DIR]` locks the session with `ext-session-lock-v1`, one surface per output, and shows the program in `DIR`, or the built-in
  fallback without a `DIR` or when the program has errors. Keys typed before the first frame are kept for it. Only a password
  that PAM grants (service `kachel`, else `login`) unlocks; every other end leaves the session locked. Exit codes: 0 after the unlock, 1
  otherwise. E0519: the password cannot be checked, nothing is locked; E0520: the compositor does not give the lock.
- The fallback also takes over when the program panics in `main` or in a component, ends without a screen, shows nothing for 5 s, does not
  answer for 5 s, when its process dies, and on Ctrl+Alt+Escape. W0030 gives the reason on stderr. A panic in a handler ends nothing. The
  session stays locked throughout: a parent process starts the lock again.
- `kachel lock [DIR] --headless --fake lock=FILE` is the run for tests and agents, with the inspector; a display refuses fakes, the inspector
  and `--backend` (E0010).
- `kachel/lock` has `screen(f)`, `check(password, callback)` and `linger(time)` (the leaving motion, at most 1 s), only inside `kachel lock` (E0518);
  `start(program)` is for a shell: niri starts `kachel lock PROGRAM`, so the lock outlives the shell.

## 12. Shell domain after M2 (provisional)

- Surfaces: layer-shell (bars, panels, OSD, notifications, desktop widgets, wallpaper), session-lock, popups with
  positioning, keyboard focus modes.
- **Monitor management:** section 10.11.
- Services: PipeWire, MPRIS, NetworkManager, BlueZ, UPower, logind, PAM, polkit, notifications (server), tray (server),
  clipboard, freedesktop icons and `.desktop` files.
- Configuration: the fields and the window are program code; the file is kept by `kachel/settings` from M17 on (ADR 0121).
- Theming: section 10.10. Themes are program code; there are no templates for other programs (ADR 0089).
- Plugins: none; a foreign widget is an imported package (ADR 0089, "Amended for M15").
- Look and motion: section 10.7 (ADR 0076, 0077); GPU rendering with wgpu (ADR 0037); custom shaders, images and fonts in M7
  (ADR 0079).

## 13. Milestones

| | Milestone | Done when |
|---|---|---|
| M1 | Language | The language of sections 3–8 (without M2 parts) runs: `check`, `query`, `annotate`, `explain`, `run` and `test` via the interpreter; every diagnostic code has a golden test and an explain text; `docs/LANGUAGE.md` exists and its examples are tested |
| M2 | First bar | A layer-shell bar per output on niri with workspaces and a clock, CPU rendering, hot reload, `std/proc`, `std/json`, `std/re`, `kachel render`, the inspector socket, fake niri |
| M3 | Speed | Cranelift JIT for the whole language with RC, borrowing and reuse, guaranteed tail calls, one runtime value layout for both backends (ADR 0035, 0036); the interpreter is the differential-test oracle; fib, n-body and array loops within 2× of C `-O2`; the sample bar compiles in under 150 ms, a hot reload of one file in under 100 ms |
| M4 | Styles and GPU | typed style utilities in `kachel/style` with hover and pressed modifiers (ADR 0033), main-axis alignment, pointer input in the inspector and on Wayland, the wgpu renderer with headless lavapipe replacing tiny-skia (ADR 0037), all goldens migrated once, idle VmRSS of the sample bar under 40 MB |
| M5 | Motion and panels | animations (style transitions and animated bindings on one frame clock, headless on fake time), popups and panels, keyboard input without a text field, shadows, linear gradients, `self_*`, `flex_wrap`, the MCP server with `find` and revisions; incremental layout and damage rectangles deferred after a measurement (ADR 0075; paint-only frames and a text measurement cache came first, in M4) |
| M6 | Look and motion | named properties and paint stacks instead of style utilities (ADR 0076), motion with `~` (ADR 0077), the retained render tree (ADR 0078); `kachel/style`, `kachel/motion` and `Button` are gone; the calendar's slide under 7 % CPU on the user's niri (ADR 0078) |
| M7 | Freedom | the render thread (ADR 0078), WGSL shaders as paints and as `effect`, images, fonts (ADR 0079); a Windows XP taskbar as the demo |
| M8 | Shaders in Kachel | shaders written as Kachel functions (ADR 0083), vector types and `math.noise` (ADR 0084), `record` for agents (ADR 0085), the CLI on clap with completions; the shaders of the examples are Kachel code, and a paper shell with a tearing popup as the demo |
| M9 | Editor | `kachel lsp` (ADR 0086), error nodes (ADR 0087), `kachel fmt` (ADR 0088), a tree-sitter grammar and a Neovim plugin; the user works on `examples/bar` with them in their own Neovim |
| M10 | Theming | package state (ADR 0090), background surfaces, JPEG and WebP (ADR 0091), `kachel/material` and `std/color` (ADR 0092), `std/fs` (ADR 0093); in `examples/bar` the user picks a wallpaper or Catppuccin and light or dark, the shell glides to the new colors and remembers the choice, all in Kachel code |
| M11 | Monitor management | `niri.monitors` and its action (ADR 0094), files that niri includes (ADR 0095), `on_drag` (ADR 0096), a reload of `examples/bar` under 100 ms (#233); in `examples/bar` the user arranges monitors with the mouse, an unconfirmed change goes back, a known set of monitors gets its arrangement back, and niri's border colors follow the theme, all in Kachel code |
| M12 | Windows | ordinary windows (ADR 0099), `Scroll` (ADR 0100), `TextField`, focus by Tab and the text clipboard (ADR 0101); in `examples/bar` the monitor editor is a window that outlives an unplugged monitor, and the wallpaper picker is a window with a search field and a scrolling list; with its windows closed the bar costs no more than before |
| M13 | D-Bus | `kachel/dbus` as client and server with generated types (ADR 0102), notifications (ADR 0103), media players (ADR 0104), the tray with menus (ADR 0105), icon names and pictures from pixels (ADR 0106); in `examples/bar` toasts, a history, the tray and the current title; accepted in the container against a real bus and a nested niri, then once by the user |
| M14 | Launcher and audio | the first frame of `examples/bar` on the interpreter with the change to the JIT in place (ADR 0110), `kachel call` (ADR 0111), `kachel/apps` and a fuzzy search for any list (ADR 0112), `kachel/audio` over PipeWire (ADR 0113), `kachel/brightness` and an OSD (ADR 0114), `kachel/clipboard` (ADR 0115); in `examples/bar` a launcher opened by a niri key, an audio panel, the OSD and the clipboard history; accepted headless on the server, then once by the user |
| M15 | Complete shell | objects on the system bus, later answers and held descriptors in `kachel/dbus` (ADR 0116), `kachel lock` with PAM (ADR 0117), `kachel/idle` (ADR 0118); in `examples/bar` a control center (network, Bluetooth, power), a settings window, a lock screen and idle stages; the session is locked in under 500 ms; the bar at rest needs at most 5 MB more than after M14; accepted headless on the server, then once by the user on their laptop |
| M16 | System services | `kachel/network`, `kachel/bluetooth` and `kachel/power` built in, with all system settings of their services (ADR 0121), a secret agent and changes that undo themselves (ADR 0122), cards, profiles and ports in `kachel/audio`; `examples/bar` uses them; accepted headless on the server, then once by the user on their laptop |
| M17 | System capabilities | the built-in packages cost next to nothing at the start (#337), decoding in generic functions (ADR 0124), `kachel/system` (load, temperatures, processes), `kachel/nightlight`, `kachel/polkit`, `kachel/settings`, `std/http` (ADR 0125), external monitors in `kachel/brightness`, the spectrum in `kachel/audio`, time zone, language (shown only), keyboard layout and Caps Lock (ADR 0121); accepted headless, then once by the user on desktop and laptop |
| M18 | Validation shell | `prompt` (ADR 0123) with the scope of Noctalia and DankMaterialShell, written from the documentation alone, a package of the flake and the user's daily shell within its budgets; the findings are recorded and gone through with the user |

The order was reviewed with the user after M2 (2026-12-19); M4 of the first plan was split into M4 and M5. Before M5
(2026-12-21) `serve`, the LSP and theming from the wallpaper moved out of M5 into a new M6; later milestones moved by one.
Before M6 (2026-12-22) the styles were decided again (ADR 0076 to 0079): two new milestones, M6 and M7, came before "Editor and
theming", which builds on the syntax; later milestones moved by two. After M7 (2026-12-23) "Shaders in Kachel" became M8, and the
later milestones moved by one. Before M9 (2026-12-23) "Editor and theming" was split into M9 and M10; later milestones moved by one.
`kachel serve` was dropped (ADR 0086). In the M10 session (2026-12-24) the theme templates were dropped (ADR 0089).
In the M12 session (2026-12-25) "Windows" became M12, and "Daily shell" and "Complete shell" moved by one; isolated parts left the plan
(ADR 0099, section 14).
In the M13 session (2026-12-26) "Daily shell" was split into M13 "D-Bus" and M14 "Launcher and audio"; "Complete shell" became M15.
In the M14 session (2026-12-27) the start on the interpreter (#277) and `kachel call` joined M14.
In the M15 session (2026-12-29) plugins and a built-in settings system were dropped, idle joined M15, and the services of the control center became
example code (ADR 0089, "Amended for M15"). The validation shell (section 14) comes after M15.
In the M16 session (2026-12-31) the services became built in, and M16 "System services", M17 "System capabilities" and M18 "Validation shell" were
planned (ADR 0121 to 0123). Spec issues: #316, #334 and #335; the tickets of M17 and M18 are cut when the milestone before them is done.
In the M17 session (2027-01-01) #337, decoding in generic functions (ADR 0124), the spectrum and Caps Lock joined M17, and `std/http` grew (ADR 0125).
In the M18 session (2027-01-02) the validation shell got two stages, and the drafts of its look became its first ticket (ADR 0123).

## 14. Open questions
- A built-in display that was turned off at the dock stays dark when the dock is taken away while the shell does not run (M11, ADR 0095).
- Glass effects that read what is behind a surface (after M7, ADR 0079).
- Video as an element, wanted by the user for backgrounds (ADR 0091): needs a decoder (ffmpeg or GStreamer), best in hardware, and a
  surface that draws all the time.
- **Isolated parts and several programs (no milestone):** a handler that never returns stops all program code, and a crash of the runtime, of
  native code or of a graphics driver ends the whole process. Discussed for M12 and put off by the user (ADR 0099). What the session found:
  - Threads help against a part that hangs, but not against a crash; only a process per part contains that. Its cost in memory and start
    time is not measured.
  - The way that was sketched: a part is a program of its own with a `main`; a project holds several, named in a `kachel.toml`, that share
    packages; package state can be shared between them as `serde` values; one program starts and supervises another.
  - Noctalia v5 (looked at on 2026-12-25, commit 4990542) is one process. Its Luau plugins run on worker threads with 25 ms of CPU time for a
    call, and are turned off after repeated timeouts or errors.
- **Validation shell (user), now M18 (ADR 0123):** once the shell domain is complete, a large, complex shell is written in Kachel to check
  whether the language and its built-ins suffice and what is missing. Points to check there: units and colors
  (ADR 0019), in particular arithmetic with units (`2px * 3px` is allowed, `width * 2` is not; a `scale(l, f)`
  built-in or "unit times float" are candidates); single-line strings (whether multi-line raw strings are needed for
  help texts, templates and commands); and whether isolated parts are needed.
  - Nothing is copied from `examples/bar` (ADR 0123). What a copy would have taken before M16 and M17 (looked at in #314): `network` (about 1200 lines), `bluetooth` (1100), `power` (430) and `settings` (530)
    use only `kachel/*` and `std/*`, so a second shell takes them unchanged, but for the path of the settings file and their own fields. More than
    3000 lines that every shell needs are a sign that they belong into `kachel/*`; the settings (reading, checking, writing, a broken file) are the
    clearest case, since only their fields differ. `control.kl` and `preferences.kl` are the look of the bar and need its `theme`: not to copy.
- Rasterizer, text and layout libraries (spike at the start of M2).
- Exact APIs of built-in services and elements (M2 tickets).
