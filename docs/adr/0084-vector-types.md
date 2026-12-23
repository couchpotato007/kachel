# 0084: Vector types, mixed arithmetic and noise

Date: 2026-12-23 · Status: accepted (decided by the user in the M8 grilling session). To be implemented in M8. The points
under "Details" are proposed (decided by Claude, for review).

## Context
Shaders written in Kachel (ADR 0083) are unreadable without vectors. ADR 0005 refuses user-defined `+` on vectors, and the
arithmetic operators want the same type on both sides. The guiding principle asks for built-ins instead of user abstractions.

## Decision
1. **`Vec2`, `Vec3` and `Vec4` are built-in types of the whole language**, always of `float`, made by `vec2(x, y)` and so on. They have
   components (`v.x`) and swizzles (`v.xy`). They are not limited to shaders; that would make two languages again.
2. **A vector and a `float` mix** in `Vec * float`, `float * Vec` and `Vec / float`. `+` and `-` want equal vector types. Where the type of the
   other operand is still open, it is a `float`; whoever wants a vector there writes the type. Units keep their rule: `width * 2` stays
   an error (ADR 0019).
3. **The functions are in `std/math`**, not in a package of their own and not without an import. New: `mix`, `step`, `smoothstep`, `fract`,
   `length`, `distance`, `dot`, `normalize`. `min`, `max`, `clamp`, `abs` and the like work per component on vectors. `kachel doc std/math` says
   which functions run on the GPU.
4. **`math.noise(p: Vec2): float`** is built in: smooth noise from 0 to 1, always the same value for the same place. Layers of noise are
   written by the user with a loop.

## Details (proposed)
- `Vec * Vec` and `Vec / Vec` of equal types work per component, as in WGSL.
- Vectors have `eq` and `show`, but no `ord` and no `hash`. Components are named `x y z w` only. In a `var`, one component can be assigned.
- `vec4` also takes a `Color` and gives it premultiplied (ADR 0083).
- The noise is hashed with integers, because the usual `fract(sin(...))` differs from one GPU to the next.

### Details decided in #188 (M8-04), proposed
- **Making (point 3).** `vec2`, `vec3` and `vec4` are built-ins without an import. Each argument is a `float` or a
  vector and the components must add up to the number asked for; an argument whose type is still open is a `float`.
  `vec4` also takes one `Color`, premultiplied with the formula of ADR 0079 (`value_ops::premultiplied`, the same
  arithmetic in the JIT). A maker is only called: as a value it is E0343. A wrong number of components is E0342.
- **Assigning (point 5).** One component is assigned in a `var` or a `state`, also deeply. A swizzle of several letters
  cannot be assigned (E0343).
- **Operators (point 6).** `+ - * / %` between equal vector types are per component, with the float meaning of each, and
  unary `-` negates each component. `==` and `!=` compare per component. `num` is satisfied by vectors, so `fn twice(a)
  a + a` takes a vector. Vectors have no `ord` and no `hash` (E0310). A vector and a `float` do not mix (#189).
- **Texts (point 7).** `show` gives `vec2(1.0, 2.0)`. JSON is an array of exactly the components (E0006 for another
  shape).
- **Diagnostics.** E0341 for a component or a swizzle the vector does not have; E0342 for a wrong number of components;
  E0343 for a maker used as a value or a swizzle assigned. Two vectors of different sizes are E0301 with a note.

### Mixed operands decided in #189 (M8-05), proposed
- **The rule** is in `numeric` (sema) and decides by what is known at that place, left to right. For `*` and `/` only:

  | left | right | `*` | `/` |
  |---|---|---|---|
  | `Vec` | `float` | `Vec` | `Vec` |
  | `float` | `Vec` | `Vec` | E0301 |
  | `Vec` | open | the open right operand is `float`; `Vec` | the same |
  | open | `Vec` | the open left operand is `float`; `Vec` | the open left operand is `Vec` (as before) |
  | `Vec` | `Vec` | equal types (as in #188) | equal types |

  Everything else keeps the rule it had: `+ - %` want equal types, and two open operands stay one type with `num`. A
  program without vectors infers the same types as before (goldens of `check`, `query` and `annotate`).
- **A compound assignment** (`v *= f`, `v /= f`) has a vector target and a `float` or open value. An open target with a
  vector value becomes that vector; a `float` target with a vector value is an error.
- **Messages.** A vector beside an `int` is E0301 with the note and fix of the int/float pair (`2` becomes `2.0`). A
  `float` beside a vector anywhere is E0301 with the note "a number beside a vector is a `float`; where a vector is
  meant, write the type". `1.0 / v` is E0301 with the note to write `vec2(1.0, 1.0) / v`.
- **Runtime.** A mixed operation is the ordinary `Binary` of the typed program, with one `float` operand that every
  component of the vector takes. Each operand is evaluated once, left to right, on both backends.

## Consequences
- Inference gets a rule for mixed operands that depends on what is known (the table above); an error there says how to
  annotate.
- Both execution backends and the generated WGSL implement the same functions; the golden cases compare them within a tolerance.
