<!--
Code blocks in this file are checked by crates/kachel-cli/tests/language_md.rs.
- A fenced block with the info string `kachel check` must check with no diagnostics.
- A fenced block with the info string `kachel error=CODE,CODE` must produce exactly these diagnostic codes.
- A fenced block with the info string `kachel run` is run and must exit 0. It must be followed directly by a
  fenced block with the info string `output`, which holds the exact expected stdout.
- A `kachel` block with any other mode fails the check. Other info strings (sh, text, json, output) are not checked.
-->

# Kachel language reference

This is the compact reference for Kachel. It describes what the compiler accepts today. Each section is
added with the ticket that implements it.

## Functions, values and operators

A program is a file of items. A function is `fn NAME(PARAMS) [: TYPE] ... end`. Parameters and the
result take an optional type annotation; `int` and `bool` are the types so far, and a function without a
result type returns `()`. A top-level `let` names a value; a `let` inside a function names a local.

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
end
```

```output
55
true
```

Numbers are `int` (64-bit signed): `42`, `1_000`, `0xff`, `0b1010`. Operators are `+ - * / %` and unary
`-` on `int`; `/` truncates toward zero and `%` has the sign of the dividend. Comparisons `== != < <= > >=`
compare two `int` values, or two `bool` values for `==` and `!=`. `and`, `or` and `not` work on `bool`
and short-circuit. `print` writes a value and a newline. A function is called with its arguments in
parentheses, and the number of arguments must match.

`if` is an expression with `then`, `elseif`, `else` and `end`. A block (`do ... end`) is an expression
too: its value is the last expression in it, or `()` if it ends in a statement. An `if` without `else`
has type `()`, so its branches must be `()`.

```kachel run
pub fn main()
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
-1
-7
```

`return` leaves the function with a value (or `()` without one). It can only appear inside a function.

```kachel check
fn sign(n: int): int
  if n < 0 then
    return -1
  end
  if n == 0 then
    return 0
  end
  1
end
```

A mismatch between the expected and the found type is `E0301`. Names that do not exist are `E0201`.

```kachel error=E0201,E0301
pub fn main()
  print(missing + true)
end
```

Integer overflow (`E0501`) and division by zero (`E0502`) stop the program at run time. The program output
printed so far stays on stdout; the panic goes to stderr with its location and the stack of calls, and the
exit code is 101. With `--json` the panic is one line of JSON on stderr.

```text
panic[E0502]: division by zero
  at half (divzero.kl:2:3)
  at main (divzero.kl:6:9)
```
