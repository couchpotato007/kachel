# Vectors

`Vec2`, `Vec3` and `Vec4` are built-in types: vectors of `float` components (ADR 0084). They are not limited to shaders.

## Making

`vec2(x, y)`, `vec3(x, y, z)` and `vec4(x, y, z, w)` make them. Each argument is a `float` or a vector, and the components
must add up to the number asked for: `vec4(rgb, 1.0)` with `rgb: Vec3`, or `vec4(a, b)` with two `Vec2`. `vec4` also takes
one `Color`, which gives its four components premultiplied, each from 0 to 1. A maker is only called: `let f = vec2` is
refused, and `fn(x, y) vec2(x, y) end` is the function to write instead.

## Components and swizzles

`v.x` is a `float`. A swizzle of two to four letters is a vector: `v.yx`, `v.xx` and `v.wzyx` are all allowed, and only
the letters the vector has (`x`, `y` for a `Vec2`; `z` for a `Vec3` or more; `w` for a `Vec4`).

## Assigning

In a `var` and in a `state`, one component is assigned, also deeply: `v.y = 2.0`, `v.z += 1.0` or `p.pos.x = 1.0`. A
swizzle of several letters cannot be assigned.

## Operators

`+`, `-`, `*`, `/` and `%` work between two vectors of one type, per component, with the float meaning of each. Unary `-`
negates each component. `==` and `!=` compare every component. Two vectors of different sizes do not mix at all.

A vector times or divided by a `float` is a vector, and so is `float * Vec`. `float / Vec` is an error (E0301). A number
whose type is still open beside a vector is a `float`, so `v * k` in `fn scale(v: Vec2, k)` takes a `float`; write `k:
Vec2` to make it a vector. An `int` never mixes with a vector: `v * 2` is `v * 2.0`.

```kachel run
fn scale(v: Vec2, k)
  v * k
end

pub fn main()
  let p = vec2(1.0, 2.0)
  var q = 2.0 * p
  q /= 4.0
  print(show(scale(p, 3.0)))
  print(show(q))
end
```

```output
vec2(3.0, 6.0)
vec2(0.5, 1.0)
```

```kachel error=E0301
pub fn main()
  let p = vec2(1.0, 2.0)
  print(show(1.0 / p))
end
```

Vectors have no `<` and no `hash`: a vector is not a map key. `min`, `max` and `clamp` work per component (see below).

```kachel run
pub fn main()
  let p = vec2(1.0, 2.0)
  let v = vec4(p, vec2(3.0, 4.0))
  print(show(v))
  print(show(v.wzyx))
  var q = vec3(0.0, 0.0, 0.0)
  q.z = 0.5
  print("{show(q)} {show(p == vec2(1.0, 2.0))}")
end
```

```output
vec4(1.0, 2.0, 3.0, 4.0)
vec4(4.0, 3.0, 2.0, 1.0)
vec3(0.0, 0.0, 0.5) true
```

```kachel error=E0341
pub fn main()
  let p = vec2(1.0, 2.0)
  print(show(p.z))
end
```

## Text and JSON

`show` gives `vec2(1.0, 2.0)`. In JSON a vector is an array of exactly its components, `[1.0,2.0]`, for `json.encode`,
`json.decode`, and the `state` of a shell that the inspector reads and sets (`kachel inspect state.get`).

## Vector forms of the functions

The functions of `std/math` and the built-ins `min` and `max` have a form for vectors (ADR 0084). A call takes the form of
the size of the vector among its arguments: `math.mix(a, b, 0.5)` with `a: Vec3` is the `Vec3` form. The number form is
what a call with numbers takes, as it did before.

| function | number form | vector form (V = `Vec2`, `Vec3` or `Vec4`) |
|---|---|---|
| `mix(a, b, t)` | `a + (b - a) * t` | `a`, `b`: V; `t`: `float` |
| `step(edge, x)` | 0.0 below `edge`, else 1.0 | all V |
| `smoothstep(lo, hi, x)` | smooth from `lo` to `hi`; equal limits give `step` | all V |
| `fract(x)` | `x - floor(x)` | V |
| `length(v)`, `normalize(v)` | none | V; the zero vector normalised is the zero vector |
| `distance(a, b)`, `dot(a, b)` | none | V |
| `min`, `max`, `clamp` | as built in | all V, per component |
| `abs`, `fabs`, `floor`, `ceil`, `round`, `trunc`, `sqrt`, `sin`, `cos`, `exp` | as in `std/math` | V, per component |

A function without a number form (`length`, `normalize`, `distance`, `dot`) needs a known vector: a parameter without a type
is E0344, and so is the function as a value. Write the type, `v: Vec2`, or a function that takes the vector. The public
`length` and the others are the `Vec2` form, and `Vec3` and `Vec4` work too. A `float` beside a vector in a call that takes
the vector form is E0301, and the note names the form.

```kachel run
import "std/math"

pub fn main()
  print(show(math.mix(vec2(0.0, 10.0), vec2(10.0, 20.0), 0.5)))
  print(show(math.normalize(vec2(0.0, 2.0))))
  print(math.distance(vec2(1.0, 1.0), vec2(4.0, 5.0)))
  print(show(min(vec3(1.0, 5.0, 3.0), vec3(2.0, 4.0, 3.0))))
end
```

```output
vec2(5.0, 15.0)
vec2(0.0, 1.0)
5.0
vec3(1.0, 4.0, 3.0)
```

```kachel error=E0344
import "std/math"

fn size(v)
  math.length(v)
end

pub fn main()
  print(size(vec2(1.0, 2.0)))
end
```

## Noise

`math.noise(p: Vec2): float` is smooth value noise from 0 to 1. The same place always gives the same value, also for negative
and large places, because it hashes the whole numbers of the cell of `p` with integer arithmetic. Layers of noise are a loop:
each layer has twice the frequency and half the weight of the one before.

```kachel run
import "std/math"

fn layers(p: Vec2): float
  var sum = 0.0
  var weight = 0.5
  var q = p
  for i in range(0, 3) do
    sum += weight * math.noise(q)
    weight /= 2.0
    q *= 2.0
  end
  sum
end

pub fn main()
  print(layers(vec2(0.5, 0.25)))
end
```

```output
0.36054286041738753
```
