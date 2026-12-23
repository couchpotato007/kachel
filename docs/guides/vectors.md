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

Vectors have no `<`, no `min` or `max`, and no `hash`: a vector is not a map key.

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
