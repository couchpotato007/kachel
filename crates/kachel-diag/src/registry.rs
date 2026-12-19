//! The registry of diagnostic codes. Every code has a title and an explain text (`kachel explain CODE`).

/// What the registry knows about one diagnostic code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeInfo {
    pub code: &'static str,
    pub title: &'static str,
    pub explain: &'static str,
}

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
spelling, or define the name. Top-level items can refer to each other in any order.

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
",
    },
    CodeInfo {
        code: "E0202",
        title: "name is already defined",
        explain: "\
E0202: name is already defined

Two top-level items of one file have the same name. Each top-level name must be unique in its file.

Wrong: `area` is defined twice.

    fn area() 1 end
    fn area() 2 end

Corrected: give the second one a different name.

    fn area() 1 end
    fn perimeter() 2 end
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
        code: "E0310",
        title: "type does not support operator",
        explain: "\
E0310: T does not support OP

The arithmetic operators `+ - * / %` and unary `-` work on `int` and `float`, and on no other type.
The message names the type of the operand and the operator. For `string`, `+` does not join strings:
use `..` for that.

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
            let covered = golden_texts
                .iter()
                .any(|t| t.contains(&json) || t.contains(&text));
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
        let codes = [
            CodeInfo { code: "E1", title: "t", explain: "e" },
            CodeInfo { code: "E2", title: "t", explain: "e" },
        ];
        let golden = vec![
            r#"{"diagnostics": [{"code": "E1"}]}"#.to_string(),
            "x.kl:1:1: error[E2]: m\n".to_string(),
        ];
        assert!(missing_coverage(&codes, &golden).is_empty());
        assert_eq!(missing_coverage(&codes, &[]), vec!["E1", "E2"]);
    }
}
