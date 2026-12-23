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

## Consequences
- Inference gets a rule for mixed operands that depends on what is known; an error there must say how to annotate.
- Both execution backends and the generated WGSL implement the same functions; the golden cases compare them within a tolerance.
