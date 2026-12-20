//! The Cranelift JIT of Kachel (ADR 0035, ADR 0039). It compiles the typed IR of `kachel_ir::Program` to machine code and
//! runs it. A program, or a construct, outside the supported subset is refused with `JitError::Unsupported` before
//! anything runs: compilation covers everything reached from the initializers and the entry, and only then does code run.
//!
//! Crate layout: `lower` turns IR into Cranelift IR (one function at a time, with the entry shims), `runtime` holds the
//! context and the helpers the code calls. Kachel functions use the `tail` calling convention and take the context as
//! their first argument; Rust calls them only through the SystemV shims generated for each entry point.

mod lower;
mod runtime;

use kachel_diag::Span;
use kachel_ir::{FnId, Panic, Program};
use kachel_rt::RtCtx;
use runtime::{JitCtx, Tables};
use cranelift_jit::JITModule;
use std::collections::HashMap;
use std::io::Write;

/// Why the JIT did not run a program: a runtime panic of the program, or a construct it does not compile yet.
#[derive(Debug)]
pub enum JitError {
    Panic(Panic),
    /// `what` names the construct; `file` and `span` locate it.
    Unsupported { what: String, file: String, span: Span },
}

/// Runs `main` of the program after the initializers of its top-level lets: the JIT counterpart of `kachel_ir::run`.
/// A program without `main` does nothing (the CLI reports the missing `main` before it gets here).
pub fn run(program: &Program, out: &mut dyn Write) -> Result<(), JitError> {
    let Some(main) = program.main else {
        return Ok(());
    };
    run_entry(program, main, out)
}

/// Runs the function `entry` (a test, or `main`) after the initializers of the top-level lets.
pub fn run_entry(program: &Program, entry: FnId, out: &mut dyn Write) -> Result<(), JitError> {
    let compiled = Compiled::compile(program, &[entry])?;
    compiled.run(entry, out).map_err(JitError::Panic)
}

/// A compiled Kachel function as `dump_clif` returns it: its name as panic stack frames show it, and its Cranelift IR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClifFunction {
    pub name: String,
    /// The Cranelift IR text of the function, as Cranelift prints it before it is compiled.
    pub clif: String,
}

/// The Cranelift IR of the program, for `kachel dump` (ADR 0041). It compiles what `Compiled::compile` compiles for
/// `main` (the initializers and the functions they reach) and returns each compiled Kachel function, in the order the
/// JIT compiles them. The shims are not included. A program without `main` has no functions. Nothing runs.
pub fn dump_clif(program: &Program) -> Result<Vec<ClifFunction>, JitError> {
    let entries: Vec<FnId> = program.main.into_iter().collect();
    let product = lower::compile(program, &entries)?;
    Ok(product
        .clif
        .into_iter()
        .map(|(name, clif)| ClifFunction { name, clif })
        .collect())
}

/// A compiled program: the initializers and every function reached from them and from the entries given to `compile`.
pub struct Compiled {
    /// Owns the machine code; the shims below point into it.
    _module: JITModule,
    tables: Tables,
    global_count: usize,
    /// The initializers that run, in order: (global index, the entry shim of the function that computes it).
    inits: Vec<(usize, *const u8)>,
    /// The entry shim of each entry point, by function.
    shims: HashMap<FnId, *const u8>,
    /// The test-only fault switch of `KACHEL_JIT_FAULT=print_plus_one` (see `runtime::JitCtx::plus_one`), read at compile time.
    plus_one: bool,
}

impl Compiled {
    /// Compiles everything reached from the initializers and `entries`. Nothing runs here.
    pub fn compile(program: &Program, entries: &[FnId]) -> Result<Compiled, JitError> {
        let product = lower::compile(program, entries)?;
        Ok(Compiled {
            _module: product.module,
            tables: product.tables,
            global_count: program.global_count,
            inits: product.inits,
            shims: product.shims,
            plus_one: std::env::var("KACHEL_JIT_FAULT").is_ok_and(|fault| fault == "print_plus_one"),
        })
    }

    /// Runs the initializers, then the entry `entry` (one of the entries given to `compile`), writing the program output
    /// to `out`. Each run starts with fresh globals.
    pub fn run(&self, entry: FnId, out: &mut dyn Write) -> Result<(), Panic> {
        // Program code runs on its own stack, large enough for MAX_DEPTH frames (ADR 0035, point 7).
        on_program_stack(|| self.run_here(entry, out)).map_err(kachel_ir::shorten_overflow)
    }

    /// `run`, on the thread that calls it.
    fn run_here(&self, entry: FnId, out: &mut dyn Write) -> Result<(), Panic> {
        let mut globals = vec![0i64; self.global_count];
        let mut ctx = JitCtx {
            rt: RtCtx::default(),
            globals: globals.as_mut_ptr(),
            out,
            tables: &self.tables,
            pending: None,
            plus_one: self.plus_one,
            depth: 0,
        };
        let ctx_ptr = &mut ctx as *mut JitCtx<'_> as *mut u8;
        let globals_ptr = ctx.globals;
        for &(global, shim) in &self.inits {
            let value = call_shim(shim, ctx_ptr);
            if ctx.rt.panicking != 0 {
                return Err(ctx.take_panic());
            }
            // SAFETY: `global` is below `global_count`, the length of `globals`, which outlives the run.
            unsafe { *globals_ptr.add(global) = value };
        }
        let shim = *self.shims.get(&entry).expect("the entry was given to compile");
        call_shim(shim, ctx_ptr);
        if ctx.rt.panicking != 0 {
            return Err(ctx.take_panic());
        }
        Ok(())
    }
}

/// The stack of program code: reserved by the thread, committed by the OS as it is used.
const PROGRAM_STACK: usize = 64 << 20;

/// Runs `work` on a thread with a stack of `PROGRAM_STACK` bytes and waits for it. The caller is blocked meanwhile, so
/// the work may use what it borrows; a panic of the work (a bug, not a Kachel panic) is resumed on the caller's thread.
fn on_program_stack<T: Send>(work: impl FnOnce() -> T) -> T {
    /// Moves the borrowed work into the thread. The thread is joined before `on_program_stack` returns, so nothing the
    /// work borrows is used by two threads at once.
    struct Borrowed<F>(F);
    // SAFETY: see the type's comment; the work is run once, on the spawned thread, while the caller waits.
    unsafe impl<F> Send for Borrowed<F> {}
    let work = Borrowed(work);
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .stack_size(PROGRAM_STACK)
            .spawn_scoped(scope, move || {
                let work = work;
                (work.0)()
            })
            .expect("a thread with a program stack");
        match thread.join() {
            Ok(value) => value,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    })
}

/// Calls the entry shim `shim` with the context. The shim returns the value of the function as an `i64` (0 for unit).
fn call_shim(shim: *const u8, ctx: *mut u8) -> i64 {
    // SAFETY: `shim` is the address of a function the module compiled with this signature (see `lower::Shim`).
    let function: extern "C" fn(*mut u8) -> i64 = unsafe { std::mem::transmute(shim) };
    function(ctx)
}

#[cfg(test)]
mod tests {
    //! Programs built as IR, run on the JIT and on the interpreter: the output and the panic must agree.
    use super::*;
    use kachel_ir::{BinOp, Builtin, Expr, ExprKind, Function, Native, Stmt, StrPart, Ty};
    use kachel_std::StrOp;

    fn span() -> Span {
        kachel_diag::span_of("", 0..0)
    }

    fn expr(ty: Ty, kind: ExprKind) -> Expr {
        Expr { ty, span: span(), kind }
    }

    fn int(n: i64) -> Expr {
        expr(Ty::Int, ExprKind::Int(n))
    }

    fn binary(op: BinOp, ty: Ty, lhs: Expr, rhs: Expr) -> Expr {
        expr(
            ty,
            ExprKind::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
        )
    }

    fn print(arg: Expr) -> Expr {
        let callee = expr(Ty::Unit, ExprKind::Builtin(Builtin::Print));
        expr(
            Ty::Unit,
            ExprKind::Call {
                callee: Box::new(callee),
                args: vec![arg],
                tail: false,
            },
        )
    }

    fn call(function: FnId, ty: Ty, args: Vec<Expr>) -> Expr {
        let callee = expr(Ty::Unit, ExprKind::Function(function));
        expr(
            ty,
            ExprKind::Call {
                callee: Box::new(callee),
                args,
                tail: false,
            },
        )
    }

    fn block(stmts: Vec<Stmt>, tail: Option<Expr>) -> Expr {
        expr(
            tail.as_ref().map_or(Ty::Unit, |t| t.ty.clone()),
            ExprKind::Block {
                stmts,
                tail: tail.map(Box::new),
            },
        )
    }

    fn function(name: &str, params: usize, ret: Ty, body: Expr) -> Function {
        let mut body = body;
        body.ty = ret.clone();
        Function {
            name: name.into(),
            file: "t.kl".into(),
            // The test programs are integer-only: every parameter is an int.
            ty: Ty::Fn(vec![Ty::Int; params], Box::new(ret)),
            params,
            slots: params,
            captures: Vec::new(),
            body,
        }
    }

    fn program(functions: Vec<Function>, main: FnId) -> Program {
        Program {
            functions,
            global_count: 0,
            inits: Vec::new(),
            main: Some(main),
            enums: Vec::new(),
            tests: Vec::new(),
            components: Vec::new(),
            sources: Vec::new(),
        }
    }

    /// Runs `program` on both backends and checks that the output and the outcome agree; returns the outcome.
    fn agree(program: &Program) -> Result<String, Panic> {
        let mut jit_out = Vec::new();
        let jit = run(program, &mut jit_out);
        let mut interp_out = Vec::new();
        let interp = kachel_ir::run(program, program.main.expect("a test program has main"), &mut interp_out);
        assert_eq!(jit_out, interp_out, "the output of the JIT and the interpreter");
        match (jit, interp) {
            (Ok(()), Ok(())) => Ok(String::from_utf8(jit_out).expect("the output is text")),
            (Err(JitError::Panic(a)), Err(b)) => {
                assert_eq!(a, b, "the panic of the JIT and the interpreter");
                Err(a)
            }
            (jit, interp) => panic!("the JIT gave {jit:?}, the interpreter {interp:?}"),
        }
    }

    fn float(x: f64) -> Expr {
        expr(Ty::Float, ExprKind::Float(x))
    }

    fn builtin_call(builtin: Builtin, ty: Ty, args: Vec<Expr>) -> Expr {
        let callee = expr(Ty::Unit, ExprKind::Builtin(builtin));
        expr(
            ty,
            ExprKind::Call {
                callee: Box::new(callee),
                args,
                tail: false,
            },
        )
    }

    fn negate(x: Expr) -> Expr {
        let ty = x.ty.clone();
        expr(ty, ExprKind::Neg(Box::new(x)))
    }

    #[test]
    fn the_panic_flag_is_the_first_field_of_the_context() {
        // The context starts with the runtime's context, which starts with the panic flag (ADR 0039, point 5).
        assert_eq!(std::mem::offset_of!(runtime::JitCtx<'static>, rt), 0);
        assert_eq!(std::mem::offset_of!(kachel_rt::RtCtx, panicking), 0);
    }

    #[test]
    fn integer_arithmetic_and_print() {
        // print((7 - 10) * 3), print(-7 / 2), print(-7 % 2), print(i64::MIN % -1)
        let minus_seven = expr(Ty::Int, ExprKind::Neg(Box::new(int(7))));
        let body = block(
            vec![
                Stmt::Expr(print(binary(
                    BinOp::Mul,
                    Ty::Int,
                    binary(BinOp::Sub, Ty::Int, int(7), int(10)),
                    int(3),
                ))),
                Stmt::Expr(print(binary(BinOp::Div, Ty::Int, minus_seven.clone(), int(2)))),
                Stmt::Expr(print(binary(BinOp::Rem, Ty::Int, minus_seven, int(2)))),
                Stmt::Expr(print(binary(BinOp::Rem, Ty::Int, int(i64::MIN), int(-1)))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("-9\n-3\n-1\n0\n"));
    }

    #[test]
    fn short_circuit_and_comparisons() {
        // print(false and 1 / 0 == 0), print(true or 1 / 0 == 0), print(2 <= 2 and not (3 > 4))
        let div_zero = || binary(BinOp::Div, Ty::Int, int(1), int(0));
        let body = block(
            vec![
                Stmt::Expr(print(binary(
                    BinOp::And,
                    Ty::Bool,
                    expr(Ty::Bool, ExprKind::Bool(false)),
                    binary(BinOp::Eq, Ty::Bool, div_zero(), int(0)),
                ))),
                Stmt::Expr(print(binary(
                    BinOp::Or,
                    Ty::Bool,
                    expr(Ty::Bool, ExprKind::Bool(true)),
                    binary(BinOp::Eq, Ty::Bool, div_zero(), int(0)),
                ))),
                Stmt::Expr(print(binary(
                    BinOp::And,
                    Ty::Bool,
                    binary(BinOp::Le, Ty::Bool, int(2), int(2)),
                    expr(Ty::Bool, ExprKind::Not(Box::new(binary(BinOp::Gt, Ty::Bool, int(3), int(4))))),
                ))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("false\ntrue\ntrue\n"));
    }

    #[test]
    fn overflow_in_a_callee_gives_the_interpreters_stack() {
        // fn big(n) = i64::MAX + n; main prints big(1)
        let add = binary(
            BinOp::Add,
            Ty::Int,
            int(i64::MAX),
            expr(Ty::Int, ExprKind::Local(0)),
        );
        let main = block(vec![Stmt::Expr(print(call(1, Ty::Int, vec![int(1)])))], None);
        let functions = vec![function("main", 0, Ty::Unit, main), function("big", 1, Ty::Int, add)];
        let panic = agree(&program(functions, 0)).expect_err("the addition overflows");
        assert_eq!(panic.code, "E0501");
        let functions: Vec<&str> = panic.stack.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(functions, ["big", "main"]);
    }

    #[test]
    fn division_by_zero_is_e0502() {
        let main = block(
            vec![Stmt::Expr(print(binary(BinOp::Rem, Ty::Int, int(5), int(0))))],
            None,
        );
        let panic = agree(&program(vec![function("main", 0, Ty::Unit, main)], 0)).expect_err("division by zero");
        assert_eq!(panic.code, "E0502");
        assert_eq!(panic.message, "division by zero");
    }

    #[test]
    fn dump_lists_the_compiled_functions_in_compile_order_with_their_clif() {
        // fn big(n) = i64::MAX + n; main prints big(1): main is compiled first, then the callee it reaches.
        let add = binary(
            BinOp::Add,
            Ty::Int,
            int(i64::MAX),
            expr(Ty::Int, ExprKind::Local(0)),
        );
        let main = block(vec![Stmt::Expr(print(call(1, Ty::Int, vec![int(1)])))], None);
        let functions = vec![function("main", 0, Ty::Unit, main), function("big", 1, Ty::Int, add)];
        let dumped = dump_clif(&program(functions, 0)).expect("the program compiles");
        let names: Vec<&str> = dumped.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["main", "big"], "the Kachel names, in the order the JIT compiles them");
        for function in &dumped {
            assert!(function.clif.starts_with("function "), "{} has CLIF text: {}", function.name, function.clif);
        }
        assert!(dumped[1].clif.contains("sadd_overflow"), "the addition of `big` checks overflow: {}", dumped[1].clif);
    }

    #[test]
    fn dump_refuses_an_unsupported_construct_like_run() {
        let text = expr(Ty::Array(Box::new(Ty::Int)), ExprKind::Array(Vec::new()));
        let main = block(vec![Stmt::Expr(print(text))], None);
        match dump_clif(&program(vec![function("main", 0, Ty::Unit, main)], 0)) {
            Err(JitError::Unsupported { what, .. }) => assert!(what.contains("[int]"), "{what}"),
            other => panic!("expected an unsupported construct, got {other:?}"),
        }
    }

    #[test]
    fn an_unsupported_construct_is_refused_before_anything_runs() {
        // print("text") is a string: not compiled yet, so nothing is printed.
        let text = expr(Ty::Array(Box::new(Ty::Int)), ExprKind::Array(Vec::new()));
        let main = block(vec![Stmt::Expr(print(text))], None);
        let program = program(vec![function("main", 0, Ty::Unit, main)], 0);
        let mut out = Vec::new();
        match run(&program, &mut out) {
            Err(JitError::Unsupported { what, .. }) => assert!(what.contains("[int]"), "{what}"),
            other => panic!("expected an unsupported construct, got {other:?}"),
        }
        assert!(out.is_empty());
    }

    #[test]
    fn float_arithmetic_agrees_with_the_interpreter() {
        // print(1.5 * 2.0), print(0.1 + 0.2), print(7.5 % -2.0), print(-7.5 % 2.0), print(1.0 / 0.0), print(-1.0 / 0.0),
        // print(0.0 / 0.0), print(-(-0.0))
        let body = block(
            vec![
                Stmt::Expr(print(binary(BinOp::Mul, Ty::Float, float(1.5), float(2.0)))),
                Stmt::Expr(print(binary(BinOp::Add, Ty::Float, float(0.1), float(0.2)))),
                Stmt::Expr(print(binary(BinOp::Rem, Ty::Float, float(7.5), float(-2.0)))),
                Stmt::Expr(print(binary(BinOp::Rem, Ty::Float, negate(float(7.5)), float(2.0)))),
                Stmt::Expr(print(binary(BinOp::Div, Ty::Float, float(1.0), float(0.0)))),
                Stmt::Expr(print(binary(BinOp::Div, Ty::Float, negate(float(1.0)), float(0.0)))),
                Stmt::Expr(print(binary(BinOp::Div, Ty::Float, float(0.0), float(0.0)))),
                Stmt::Expr(print(negate(negate(float(-0.0))))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("3.0\n0.30000000000000004\n1.5\n-1.5\ninf\n-inf\nNaN\n-0.0\n"));
    }

    #[test]
    fn float_comparisons_agree_with_the_interpreter_on_nan_and_signed_zeros() {
        // print(nan < 1.0), (1.0 < nan), (nan == nan), (nan != nan), (-0.0 == 0.0), (-0.0 < 0.0), (inf < nan),
        // (nan >= nan), (1.0 <= 1.0)
        let nan = || float(f64::NAN);
        let cmp = |op: BinOp, a: Expr, b: Expr| binary(op, Ty::Bool, a, b);
        let body = block(
            vec![
                Stmt::Expr(print(cmp(BinOp::Lt, nan(), float(1.0)))),
                Stmt::Expr(print(cmp(BinOp::Lt, float(1.0), nan()))),
                Stmt::Expr(print(cmp(BinOp::Eq, nan(), nan()))),
                Stmt::Expr(print(cmp(BinOp::Ne, nan(), nan()))),
                Stmt::Expr(print(cmp(BinOp::Eq, float(-0.0), float(0.0)))),
                Stmt::Expr(print(cmp(BinOp::Lt, float(-0.0), float(0.0)))),
                Stmt::Expr(print(cmp(BinOp::Lt, float(f64::INFINITY), nan()))),
                Stmt::Expr(print(cmp(BinOp::Ge, nan(), nan()))),
                Stmt::Expr(print(cmp(BinOp::Le, float(1.0), float(1.0)))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("false\ntrue\nfalse\ntrue\ntrue\ntrue\ntrue\ntrue\ntrue\n"));
    }

    #[test]
    fn conversions_agree_with_the_interpreter() {
        // print(int(3.9)), print(int(-3.9)), print(float(7)), print(float(-7)), print(int(-9.223372036854776e18))
        let body = block(
            vec![
                Stmt::Expr(print(builtin_call(Builtin::Int, Ty::Int, vec![float(3.9)]))),
                Stmt::Expr(print(builtin_call(Builtin::Int, Ty::Int, vec![float(-3.9)]))),
                Stmt::Expr(print(builtin_call(Builtin::Float, Ty::Float, vec![int(7)]))),
                Stmt::Expr(print(builtin_call(Builtin::Float, Ty::Float, vec![negate(int(7))]))),
                Stmt::Expr(print(builtin_call(Builtin::Int, Ty::Int, vec![float(-9.223_372_036_854_776e18)]))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("3\n-3\n7.0\n-7.0\n-9223372036854775808\n"));
    }

    #[test]
    fn int_of_a_nan_or_an_out_of_range_float_panics_like_the_interpreter() {
        // print(int(nan)) panics with E0507; print(int(9.3e18)) too, with the other message.
        for (value, message) in [(f64::NAN, "cannot convert NaN to int"), (9.3e18, "float out of int range")] {
            let body = block(
                vec![Stmt::Expr(print(builtin_call(Builtin::Int, Ty::Int, vec![float(value)])))],
                None,
            );
            let panic = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0)).expect_err("the conversion panics");
            assert_eq!(panic.code, "E0507");
            assert_eq!(panic.message, message);
        }
    }

    fn text(s: &str) -> Expr {
        expr(Ty::Str, ExprKind::Str(vec![StrPart::Text(s.into())]))
    }

    fn concat(lhs: Expr, rhs: Expr) -> Expr {
        binary(BinOp::Concat, Ty::Str, lhs, rhs)
    }

    #[test]
    fn strings_and_concatenation_agree_with_the_interpreter() {
        // print("hello " .. "kachel"), print("a" .. ("b" .. "c")), print(""), print("" .. "")
        let body = block(
            vec![
                Stmt::Expr(print(concat(text("hello "), text("kachel")))),
                Stmt::Expr(print(concat(text("a"), concat(text("b"), text("c"))))),
                Stmt::Expr(print(text(""))),
                Stmt::Expr(print(concat(text(""), text("")))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("hello kachel\nabc\n\n\n"));
    }

    #[test]
    fn interpolation_shows_each_part_as_print_does() {
        // print("x = {3}, y = {1.5}!"), print("{true}{"q"}")
        let interpolated = |parts: Vec<StrPart>| expr(Ty::Str, ExprKind::Str(parts));
        let first = interpolated(vec![
            StrPart::Text("x = ".into()),
            StrPart::Expr(int(3)),
            StrPart::Text(", y = ".into()),
            StrPart::Expr(float(1.5)),
            StrPart::Text("!".into()),
        ]);
        let second = interpolated(vec![
            StrPart::Expr(expr(Ty::Bool, ExprKind::Bool(true))),
            StrPart::Expr(text("q")),
        ]);
        let body = block(vec![Stmt::Expr(print(first)), Stmt::Expr(print(second))], None);
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("x = 3, y = 1.5!\ntrueq\n"));
    }

    #[test]
    fn string_comparisons_agree_with_the_interpreter() {
        // print("abc" == "abc"), ("abc" != "abd"), ("abc" < "abd"), ("B" < "a"), ("abc" >= "abd"), ("" == "")
        let cmp = |op: BinOp, a: Expr, b: Expr| binary(op, Ty::Bool, a, b);
        let body = block(
            vec![
                Stmt::Expr(print(cmp(BinOp::Eq, text("abc"), text("abc")))),
                Stmt::Expr(print(cmp(BinOp::Ne, text("abc"), text("abd")))),
                Stmt::Expr(print(cmp(BinOp::Lt, text("abc"), text("abd")))),
                Stmt::Expr(print(cmp(BinOp::Lt, text("B"), text("a")))),
                Stmt::Expr(print(cmp(BinOp::Ge, text("abc"), text("abd")))),
                Stmt::Expr(print(cmp(BinOp::Eq, text(""), text("")))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("true\ntrue\ntrue\ntrue\nfalse\ntrue\n"));
    }

    #[test]
    fn std_str_and_show_agree_with_the_interpreter() {
        // print(str.len("héllo")), print(show(1.5)), print(str.upper("héllo"))
        let native = |op: StrOp, ty: Ty, args: Vec<Expr>| {
            expr(
                ty,
                ExprKind::Native {
                    native: Native::Str(op),
                    args,
                },
            )
        };
        let body = block(
            vec![
                Stmt::Expr(print(native(StrOp::Len, Ty::Int, vec![text("héllo")]))),
                Stmt::Expr(print(builtin_call(Builtin::Show, Ty::Str, vec![float(1.5)]))),
                Stmt::Expr(print(native(StrOp::Upper, Ty::Str, vec![text("héllo")]))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("5\n1.5\nHÉLLO\n"));
    }

    #[test]
    fn a_panic_of_a_native_is_reported_at_the_call_like_the_interpreter() {
        // print(str.slice("abc", 1, 5)) panics (E0503) in the native; the panic is reported at the call.
        let slice = expr(
            Ty::Str,
            ExprKind::Native {
                native: kachel_ir::Native::Str(StrOp::Slice),
                args: vec![text("abc"), int(1), int(5)],
            },
        );
        let body = block(vec![Stmt::Expr(print(slice))], None);
        let panic = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0)).expect_err("the slice panics");
        assert_eq!(panic.code, "E0503");
        assert_eq!(panic.stack.len(), 1);
    }

    #[test]
    fn min_and_max_agree_with_the_interpreter() {
        // print(min(3, 5)), print(max(3, 5)), print(min(nan, 1.0)), print(max(1.0, nan)), print(min(-0.0, 0.0)),
        // print(max(0.0, -0.0)), print(min(true, false)), print(max(false, true))
        let nan = || float(f64::NAN);
        let boolean = |b: bool| expr(Ty::Bool, ExprKind::Bool(b));
        let body = block(
            vec![
                Stmt::Expr(print(builtin_call(Builtin::Min, Ty::Int, vec![int(3), int(5)]))),
                Stmt::Expr(print(builtin_call(Builtin::Max, Ty::Int, vec![int(3), int(5)]))),
                Stmt::Expr(print(builtin_call(Builtin::Min, Ty::Float, vec![nan(), float(1.0)]))),
                Stmt::Expr(print(builtin_call(Builtin::Max, Ty::Float, vec![float(1.0), nan()]))),
                Stmt::Expr(print(builtin_call(Builtin::Min, Ty::Float, vec![float(-0.0), float(0.0)]))),
                Stmt::Expr(print(builtin_call(Builtin::Max, Ty::Float, vec![float(0.0), float(-0.0)]))),
                Stmt::Expr(print(builtin_call(Builtin::Min, Ty::Bool, vec![boolean(true), boolean(false)]))),
                Stmt::Expr(print(builtin_call(Builtin::Max, Ty::Bool, vec![boolean(false), boolean(true)]))),
            ],
            None,
        );
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("3\n5\n1.0\nNaN\n-0.0\n0.0\nfalse\ntrue\n"));
    }

    #[test]
    fn a_native_of_the_standard_library_agrees_with_the_interpreter() {
        // print(sqrt(2.0)) through the native of std/math
        let sqrt = expr(
            Ty::Float,
            ExprKind::Native {
                native: kachel_ir::Native::Float(kachel_std::FloatOp::Sqrt),
                args: vec![float(2.0)],
            },
        );
        let body = block(vec![Stmt::Expr(print(sqrt))], None);
        let out = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0));
        assert_eq!(out.as_deref(), Ok("1.4142135623730951\n"));
    }

    #[test]
    fn float_order_helper_is_the_interpreters_order() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        assert_eq!(runtime::kachel_jit_float_order(f64::NAN, 1.0), 1);
        assert_eq!(runtime::kachel_jit_float_order(1.0, f64::NAN), -1);
        assert_eq!(runtime::kachel_jit_float_order(f64::NAN, -f64::NAN), 0);
        assert_eq!(runtime::kachel_jit_float_order(f64::INFINITY, f64::NAN), -1);
        assert_eq!(runtime::kachel_jit_float_order(-0.0, 0.0), -1);
        assert_eq!(runtime::kachel_jit_float_order(0.0, -0.0), 1);
        assert_eq!(runtime::kachel_jit_float_order(2.0, 2.0), 0);
        for (a, b) in [(1.0, 2.0), (f64::NAN, 0.0), (-0.0, 0.0)] {
            let expected = match kachel_rt::value_ops::float_order(a, b) {
                Less => -1,
                Equal => 0,
                Greater => 1,
            };
            assert_eq!(runtime::kachel_jit_float_order(a, b), expected);
        }
    }

}
