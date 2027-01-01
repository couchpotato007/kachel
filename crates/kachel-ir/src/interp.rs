//! The tree-walking interpreter. Panics carry a stack: frame 0 is the function where the failing
//! operation is, each following frame is a caller at the call expression, ending with `main`.

use crate::event::Sched;
use crate::services::{self, check_outputs, niri_value, Caller, ServiceHost, Source};
use crate::signal::{Host, NodeId, Signals};
use crate::signature::{self, bind, builtin_signature, instantiate, solve, type_vars, Signature};
use crate::words::{self};
use crate::{
    BinOp, Builtin, Child, ElementKind, Expr, ExprKind, FnId, JsonSchema, Literal, MatchPat, Native, PathStep, Program,
    Stmt, StrPart, Ty,
};
use kachel_diag::Span;
use kachel_rt::subst::{self, Subst};
use kachel_rt::{self as rt, value_ops, NativeFn, OutOfBounds, Owned, RtCtx, Step, TypeInfo, OK, PANIC};
use kachel_std::{
    AppsOp, AudioOp, BrightnessOp, CallsOp, ClipboardOp, CoverOp, DbusOp, FsOp, HttpOp, IdleOp, KeyboardOp, LockOp,
    NightlightOp, NiriOp, PictureOp, PolkitOp, ProcOp, ShellOp, SystemOp, TimeOp,
};
use serde::Serialize;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;

use std::io::Write;
use std::rc::Rc;
use std::sync::Arc;

/// A control-flow region: the binding that says which branch or items are taken, and the closures that build them.
#[derive(Debug, Clone, PartialEq)]
pub enum Region {
    /// `if` or `match`: `select` is the binding of `(index, value)`; `branches[index]` gives the children of the branch.
    Select { select: NodeId, branches: Vec<Owned>, span: Span },
    /// `for`: `items` is the binding of the items; `key` and `body` are closures of one item.
    Each { items: NodeId, key: Owned, body: Owned, key_span: Span, span: Span },
}

/// What a signal of a component body or of a package is: its name (`PACKAGE.NAME` for package state, ADR 0090), whether it
/// is a `derived` value (else a `state`), and the JSON shape of a `state`'s type (what `--state` decodes into).
#[derive(Debug, Clone)]
pub struct Declared {
    pub name: Arc<str>,
    pub derived: bool,
    pub schema: Option<crate::JsonSchema>,
    /// The type of a `state`, as the checker prints it (ADR 0034).
    pub ty: Option<String>,
}

use crate::nodes::{self, element_words, region_words};

/// An element description: what it builds, its props (by label) and its children, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementValue {
    pub kind: ElementKind,
    /// Each prop is a signal handle (a binding of the element).
    pub props: Vec<(Arc<str>, Owned)>,
    /// Each child is an element or a region, as words (see `words::element_or_region`).
    pub children: Vec<Owned>,
}

/// A runtime panic: a stable code, a message, the location and the stack (see the module comment).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Panic {
    pub code: &'static str,
    pub message: String,
    pub file: String,
    pub span: Span,
    pub stack: Vec<Frame>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Frame {
    pub function: String,
    pub file: String,
    pub span: Span,
}

/// Non-local exits while evaluating: a `return` unwinding to its function, or a panic.
pub(crate) enum Flow {
    Return(Owned),
    /// `break` and `continue` unwind to the innermost loop. Sema keeps them inside a loop body.
    Break,
    Continue,
    /// A call in tail position of a Kachel function or closure (SPEC 7): the function-call loop of `invoke` runs it in
    /// the frame of its caller, instead of a new frame.
    TailCall(Box<TailCall>),
    /// Boxed: a panic is rare, and the size of `Flow` is the size of every `Result` the evaluator returns, which
    /// decides how much stack one call of the program takes.
    Panic(Box<Panic>),
}

/// A call in tail position, evaluated: the callee, its arguments, its substitution and its captured values.
pub(crate) struct TailCall {
    func: FnId,
    args: Vec<Owned>,
    subst: Subst,
    env: Vec<Owned>,
}

/// A call frame: the function, its instance (the id of `(function, σ)`, see `kachel_rt::subst::instance`) and its
/// substitution σ from the function's type variables to concrete types (ADR 0036, "Interpreter (M3-08)"). σ is empty
/// for a monomorphic function.
#[derive(Debug)]
pub(crate) struct CallFrame {
    pub(crate) func: FnId,
    /// Not read by the interpreter yet.
    #[allow(dead_code)]
    pub(crate) instance: u32,
    pub(crate) subst: Subst,
}

/// The concrete type of `ty` in the frame `frame`: the frame's substitution applied to it. A monomorphic frame has an empty
/// substitution, and `ty` is used as it is (see `Machine::concrete`).
pub(crate) fn concrete_in(frame: &CallFrame, ty: &Ty) -> Ty {
    concrete_of(frame, ty).into_owned()
}

/// `concrete_in` without a copy when the frame is monomorphic (the fast path: `ty` is borrowed as it is).
pub(crate) fn concrete_of<'t>(frame: &CallFrame, ty: &'t Ty) -> Cow<'t, Ty> {
    if frame.subst.is_empty() {
        Cow::Borrowed(ty)
    } else {
        Cow::Owned(subst::close(ty, &frame.subst))
    }
}

/// The type whose layout a value of `ty` has in the frame: `concrete_of`, with the variables that the substitution leaves
/// open made unit (a variable that no argument or result fixes, as in `[]` in `main`: its values are never read).
pub(crate) fn closed_of<'t>(frame: &CallFrame, ty: &'t Ty) -> Cow<'t, Ty> {
    let ty = concrete_of(frame, ty);
    if subst::has_var(&ty) {
        Cow::Owned(subst::close(&ty, &Subst::new()))
    } else {
        ty
    }
}

/// A failure of a word-level operator (see `arith_words`); the machine reports it at the operator's span.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ArithError {
    Overflow,
    DivZero,
}

/// The scalar type behind any aliases.
fn scalar(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => scalar(ty),
        other => other,
    }
}

/// A value of type `ty` with the single word `word`.
pub(crate) fn word_of(ty: Ty, word: u64) -> Owned {
    Owned::new(vec![word], rt::type_info(&ty))
}

fn float_op(op: BinOp, l: f64, r: f64) -> f64 {
    match op {
        BinOp::Add => l + r,
        BinOp::Sub => l - r,
        BinOp::Mul => l * r,
        BinOp::Div => l / r,
        BinOp::Rem => l % r,
        _ => unreachable!("sema rejects this operator on float"),
    }
}

fn int_op(op: BinOp, l: i64, r: i64) -> Result<i64, ArithError> {
    let overflow = || ArithError::Overflow;
    match op {
        BinOp::Add => l.checked_add(r).ok_or_else(overflow),
        BinOp::Sub => l.checked_sub(r).ok_or_else(overflow),
        BinOp::Mul => l.checked_mul(r).ok_or_else(overflow),
        BinOp::Div if r == 0 => Err(ArithError::DivZero),
        BinOp::Div => l.checked_div(r).ok_or_else(overflow),
        BinOp::Rem if r == 0 => Err(ArithError::DivZero),
        // `i64::MIN % -1` is mathematically 0; `checked_rem` reports it as an overflow.
        BinOp::Rem => Ok(l.checked_rem(r).unwrap_or(0)),
        _ => unreachable!("sema checks the operator {op:?} on int"),
    }
}

/// `op` on two operands of one scalar or string type, as words (ADR 0036, "Interpreter (M3-08)", G1). The operands' own
/// types decide: every `Owned` carries its concrete type. A `Length` computes like a float, a `Duration` like an int.
pub(crate) fn arith_words(op: BinOp, l: &Owned, r: &Owned) -> Result<Owned, ArithError> {
    if let Some(n) = mixed_vector(l, r) {
        return Ok(vector_mixed(op, l, r, n));
    }
    let ty = scalar(l.info().ty());
    let (a, b) = (l.words().first().copied().unwrap_or(0), r.words().first().copied().unwrap_or(0));
    Ok(match ty {
        Ty::Float => word_of(Ty::Float, float_op(op, f64::from_bits(a), f64::from_bits(b)).to_bits()),
        Ty::Length => word_of(Ty::Length, float_op(op, f64::from_bits(a), f64::from_bits(b)).to_bits()),
        // Per component, with the float meaning of each (ADR 0084): equal vector types only (sema).
        Ty::Vec(n) => {
            let words = (0..usize::from(*n))
                .map(|i| float_op(op, f64::from_bits(l.words()[i]), f64::from_bits(r.words()[i])).to_bits())
                .collect();
            Owned::new(words, rt::type_info(ty))
        }
        Ty::Int => word_of(Ty::Int, int_op(op, a as i64, b as i64)? as u64),
        Ty::Duration => word_of(Ty::Duration, int_op(op, a as i64, b as i64)? as u64),
        Ty::Str => {
            let (Some(x), Some(y)) = (words::text_of(l), words::text_of(r)) else {
                unreachable!("a string operand holds a string")
            };
            let mut joined = String::with_capacity(x.len() + y.len());
            joined.push_str(x);
            joined.push_str(y);
            Owned::new(vec![rt::str_new(&joined)], rt::type_info(&Ty::Str))
        }
        other => unreachable!("sema checks the operand types of {op:?}, found {other}"),
    })
}

/// The size of the vector when one operand is a vector and the other a `float` (ADR 0084): `None` otherwise.
fn mixed_vector(l: &Owned, r: &Owned) -> Option<u8> {
    match (scalar(l.info().ty()), scalar(r.info().ty())) {
        (Ty::Vec(n), Ty::Float) | (Ty::Float, Ty::Vec(n)) => Some(*n),
        _ => None,
    }
}

/// `op` between a vector and a `float` (ADR 0084): each component of the vector takes the float, which the
/// operands give as one word. The operands are evaluated by the caller, the left one first.
fn vector_mixed(op: BinOp, l: &Owned, r: &Owned, n: u8) -> Owned {
    let component = |x: &Owned, i: usize| {
        let words = x.words();
        f64::from_bits(if words.len() == 1 { words[0] } else { words[i] })
    };
    let words = (0..usize::from(n)).map(|i| float_op(op, component(l, i), component(r, i)).to_bits()).collect();
    Owned::new(words, rt::type_info(&Ty::Vec(n)))
}

/// Whether the words `owned` are the literal pattern `lit` (ADR 0036, "Interpreter (M3-08)", G3). A literal pattern is an
/// int, a bool or a string (`lower.rs`), compared by its words; any other literal is a bug.
pub(crate) fn literal_words_match(lit: &Literal, owned: &Owned) -> bool {
    match lit {
        Literal::Int(n) => owned.words()[0] == *n as u64,
        Literal::Bool(b) => owned.words()[0] == u64::from(*b),
        Literal::Str(s) => words::text_of(owned) == Some(&**s),
    }
}

/// The text of the words `owned` as `show` gives it (a string is written as it is).
pub(crate) fn show_of(owned: &Owned) -> String {
    value_ops::show(owned.info().ty(), owned.words())
}

/// The text of the words `owned` inside a compound value, as `show_nested` gives it (every string quoted).
pub(crate) fn show_nested_of(owned: &Owned) -> String {
    value_ops::show_nested(owned.info().ty(), owned.words())
}

/// The substitution of a call of function `id` made in the frame `caller`, whose callee has the type `callee_ty` in the
/// caller's variables: the function's type is matched one-way against the concrete callee type (ADR 0036, "Interpreter
/// (M3-08)"). A variable that the match leaves open becomes `unit`.
pub(crate) fn callee_subst_in(program: &Program, caller: &CallFrame, id: FnId, callee_ty: &Ty) -> Subst {
    let mut s = Subst::new();
    let generic = &program.functions[id].ty;
    let concrete = concrete_in(caller, callee_ty);
    // Sema gives a function item and its callee function types. Hand-built IR in tests may leave them loose (a callee of
    // type `unit`): such types have no variables to bind here.
    if !matches!(generic, Ty::Fn(..)) || !matches!(concrete, Ty::Fn(..)) {
        return s;
    }
    let matched = subst::matches(generic, &concrete, &mut s);
    debug_assert!(matched, "the callee's type matches the type of its function");
    for ty in s.values_mut() {
        *ty = subst::close(ty, &Subst::new());
    }
    s
}

/// What a call invokes: a function of the program with its substitution and the values it captured, or a built-in.
enum Callee {
    Func { func: FnId, subst: Subst, env: Vec<Owned> },
    Builtin(Builtin),
}

/// What the callee value `f` names: a function value is read from its words (its instance gives the substitution and
/// its captures the environment).
fn callee_of(f: &Owned) -> Callee {
    match words::named_of(f) {
        words::Named::Builtin(b) => Callee::Builtin(b),
        words::Named::Closure { func, subst, env } => Callee::Func { func, subst, env },
    }
}

pub(crate) struct Machine<'a> {
    pub(crate) program: &'a Program,
    out: &'a mut dyn Write,
    globals: Vec<Option<Owned>>,
    /// The call frames being run, innermost last.
    stack: Vec<CallFrame>,
    /// The state the session keeps (ADR 0049): the signals, the clock and the sources.
    st: SessionSlot<'a>,
    /// The frames below this machine's first frame: none for the interpreter's own run, the frames of the compiled code
    /// for a call from it (`call_from_compiled`). E0506 counts both kinds of frame (ADR 0050, Amendment, point 3).
    depth: usize,
    /// The schema of each type that a `json.decode` in a generic function decodes into, made once per type (ADR 0124).
    schemas: HashMap<Ty, Rc<JsonSchema>>,
}

/// The state of the session a machine runs with: its own, or the state of the compiled code that called the machine
/// (`call_from_compiled`, ADR 0050, Amendment, point 3). The machine reads and writes it through `Deref`.
pub(crate) enum SessionSlot<'a> {
    Owned(SessionState),
    Borrowed(&'a mut SessionState),
}

impl std::ops::Deref for SessionSlot<'_> {
    type Target = SessionState;

    fn deref(&self) -> &SessionState {
        match self {
            SessionSlot::Owned(state) => state,
            SessionSlot::Borrowed(state) => state,
        }
    }
}

impl std::ops::DerefMut for SessionSlot<'_> {
    fn deref_mut(&mut self) -> &mut SessionState {
        match self {
            SessionSlot::Owned(state) => state,
            SessionSlot::Borrowed(state) => state,
        }
    }
}

/// The state a session keeps across calls (ADR 0049): the signals of the program (SPEC 10.2), the event loop, the scope
/// that owns the signals made now, and the sources. An evaluator reads and writes it; the session and the UI reach it
/// through `Evaluator::state`.
pub struct SessionState {
    /// The signals of the program: cells, memos and bindings. They hold the words of the runtime layout (ADR 0036,
    /// "Signals and UI"), which the interpreter reads and writes as they are.
    pub(crate) signals: Signals<Owned, Panic>,
    /// The signals made since the tree was settled, in order, with their declaration if they are a `state` or `derived`
    /// value. The UI takes the ones made by a closure from the position before the call.
    pub(crate) made: Vec<(NodeId, Option<Declared>)>,
    /// The event loop's state: the clock, the timers and the due queue (ADR 0025).
    pub(crate) sched: Rc<RefCell<Sched>>,
    /// The scope that owns the signals made now: a component instance (its index in the UI tree), or `ROOT_OWNER` for the
    /// program. A binding made in a scope keeps its owner, and so does a source opened by its computation.
    pub(crate) owner: usize,
    /// The sources opened so far (`time.now`), in order. A source is open until its owner is released.
    pub(crate) sources: Vec<Source>,
}

impl SessionState {
    pub(crate) fn new(sched: Rc<RefCell<Sched>>) -> SessionState {
        SessionState { signals: Signals::new(), made: Vec::new(), sched, owner: ROOT_OWNER, sources: Vec::new() }
    }

    /// Installs the time zone of the event loop on this thread (`kachel_rt::time`). Program code that runs on another thread
    /// (the JIT) installs it there too.
    pub fn install_zone(&self) {
        kachel_rt::time::install_zone(self.sched.borrow().zone());
    }

    /// Sets the scope that owns the signals made now, and gives back the one it replaces (`run_thunk_in`).
    pub fn replace_owner(&mut self, owner: usize) -> usize {
        std::mem::replace(&mut self.owner, owner)
    }
}

/// What a session needs from program code (ADR 0049). The interpreter implements it here; the JIT implements it in
/// `kachel-jit`, and both keep the state of the session in `state`.
pub trait Evaluator<'a>: ServiceHost {
    /// Sets the top-level lets, in initialisation order (a source is read at each use, not set once, ADR 0027).
    fn run_initializers(&mut self) -> Result<(), Panic>;
    /// Calls function `func` with `args` (the words of its parameters).
    fn call_function(&mut self, func: FnId, args: Vec<Owned>) -> Result<Owned, Panic>;
    /// Calls the component instance `instance` (a monomorphized program's, `ElementKind::ComponentInstance`) with `args`.
    /// The interpreter makes one only for a generic component, whose instance is that of `kachel_rt::subst`.
    fn call_instance(&mut self, instance: usize, args: Vec<Owned>) -> Result<Owned, Panic>;
    /// Hands on what the program printed so far, if its output is buffered.
    fn flush_output(&mut self);
    /// The program function of a function value (a closure object or a function of the program), `None` for a built-in.
    /// The interpreter reads it from the closure object; the JIT keeps its own function words (ADR 0049).
    fn function_of(&self, f: &Owned) -> Option<FnId> {
        words::function_of(f)
    }
    /// Keeps the code of the closures that `value` reaches, for the next generation of a reloaded program (ADR 0053,
    /// point 7). The interpreter's closures have no code of their own to keep.
    fn hold_code(&self, _value: &Owned) {}
    /// Whether this program can adopt `value`, a state that the previous generation kept (ADR 0053, point 8). The
    /// interpreter cannot adopt a value that reaches a closure: its closures name the functions of the old program (point 4).
    fn can_adopt(&self, value: &Owned) -> bool {
        !crate::holds_closure(value)
    }
    /// The globals, in the words of the layout, if this evaluator can be changed in place (ADR 0110, #277); `None` if not.
    fn globals_view(&self) -> Option<&[Option<Owned>]>;
    /// Gives up the state, the globals and the output, for an evaluator that replaces this one (`Session::change`). An
    /// evaluator that cannot give them up (a state it borrows, frames on its stack) gives itself back.
    fn into_parts(self: Box<Self>) -> Result<Parts<'a>, Box<dyn Evaluator<'a> + 'a>>;
}

/// What an evaluator gives up when it is changed in place (`Evaluator::into_parts`): the program it runs, its output, the
/// state of the session and the globals.
pub struct Parts<'a> {
    pub program: &'a Program,
    pub out: &'a mut dyn Write,
    pub state: SessionState,
    pub globals: Vec<Option<Owned>>,
}

impl<'a> Parts<'a> {
    /// The interpreter as the evaluator of these parts: the state, the globals and the output go on.
    pub fn into_interpreter(self) -> Box<dyn Evaluator<'a> + 'a> {
        let Parts { program, out, state, globals } = self;
        Box::new(Machine {
            program,
            out,
            globals,
            stack: Vec::new(),
            st: SessionSlot::Owned(state),
            depth: 0,
            schemas: HashMap::new(),
        })
    }
}

/// The owner of the signals of `main` and of the handlers: the program itself, which lives until the run ends.
pub const ROOT_OWNER: usize = usize::MAX;

impl<'a> ServiceHost for Machine<'a> {
    fn state(&self) -> &SessionState {
        &self.st
    }

    fn state_mut(&mut self) -> &mut SessionState {
        &mut self.st
    }

    fn call_closure(&mut self, f: &Owned, args: Vec<Owned>, span: Span) -> Result<Owned, Panic> {
        Machine::call_closure(self, f, args, span)
    }
}

impl<'a> Evaluator<'a> for Machine<'a> {
    fn run_initializers(&mut self) -> Result<(), Panic> {
        for &(global, init) in &self.program.inits {
            // A source is read at each use, not set once (ADR 0027).
            if self.program.source_of(global).is_some() {
                continue;
            }
            let value = Machine::call(self, init, Vec::new(), None).map_err(into_panic)?;
            self.globals[global] = Some(value);
        }
        Ok(())
    }

    fn call_function(&mut self, func: FnId, args: Vec<Owned>) -> Result<Owned, Panic> {
        Machine::call(self, func, args, None).map_err(into_panic)
    }

    fn call_instance(&mut self, instance: usize, args: Vec<Owned>) -> Result<Owned, Panic> {
        let (func, subst) = subst::instance_of(instance as u32);
        self.invoke(func, args, subst, &[], None).map_err(into_panic)
    }

    fn flush_output(&mut self) {
        let _ = self.out.flush();
    }

    fn globals_view(&self) -> Option<&[Option<Owned>]> {
        Some(&self.globals)
    }

    fn into_parts(self: Box<Self>) -> Result<Parts<'a>, Box<dyn Evaluator<'a> + 'a>> {
        let Machine { program, out, globals, stack, st, depth, schemas } = *self;
        match st {
            SessionSlot::Owned(state) if stack.is_empty() => Ok(Parts { program, out, state, globals }),
            st => Err(Box::new(Machine { program, out, globals, stack, st, depth, schemas })),
        }
    }
}

impl<'a> Host<Owned, Panic> for Machine<'a> {
    fn run_thunk(&mut self, thunk: &Owned, span: Span) -> Result<Owned, Panic> {
        self.call_closure(thunk, Vec::new(), span)
    }

    fn run_thunk_in(&mut self, owner: usize, thunk: &Owned, span: Span) -> Result<Owned, Panic> {
        let saved = std::mem::replace(&mut self.st.owner, owner);
        let result = self.run_thunk(thunk, span);
        self.st.owner = saved;
        result
    }
}

/// The number of frames a program may have on its stack; a call beyond it panics with E0506 (SPEC 7).
pub const MAX_DEPTH: usize = 20_000;

/// The frames a stack overflow keeps at each end: the innermost ones, and the outermost one (`main`).
const KEPT_INNER: usize = 20;

/// Runs `entry` after the initializers of the top-level lets, without the event loop: the program's timers do not run.
/// Program output goes to `out`. (`kachel test` uses it; `kachel run` uses `event::run_program`.)
pub fn run(program: &Program, entry: FnId, out: &mut dyn Write) -> Result<(), Panic> {
    let mut runtime = crate::event::Runtime::new(program, out, crate::event::Clock::Real)?;
    runtime.session().call(ROOT_OWNER, entry, Vec::new()).map(|_| ()).map_err(shorten_overflow)
}

/// Runs function `func` of `program` with the substitution `subst` and the words-as-values `args`, for compiled code that
/// calls a dynamic function (ADR 0050, Amendment, point 2). `globals` are the values of the top-level lets (`None` for a
/// source), `depth` is the number of frames the compiled code has below the call, and `out` and `st` are the output and the
/// session of the compiled code: the call writes to the one and keeps the other (points 3). A panic comes back with its
/// frames of the interpreter; the caller adds its own.
#[allow(clippy::too_many_arguments)]
pub fn call_from_compiled<'a>(
    program: &'a Program,
    out: &'a mut dyn Write,
    st: &'a mut SessionState,
    globals: Vec<Option<Owned>>,
    depth: usize,
    func: FnId,
    subst: Subst,
    args: Vec<Owned>,
) -> Result<Owned, Panic> {
    let mut machine = Machine {
        program,
        out,
        globals,
        stack: Vec::new(),
        st: SessionSlot::Borrowed(st),
        depth,
        schemas: HashMap::new(),
    };
    machine.invoke(func, args, subst, &[], None).map_err(into_panic)
}

/// A program whose top-level lets are set, which the caller can call function by function (the runtime of
/// `kachel render`, which runs component bodies to build a tree). Program output goes to `out`. The code runs in an
/// evaluator (ADR 0049): the interpreter here, or the JIT.
pub struct Session<'a> {
    program: &'a Program,
    /// `None` only inside `change`, while the evaluator is handed over.
    evaluator: Option<Box<dyn Evaluator<'a> + 'a>>,
}

/// Why `Session::change` did not change the evaluator. Nothing was touched in either case.
#[derive(Debug)]
pub enum ChangeError<E> {
    /// The check refused the change, with its error.
    Refused(E),
    /// The evaluator cannot give up its state, or cannot be changed (`Evaluator::globals_view`, `into_parts`).
    NotOwned,
}

impl<'a> Session<'a> {
    /// Hands on what the program printed so far (see `Evaluator::flush_output`).
    pub fn flush_output(&mut self) {
        self.ev_mut().flush_output();
    }

    /// A session whose top-level lets are set by `evaluator` (ADR 0049).
    pub fn with_evaluator(
        program: &'a Program,
        mut evaluator: Box<dyn Evaluator<'a> + 'a>,
    ) -> Result<Session<'a>, Panic> {
        evaluator.run_initializers()?;
        Ok(Session { program, evaluator: Some(evaluator) })
    }

    /// Changes the evaluator of the session in place (ADR 0110, #277). `check` runs first, on the program and the globals as
    /// they are, and changes nothing. If it accepts, the evaluator gives up its state (`into_parts`), and `build` makes the new
    /// evaluator from the parts and the value `check` made; `build` cannot fail. If the evaluator cannot give up its state,
    /// nothing changes either, and the error is `NotOwned`.
    pub fn change<T, E>(
        &mut self,
        check: impl FnOnce(&Program, &[Option<Owned>]) -> Result<T, E>,
        build: impl FnOnce(Parts<'a>, T) -> Box<dyn Evaluator<'a> + 'a>,
    ) -> Result<(), ChangeError<E>> {
        let Some(evaluator) = self.evaluator.take() else { return Err(ChangeError::NotOwned) };
        let checked = evaluator.globals_view().map(|globals| check(self.program, globals));
        let token = match checked {
            None => {
                self.evaluator = Some(evaluator);
                return Err(ChangeError::NotOwned);
            }
            Some(Err(error)) => {
                self.evaluator = Some(evaluator);
                return Err(ChangeError::Refused(error));
            }
            Some(Ok(token)) => token,
        };
        match evaluator.into_parts() {
            Ok(parts) => {
                self.evaluator = Some(build(parts, token));
                Ok(())
            }
            Err(back) => {
                self.evaluator = Some(back);
                Err(ChangeError::NotOwned)
            }
        }
    }

    fn ev(&self) -> &(dyn Evaluator<'a> + 'a) {
        self.evaluator.as_deref().expect("the evaluator is taken only inside `change`")
    }

    fn ev_mut(&mut self) -> &mut (dyn Evaluator<'a> + 'a) {
        self.evaluator.as_deref_mut().expect("the evaluator is taken only inside `change`")
    }

    /// Keeps the code of the closures that `value` reaches, for the next generation (ADR 0053, point 7).
    pub fn hold_code(&self, value: &Owned) {
        self.ev().hold_code(value)
    }

    /// Whether the program of this session can adopt `value`, a state of the previous generation (ADR 0053, point 8).
    pub fn can_adopt(&self, value: &Owned) -> bool {
        self.ev().can_adopt(value)
    }

    /// Calls function `func` with `args`, as a computation of `owner` (a component's body, or `ROOT_OWNER`).
    pub fn call(&mut self, owner: usize, func: FnId, args: Vec<Owned>) -> Result<Owned, Panic> {
        // The arguments are words: a props record keeps the signal of each prop in its fields (ADR 0036, G6).
        let saved = std::mem::replace(&mut self.ev_mut().state_mut().owner, owner);
        let result = self.ev_mut().call_function(func, args);
        self.ev_mut().state_mut().owner = saved;
        result
    }

    /// Calls the body of component `function` as a computation of `owner`: its instance `instance` when the program is
    /// monomorphized (70-D), else the function.
    pub fn call_component(
        &mut self,
        owner: usize,
        function: FnId,
        instance: Option<usize>,
        args: Vec<Owned>,
    ) -> Result<Owned, Panic> {
        let Some(instance) = instance else {
            return self.call(owner, function, args);
        };
        let saved = std::mem::replace(&mut self.ev_mut().state_mut().owner, owner);
        let result = self.ev_mut().call_instance(instance, args);
        self.ev_mut().state_mut().owner = saved;
        result
    }

    /// Calls a closure value of the program (the thunk of a binding, or a branch or item of a region) with `args`, as a
    /// computation of `owner`. `span` is where the UI calls it, for the stack of a panic.
    pub fn call_closure(&mut self, owner: usize, f: &Owned, args: Vec<Owned>, span: Span) -> Result<Owned, Panic> {
        let saved = std::mem::replace(&mut self.ev_mut().state_mut().owner, owner);
        let result = self.ev_mut().call_closure(f, args, span);
        self.ev_mut().state_mut().owner = saved;
        result
    }

    /// Destroys the sources that `owner` opened: their timers are cancelled and their cells released (a scope that is
    /// gone takes its sources with it, SPEC 9.1).
    pub fn release_owner(&mut self, owner: usize) {
        let state = self.ev_mut().state_mut();
        state.sched.borrow_mut().http.release_where(|o| o == owner);
        let cells: Vec<NodeId> = state.sources.iter().filter(|s| s.owner == owner).map(|s| s.cell).collect();
        if cells.is_empty() {
            return;
        }
        state.sources.retain(|s| s.owner != owner);
        state.sched.borrow_mut().release_cells(&cells);
        state.signals.release(&cells);
    }

    /// The number of timers that are scheduled and not yet handled (the loop waits for them, SPEC 7).
    pub fn pending_timers(&self) -> usize {
        self.ev().state().sched.borrow().pending_count()
    }

    /// The number of open processes (SPEC 9.3): one-shot runs and callbacks until they finish, and `lines` sources until
    /// their owner is released.
    pub fn open_procs(&self) -> usize {
        let sched = self.ev().state().sched.borrow();
        sched.open_proc_count() + sched.http.open_count()
    }

    /// The open sources: their cell, the owner, and the name the scene shows (`time.now(1s)`, with `source` before it).
    pub fn sources(&self) -> Vec<(NodeId, usize, String)> {
        self.ev().state().sources.iter().map(|s| (s.cell, s.owner, s.name.clone())).collect()
    }

    /// Calls the `each_output` callbacks for the outputs that appeared, and closes the surfaces of those that went (ADR 0030).
    pub(crate) fn check_outputs(&mut self) {
        check_outputs(self.ev_mut());
    }

    /// Writes the niri sources that are open again, after an event of the service changed its state (ADR 0027).
    pub(crate) fn refresh_niri(&mut self) {
        let cells: Vec<(NodeId, NiriOp)> =
            self.ev_mut().state().sources.iter().filter_map(|s| s.niri.map(|op| (s.cell, op))).collect();
        for (cell, op) in cells {
            let value = niri_value(self.ev().state(), self.program, op);
            self.ev_mut().state().signals.write(cell, value);
        }
    }

    /// The outcome a signal holds now, without refreshing it: its value, or the panic of its computation.
    pub fn peek(&self, id: NodeId) -> Result<Owned, Panic> {
        self.ev().state().signals.peek(id)
    }

    /// The value of a signal, refreshed if it is stale, without becoming a dependency of anything (ADR 0049). The
    /// computations it runs go through the evaluator, so the JIT runs its own code here.
    pub fn read_untracked(&mut self, id: NodeId) -> Result<Owned, Panic> {
        let signals = self.ev_mut().state().signals();
        nodes::read_untracked(&signals, self.ev_mut(), id)
    }

    /// A new cell holding `value`, made by the UI (the prop of a component instance). It is logged like the cells of the
    /// program, so that the instance that owns it can release it.
    pub fn new_cell(&mut self, value: Owned) -> NodeId {
        let state = self.ev_mut().state_mut();
        let id = state.signals.cell(value);
        state.made.push((id, None));
        id
    }

    /// Runs every live memo and binding again at the next `flush`: the zone of the system changed, which no signal sees
    /// (ADR 0025, amended for M17).
    pub fn mark_all_stale(&self) {
        self.ev().state().signals.mark_all()
    }

    /// Stores a value in a cell (a prop, or a `state` written by the UI). Its readers run at the next `flush`.
    pub fn write(&self, id: NodeId, value: Owned) {
        self.ev().state().signals.write(id, value)
    }

    /// Starts a transaction of writes (ADR 0031): until `commit_writes` or `rollback_writes`, the writes are logged.
    pub fn begin_writes(&mut self) {
        self.ev_mut().state().signals.begin_journal();
    }

    /// Ends the transaction: its writes stay.
    pub fn commit_writes(&mut self) {
        self.ev_mut().state().signals.commit_journal();
    }

    /// Ends the transaction and undoes its writes (a handler that panics changes nothing, ADR 0009).
    pub fn rollback_writes(&mut self) {
        self.ev_mut().state().signals.rollback_journal();
    }

    /// Refreshes the signals that changed, and gives the bindings whose outcome changed, in the order they ran. The callbacks
    /// of `shell.on_change` are queued: they run as handlers in the next iteration of the loop (ADR 0098).
    pub fn flush(&mut self) -> Vec<NodeId> {
        let sig = self.ev_mut().state().signals.clone();
        let mut changed = sig.flush(self.ev_mut());
        self.ev_mut().state().sched.borrow_mut().queue_changes(&mut changed, |id| sig.peek(id));
        changed
    }

    /// Destroys signals that are no longer needed, e.g. the ones of a scope that is gone.
    pub fn release(&mut self, ids: &[NodeId]) {
        self.ev_mut().state().signals.release(ids)
    }

    /// Whether a signal is still alive.
    pub fn is_live(&self, id: NodeId) -> bool {
        self.ev().state().signals.is_live(id)
    }

    /// The dependencies a binding or memo read on its last run.
    pub fn deps(&self, id: NodeId) -> Vec<NodeId> {
        self.ev().state().signals.deps(id)
    }

    /// The length of the log of made signals: a mark for `made_since`.
    pub fn made_mark(&self) -> usize {
        self.ev().state().made.len()
    }

    /// The signals made since `mark`, in order, with their declaration if they are a `state` or `derived` value.
    pub fn made_since(&self, mark: usize) -> Vec<(NodeId, Option<Declared>)> {
        self.ev().state().made[mark..].to_vec()
    }

    /// Forgets the signals made since `mark`: they were released, or everything that was built has its owner.
    pub fn forget_made(&mut self, mark: usize) {
        self.ev_mut().state_mut().made.truncate(mark);
    }

    /// The items of an array, a range or a map (its pairs), in order: what a `for` region iterates over.
    pub fn items(&self, source: &Owned) -> Vec<Owned> {
        (0..count_of(source)).map(|n| item_at(source, n)).collect()
    }

    /// The text of a value as a string interpolation shows it: the key of an item, in a component path.
    pub fn show(&self, value: &Owned) -> String {
        show_of(value)
    }

    /// The span of the body of a function value (a closure or a function of the program), found through this session's
    /// evaluator, so it holds on each backend (ADR 0049). `None` for a value that is not a function of the program.
    pub fn body_span(&self, f: &Owned) -> Option<Span> {
        let function = self.ev().function_of(f)?;
        Some(self.program.functions[function].body.span)
    }

    /// The panic of a `for` whose items share a key (E0508): at the key closure's span, from its function.
    pub fn duplicate_key(&self, key: &Owned, span: Span) -> Panic {
        let Some(function) = self.ev().function_of(key) else { unreachable!("a key is a closure") };
        let f = &self.program.functions[function];
        Panic {
            code: "E0508",
            message: "two items of a `for` in an element have the same key".to_string(),
            file: f.file.clone(),
            span,
            stack: vec![Frame { function: f.name.clone(), file: f.file.clone(), span }],
        }
    }
}

/// A stack overflow keeps the innermost `KEPT_INNER` frames and the outermost one; one frame in between says how many
/// were left out, and carries the location of the last of them (the call that was left out last).
/// Shared by the interpreter and the JIT (ADR 0035, point 7).
pub fn shorten_overflow(mut panic: Panic) -> Panic {
    let n = panic.stack.len();
    if panic.code != "E0506" || n <= KEPT_INNER + 1 {
        return panic;
    }
    let omitted = n - KEPT_INNER - 1;
    let last_omitted = &panic.stack[n - 2];
    let marker = Frame {
        function: format!("... {omitted} frames omitted ..."),
        file: last_omitted.file.clone(),
        span: last_omitted.span,
    };
    let outermost = panic.stack[n - 1].clone();
    panic.stack.truncate(KEPT_INNER);
    panic.stack.push(marker);
    panic.stack.push(outermost);
    panic
}

/// Whether `value` matches `pat`; the bindings it makes are stored in `locals`. Sema has checked the types, so a
/// pattern and a value of another shape simply do not match.
/// The number of items a `for` loop over `source` visits: the elements of an array, the integers of a range, or the
/// pairs of a map (SPEC 4).
fn count_of(source: &Owned) -> u64 {
    // The length of a range can be 2^64 - 1 (`range(i64::MIN, i64::MAX)`), so it is counted in i128.
    match unaliased(source.info().ty()) {
        Ty::Array(_) => source.array_len() as u64,
        Ty::Range => {
            let (a, b) = source.range();
            (i128::from(b) - i128::from(a)).clamp(0, i128::from(u64::MAX)) as u64
        }
        Ty::Map(..) => source.map_len() as u64,
        other => unreachable!("sema checks that a for loop iterates, found {other}"),
    }
}

/// The item `n` (below `count_of(source)`) of a `for` loop over `source`, owning its own references.
fn item_at(source: &Owned, n: u64) -> Owned {
    match unaliased(source.info().ty()) {
        Ty::Array(_) => source.element(n as usize),
        // `a + n` is below `b`, so it fits i64; wrapping gives it exactly for n above i64::MAX.
        Ty::Range => words::owned_int(source.range().0.wrapping_add(n as i64)),
        Ty::Map(..) => source.map_item(n as usize),
        _ => unreachable!("checked by count_of"),
    }
}

/// The signal a slot holds: its handle as words (a signal captured by a closure, G5).
fn signal_of(v: &Owned) -> NodeId {
    NodeId::from_word(v.words()[0])
}

/// The int an index local holds: its words.
fn int_of(v: &Owned) -> i64 {
    v.words()[0] as i64
}

/// The type behind aliases.
fn unaliased(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => unaliased(ty),
        other => other,
    }
}

impl Machine<'_> {
    /// Whether `value` matches `pat`, binding what it names in `locals` (ADR 0036, "Interpreter (M3-08)", G2). A tuple or
    /// record of words is destructured by its words, a variant by its tag and payload, and a literal by its words; each
    /// part is bound as words (ADR 0036, "Interpreter (M3-08)", G2 and G3).
    fn matches(&self, pat: &MatchPat, value: Owned, locals: &mut [Owned]) -> bool {
        match pat {
            MatchPat::Wild => true,
            MatchPat::Bind(slot) => {
                locals[*slot] = value;
                true
            }
            MatchPat::Tuple(pats) => pats.iter().enumerate().all(|(i, p)| self.matches(p, value.item(i), locals)),
            MatchPat::Record(fields) => fields.iter().all(|(label, p)| self.matches(p, value.field(label), locals)),
            MatchPat::Variant { tag, args, .. } => {
                value.tag() as usize == *tag && {
                    let payload = value.payload();
                    args.iter().zip(payload).all(|(p, part)| self.matches(p, part, locals))
                }
            }
            MatchPat::Lit(lit) => literal_words_match(lit, &value),
        }
    }

    /// The runtime type of `ty` in the current frame, interned (see `concrete_of`).
    fn info_of(&self, ty: &Ty) -> &'static rt::TypeInfo {
        rt::type_info(&closed_of(self.frame(), ty))
    }
}

/// A panic as the flow of an evaluation.
fn panic_flow(panic: Panic) -> Flow {
    Flow::Panic(Box::new(panic))
}

fn into_panic(flow: Flow) -> Panic {
    match flow {
        Flow::Panic(p) => *p,
        Flow::Return(_) | Flow::TailCall(_) | Flow::Break | Flow::Continue => {
            unreachable!("a return or a jump cannot leave its function")
        }
    }
}

impl<'a> Machine<'a> {
    /// The interpreter as the evaluator of a session with `state`, with program output going to `out`.
    pub(crate) fn boxed(program: &'a Program, out: &'a mut dyn Write, st: SessionState) -> Box<dyn Evaluator<'a> + 'a> {
        Box::new(Machine {
            program,
            out,
            globals: vec![None; program.global_count],
            stack: Vec::new(),
            st: SessionSlot::Owned(st),
            depth: 0,
            schemas: HashMap::new(),
        })
    }

    /// Calls a function. `call_span` is the call expression in the caller, or `None` when the
    /// runtime itself calls (the entry point and the initializers).
    fn call(&mut self, id: FnId, args: Vec<Owned>, call_span: Option<Span>) -> Result<Owned, Flow> {
        self.invoke(id, args, Subst::new(), &[], call_span)
    }

    /// Calls function `id` with the substitution `subst` of its type variables (empty for a monomorphic function); `env`
    /// are the values a lambda captured (empty for a function of the program). The tail calls of the function run in
    /// this call's place: a tail call replaces its caller's frame, so the stack does not grow (SPEC 7).
    pub(crate) fn invoke(
        &mut self,
        id: FnId,
        args: Vec<Owned>,
        subst: Subst,
        env: &[Owned],
        call_span: Option<Span>,
    ) -> Result<Owned, Flow> {
        let program = self.program;
        if self.depth + self.stack.len() >= MAX_DEPTH {
            return Err(self.overflow(call_span));
        }
        let mut function = id;
        let mut step = self.run_frame(id, args, subst, env);
        let result = loop {
            match step {
                Err(Flow::TailCall(next)) => {
                    let TailCall { func, args, subst, env } = *next;
                    function = func;
                    step = self.run_frame(func, args, subst, &env);
                }
                other => break other,
            }
        };
        let function = &program.functions[function];
        match result {
            Ok(v) | Err(Flow::Return(v)) => Ok(v),
            Err(Flow::Break | Flow::Continue | Flow::TailCall(_)) => unreachable!("sema keeps jumps inside a loop"),
            Err(Flow::Panic(mut panic)) => {
                if let (Some(caller), Some(span)) = (self.stack.last().map(|frame| frame.func), call_span) {
                    let caller = &program.functions[caller];
                    // An intrinsic has no source location: its own panic is reported at the call, and its frame
                    // is left out of the stack (M1 ticket #13).
                    if function.file.is_empty() && panic.stack.len() == 1 {
                        panic.stack.clear();
                        panic.file = caller.file.clone();
                        panic.span = span;
                    }
                    panic.stack.push(Frame { function: caller.name.clone(), file: caller.file.clone(), span });
                }
                Err(Flow::Panic(panic))
            }
        }
    }

    /// Runs the body of function `id` in a new frame with `args` (and the captures `env`), and pops the frame again. The
    /// result is the body's result: a tail call of the body comes back as `Flow::TailCall`.
    fn run_frame(&mut self, id: FnId, args: Vec<Owned>, subst: Subst, env: &[Owned]) -> Result<Owned, Flow> {
        let function = &self.program.functions[id];
        let mut locals = args;
        locals.resize(function.slots, words::owned_unit());
        for (value, &slot) in env.iter().zip(&function.captures) {
            locals[slot] = value.clone();
        }
        let instance = subst::instance(id, &subst);
        self.stack.push(CallFrame { func: id, instance, subst });
        let result = self.eval(&function.body, &mut locals);
        self.stack.pop();
        result
    }

    /// The call at `call_span` in the current function would exceed `MAX_DEPTH` (E0506). The current function is frame 0;
    /// the callers add their frames as the panic unwinds, so the stack has `MAX_DEPTH` frames in all.
    fn overflow(&self, call_span: Option<Span>) -> Flow {
        let caller = self.stack.last().expect("a call beyond the depth limit has a caller").func;
        let function = &self.program.functions[caller];
        let span = call_span.expect("a call from the program has a span");
        Flow::Panic(Box::new(Panic {
            code: "E0506",
            message: format!("stack overflow (depth {MAX_DEPTH})"),
            file: function.file.clone(),
            span,
            stack: vec![Frame { function: function.name.clone(), file: function.file.clone(), span }],
        }))
    }

    /// A panic in the current function, at `span`. Frame 0 of the stack.
    pub(crate) fn fail(&self, code: &'static str, message: &str, span: Span) -> Flow {
        panic_flow(services::fail(self.caller(), code, message, span))
    }

    /// The concrete types of the argument expressions `args` in the current frame.
    fn concrete_args(&self, args: &[Expr]) -> Vec<Ty> {
        args.iter().map(|a| closed_of(self.frame(), &a.ty).into_owned()).collect()
    }

    /// The frame that runs now.
    fn frame(&self) -> &CallFrame {
        self.stack.last().expect("code runs inside a function")
    }

    /// The words of the value of `e`: every construct evaluates to words (ADR 0036, "Interpreter (M3-08)", G6).
    fn eval_owned(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        self.eval(e, locals)
    }

    /// `arith_words` with the machine's panics at `span`.
    fn arith_rt(&self, op: BinOp, l: &Owned, r: &Owned, span: &Span) -> Result<Owned, Flow> {
        arith_words(op, l, r).map_err(|err| match err {
            ArithError::Overflow => self.fail("E0501", "integer overflow", *span),
            ArithError::DivZero => self.fail("E0502", "division by zero", *span),
        })
    }

    fn bool(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<bool, Flow> {
        Ok(self.eval_owned(e, locals)?.words()[0] != 0)
    }

    fn eval(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        match &e.kind {
            ExprKind::Int(n) => Ok(words::owned_int(*n)),
            ExprKind::Float(x) => Ok(word_of(Ty::Float, x.to_bits())),
            ExprKind::Length(x) => Ok(word_of(Ty::Length, x.to_bits())),
            ExprKind::Duration(n) => Ok(word_of(Ty::Duration, *n as u64)),
            ExprKind::Color(rgba) => Ok(word_of(Ty::Color, u64::from(u32::from_le_bytes(*rgba)))),
            ExprKind::Str(..) => self.eval_str(e, locals),
            ExprKind::Bool(b) => Ok(word_of(Ty::Bool, u64::from(*b))),
            ExprKind::Unit => Ok(words::owned_unit()),
            ExprKind::Local(slot) => Ok(locals[*slot].clone()),
            ExprKind::Global(..) => self.eval_global(e),
            ExprKind::Function(id) => Ok(self.function_value(*id, &e.ty)),
            ExprKind::Lambda { .. } => self.eval_lambda(e, locals),
            ExprKind::Instance(_) | ExprKind::LambdaInstance { .. } | ExprKind::InterpCall { .. } => {
                unreachable!("the interpreter runs the typed IR, which has no instances (ADR 0044)")
            }
            ExprKind::Builtin(b) => Ok(words::builtin_value(self.info_of(&e.ty), *b)),
            ExprKind::Tuple(..) => self.eval_tuple(e, locals),
            ExprKind::Vector { .. } => self.eval_vector(e, locals),
            ExprKind::Record(..) => self.eval_record(e, locals),
            ExprKind::RecordUpdate { .. } => self.eval_record_update(e, locals),
            ExprKind::Field { .. } => self.eval_field(e, locals),
            ExprKind::TupleItem { .. } => self.eval_tuple_item(e, locals),
            ExprKind::Native { .. } => self.eval_native(e, locals),
            ExprKind::Call { .. } => self.eval_call(e, locals),
            ExprKind::Neg(..) => self.eval_neg(e, locals),
            ExprKind::Not(x) => Ok(word_of(Ty::Bool, u64::from(!self.bool(x, locals)?))),
            ExprKind::Binary { .. } => self.eval_binary(e, locals),
            ExprKind::While { .. } => self.eval_while(e, locals),
            ExprKind::If { .. } => self.eval_if(e, locals),
            ExprKind::Array(..) => self.eval_array(e, locals),
            ExprKind::Index { .. } => self.eval_index(e, locals),
            ExprKind::For { .. } => self.eval_for(e, locals),
            ExprKind::Variant { .. } => self.eval_variant(e, locals),
            ExprKind::Try { .. } => self.eval_try(e, locals),
            ExprKind::Assert { .. } => self.eval_assert(e, locals),
            ExprKind::Match { .. } => self.eval_match(e, locals),
            ExprKind::JsonDecode { .. } => self.eval_json_decode(e, locals),
            ExprKind::Block { .. } => self.eval_block(e, locals),
            ExprKind::Element { .. } => self.eval_element(e, locals),
            ExprKind::Children(_) => self.eval_children(e, locals),
            ExprKind::Signal(slot) => self.eval_signal(*slot, locals),
            ExprKind::NewState { .. } => self.eval_new_state(e, locals),
            ExprKind::NewDerived { .. } => self.eval_new_derived(e, locals),
        }
    }

    /// Evaluates `ExprKind::Element` into a description, called by `eval`. No component body runs here. Each prop is a
    /// binding (SPEC 10.2), computed now and kept up to date by the runtime.
    fn eval_element(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Element { kind, props, children } = &e.kind else {
            unreachable!("`eval_element` is called for its kind only")
        };
        let kind = match *kind {
            ElementKind::Component(function) if crate::mono::is_generic_component(self.program, function) => {
                self.component_instance(function, props)
            }
            kind => kind,
        };
        let mut values = Vec::with_capacity(props.len());
        for (label, x) in props {
            let thunk = self.eval_owned(x, locals)?;
            let id = self.binding(thunk, x.span);
            values.push((label.clone(), words::owned_signal(id)));
        }
        let mut kids = Vec::with_capacity(children.len());
        self.children(children, locals, &mut kids)?;
        Ok(element_words(ElementValue { kind, props: values, children: kids }))
    }

    /// The use of the generic component `function` with `props` in the current frame: the types of the props select the
    /// instance, so that its body knows the types of its values, as in a monomorphized program.
    fn component_instance(&self, function: FnId, props: &[(Arc<str>, Expr)]) -> ElementKind {
        let tys: Vec<Ty> = props.iter().map(|(_, x)| concrete_in(self.frame(), &x.ty)).collect();
        let labels = props.iter().map(|(label, _)| &**label);
        let mut s = crate::mono::component_subst(self.program, function, labels.zip(&tys));
        for ty in s.values_mut() {
            *ty = subst::close(ty, &Subst::new());
        }
        ElementKind::ComponentInstance { function, instance: subst::element_instance(function, &s) as usize }
    }

    /// Makes a binding of the closure `thunk`: its value is the closure's, and it is recomputed when what it read changes.
    fn binding(&mut self, thunk: Owned, span: Span) -> NodeId {
        let signals = self.st.signals();
        let owner = self.st.owner;
        let id = nodes::binding(&signals, self, owner, thunk, span);
        self.st.made.push((id, None));
        id
    }

    /// Calls a closure or function value from outside a call of the program (a binding, a region of the UI), with the
    /// span of the call for the stack.
    pub(crate) fn call_closure(&mut self, f: &Owned, args: Vec<Owned>, span: Span) -> Result<Owned, Panic> {
        let words::Named::Closure { func, subst, env } = words::named_of(f) else {
            unreachable!("sema checks that a closure is called")
        };
        let value = self.invoke(func, args, subst, &env, Some(span)).map_err(into_panic)?;
        Ok(value)
    }

    /// Evaluates `ExprKind::Children`, called by `eval`: the children of a branch or item, as an array.
    fn eval_children(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Children(list) = &e.kind else { unreachable!("`eval_children` is called for its kind only") };
        let mut out = Vec::with_capacity(list.len());
        self.children(list, locals, &mut out)?;
        Ok(nodes::children_words(out))
    }

    /// Evaluates `ExprKind::Signal`, called by `eval`: a tracked read of the signal in the slot.
    fn eval_signal(&mut self, slot: usize, locals: &mut [Owned]) -> Result<Owned, Flow> {
        let id = signal_of(&locals[slot]);
        let signals = self.st.signals();
        nodes::read(&signals, self, id).map_err(|p| Flow::Panic(Box::new(p)))
    }

    /// Evaluates `ExprKind::NewState`, called by `eval`: a new cell holding the value.
    fn eval_new_state(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::NewState { value, name, schema, ty } = &e.kind else {
            unreachable!("`eval_new_state` is called for its kind only")
        };
        let owned = self.eval_owned(value, locals)?;
        let id = nodes::new_state(&self.st.signals(), owned);
        self.st.log_made(
            id,
            Some(Declared { name: name.clone(), derived: false, schema: schema.clone(), ty: ty.clone() }),
        );
        Ok(words::owned_signal(id))
    }

    /// Evaluates `ExprKind::NewDerived`, called by `eval`: a memo of the closure, computed now.
    fn eval_new_derived(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::NewDerived { thunk, name } = &e.kind else {
            unreachable!("`eval_new_derived` is called for its kind only")
        };
        let closure = self.eval_owned(thunk, locals)?;
        let signals = self.st.signals();
        let owner = self.st.owner();
        let id = nodes::new_derived(&signals, owner, self, closure, e.span);
        self.st.log_made(id, Some(Declared { name: name.clone(), derived: true, schema: None, ty: None }));
        Ok(words::owned_signal(id))
    }

    /// Evaluates the children of an element in order, appending the elements and regions they give to `out`. A region is
    /// a binding and the closures of its branches or items; the UI builds them (SPEC 10.2).
    fn children(&mut self, children: &[Child], locals: &mut Vec<Owned>, out: &mut Vec<Owned>) -> Result<(), Flow> {
        for child in children {
            let value = match child {
                Child::One(x) => self.eval_owned(x, locals)?,
                Child::Select { select, branches } => {
                    let thunk = self.eval_owned(select, locals)?;
                    let select_id = self.binding(thunk, select.span);
                    let mut closures = Vec::with_capacity(branches.len());
                    for b in branches {
                        closures.push(self.eval_owned(b, locals)?);
                    }
                    region_words(Region::Select { select: select_id, branches: closures, span: select.span })
                }
                Child::Each { items, key, body, key_span } => {
                    let thunk = self.eval_owned(items, locals)?;
                    let items_id = self.binding(thunk, items.span);
                    let key = self.eval_owned(key, locals)?;
                    let body = self.eval_owned(body, locals)?;
                    region_words(Region::Each { items: items_id, key, body, key_span: *key_span, span: items.span })
                }
            };
            out.push(value);
        }
        Ok(())
    }

    /// Evaluates `ExprKind::Str`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_str(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Str(parts) = &e.kind else { unreachable!("`eval_str` is called for its kind only") };
        let mut text = String::new();
        for part in parts {
            match part {
                StrPart::Text(t) => text.push_str(t),
                StrPart::Expr(x) => {
                    let owned = self.eval_owned(x, locals)?;
                    text.push_str(&show_of(&owned));
                }
            }
        }
        Ok(Owned::new(vec![rt::str_new(&text)], rt::type_info(&Ty::Str)))
    }

    /// Evaluates `ExprKind::Global`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_global(&mut self, e: &Expr) -> Result<Owned, Flow> {
        let ExprKind::Global(g) = &e.kind else { unreachable!("`eval_global` is called for its kind only") };
        if let Some(Native::Niri(op)) = self.program.source_of(*g) {
            return self.niri_source(op);
        }
        Ok(match &self.globals[*g] {
            // A generalised global (`let nothing = []`) is read at the type of this use (ADR 0036, G4).
            Some(owned) => {
                let ty = closed_of(self.frame(), &e.ty);
                owned.clone().retype(&ty)
            }
            // Sema rejects direct uses of a later top-level `let`; a use through a function
            // called by an earlier initializer is not checked yet (see the M1 tracer notes).
            None => unreachable!("global {g} is read before its initializer ran"),
        })
    }

    /// Evaluates `ExprKind::Lambda`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_lambda(&mut self, e: &Expr, locals: &mut [Owned]) -> Result<Owned, Flow> {
        let ExprKind::Lambda { func, captures } = &e.kind else {
            unreachable!("`eval_lambda` is called for its kind only")
        };
        let env = captures.iter().map(|&slot| locals[slot].clone()).collect();
        let instance = subst::instance(*func, &self.frame().subst);
        Ok(words::function_value(self.info_of(&e.ty), *func as u64, u64::from(instance), env))
    }

    /// The function value of the top-level function `func`, whose type in the expression is `ty`: its instance is the
    /// substitution the call would make (see `callee_subst_in`).
    fn function_value(&self, func: FnId, ty: &Ty) -> Owned {
        let subst = callee_subst_in(self.program, self.frame(), func, ty);
        let instance = subst::instance(func, &subst);
        words::function_value(self.info_of(ty), func as u64, u64::from(instance), Vec::new())
    }

    /// Evaluates `ExprKind::Vector`, called by `eval`: the components of the arguments in order. A `Color` gives its
    /// premultiplied components (ADR 0084).
    fn eval_vector(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Vector { args } = &e.kind else { unreachable!("`eval_vector` is called for its kind only") };
        let mut words: Vec<u64> = Vec::new();
        for x in args {
            let part = self.eval_owned(x, locals)?;
            if matches!(scalar(part.info().ty()), Ty::Color) {
                let [r, g, b, a] = (part.words()[0] as u32).to_le_bytes();
                words.extend(kachel_rt::value_ops::premultiplied([r, g, b, a]).map(f64::to_bits));
            } else {
                words.extend_from_slice(part.words());
            }
        }
        Ok(Owned::new(words, self.info_of(&e.ty)))
    }

    /// Evaluates `ExprKind::Tuple`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_tuple(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Tuple(items) = &e.kind else { unreachable!("`eval_tuple` is called for its kind only") };
        let mut parts = Vec::with_capacity(items.len());
        for x in items {
            parts.push(self.eval_owned(x, locals)?);
        }
        let info = self.info_of(&e.ty);
        let words = rt::build::tuple(info, parts.into_iter().map(Owned::into_words).collect());
        Ok(Owned::new(words, info))
    }

    /// Evaluates `ExprKind::Record`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_record(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Record(fields) = &e.kind else { unreachable!("`eval_record` is called for its kind only") };
        let mut parts: Vec<(&str, Owned)> = Vec::with_capacity(fields.len());
        for (label, x) in fields {
            parts.push((&**label, self.eval_owned(x, locals)?));
        }
        let info = self.info_of(&e.ty);
        let fields: Vec<(&str, Vec<u64>)> = parts.into_iter().map(|(l, v)| (l, v.into_words())).collect();
        Ok(Owned::new(rt::build::record(info, fields), info))
    }

    /// Evaluates `ExprKind::RecordUpdate`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506). The record is
    /// changed in place when it is not shared (`Owned::with_field`).
    fn eval_record_update(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::RecordUpdate { base, fields } = &e.kind else {
            unreachable!("`eval_record_update` is called for its kind only")
        };
        let mut record = self.eval_owned(base, locals)?;
        for (label, x) in fields {
            let v = self.eval_owned(x, locals)?;
            record = record.with_field(label, v);
        }
        Ok(record)
    }

    /// Evaluates `ExprKind::Field`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_field(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Field { base, label } = &e.kind else { unreachable!("`eval_field` is called for its kind only") };
        let record = self.eval_owned(base, locals)?;
        // A component or a swizzle of a vector (ADR 0084).
        if matches!(scalar(record.info().ty()), Ty::Vec(_)) {
            return Ok(record.swizzle(label));
        }
        Ok(record.field(label))
    }

    /// Evaluates `ExprKind::TupleItem`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_tuple_item(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::TupleItem { base, index } = &e.kind else {
            unreachable!("`eval_tuple_item` is called for its kind only")
        };
        let tuple = self.eval_owned(base, locals)?;
        Ok(tuple.item(*index))
    }

    /// Evaluates `ExprKind::JsonDecode`, called by `eval` (ADR 0020): the text, decoded to the schema's type.
    fn eval_json_decode(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::JsonDecode { schema, arg } = &e.kind else {
            unreachable!("`eval_json_decode` is called for its kind only")
        };
        let arg = self.eval_owned(arg, locals)?;
        let Some(text) = words::text_of(&arg) else { unreachable!("sema checks that json.decode takes a string") };
        match schema {
            Some(schema) => Ok(crate::json::decode(self.program, schema, text)),
            None => {
                let schema = self.instance_schema(&e.ty);
                Ok(crate::json::decode(self.program, &schema, text))
            }
        }
    }

    /// The schema of the type that a `json.decode` of type `ty` (a `Result[a, string]` with variables of the frame's
    /// function) decodes into in this frame: made once per type (ADR 0124).
    fn instance_schema(&mut self, ty: &Ty) -> Rc<JsonSchema> {
        let concrete = concrete_in(self.frame(), ty);
        if let Some(schema) = self.schemas.get(&concrete) {
            return schema.clone();
        }
        let Ty::Enum { args, .. } = &concrete else { unreachable!("json.decode has the type Result[a, string]") };
        let schema = Rc::new(crate::json::schema_of(self.program, &args[0]));
        self.schemas.insert(concrete, schema.clone());
        schema
    }

    /// Evaluates `ExprKind::Native`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_native(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Native { native, args, .. } = &e.kind else {
            unreachable!("`eval_native` is called for its kind only")
        };
        Ok({
            if let Some(native_fn) = kachel_rt::natives::native_fn(*native) {
                let words = self.eval_args_owned(args, locals)?;
                // The patterns are the expression types (their variables give the natives their type arguments, in
                // the order of the natives' signatures); the concrete types they are solved against come from the frame.
                let params: Vec<Ty> = args.iter().map(|a| a.ty.to_ty()).collect();
                let arg_tys = self.concrete_args(args);
                let ret = closed_of(self.frame(), &e.ty).into_owned();
                let sig = Signature { params: &params, ret: &e.ty };
                return self.native_words(native_fn, sig, words, &arg_tys, &ret, &e.span);
            }
            let words = self.eval_args_owned(args, locals)?;
            let owned = match native {
                Native::Float(_)
                | Native::Math(_)
                | Native::Str(_)
                | Native::Color(_)
                | Native::Material(_)
                | Native::Array(_)
                | Native::Map(_)
                | Native::Re(_)
                | Native::Fuzzy(_)
                | Native::Settings(_) => {
                    unreachable!("kachel-rt runs {native:?}")
                }
                Native::Json(_) => unreachable!("kachel-rt runs json.encode; json.decode is lowered with its type"),
                Native::Time(op) => self.time_op(*op, words, e.span)?,
                Native::Proc(op) => self.proc_op(*op, words, e.span)?,
                Native::Fs(op) => self.fs_op(*op, words, e.span)?,
                Native::Picture(op) => self.picture_op(*op, words, e.span)?,
                Native::Niri(op) => self.niri_native(*op, words, e.span)?,
                Native::Shell(op) => self.shell_op(*op, words, e.span)?,
                Native::Dbus(op) => self.dbus_op(*op, words, e.span)?,
                Native::Calls(op) => self.calls_op(*op, words, e.span)?,
                Native::Cover(op) => self.cover_op(*op, words, e.span)?,
                Native::Icons(op) => services::icons_op(*op, &words),
                Native::Polkit(op) => self.polkit_op(*op, words, e.span)?,
                Native::Apps(op) => self.apps_op(*op, words, e.span)?,
                Native::Audio(op) => self.audio_op(*op, words, e.span)?,
                Native::Brightness(op) => self.brightness_op(*op, words, e.span)?,
                Native::Clipboard(op) => self.clipboard_op(*op, words, e.span)?,
                Native::Idle(op) => self.idle_op(*op, words, e.span)?,
                Native::Keyboard(op) => self.keyboard_op(*op, words, e.span)?,
                Native::System(op) => self.system_op(*op, words, e.span)?,
                Native::Nightlight(op) => self.nightlight_op(*op, words, e.span)?,
                Native::Lock(op) => self.lock_op(*op, words, e.span)?,
                Native::Http(op) => self.http_op(*op, words, e.span)?,
            };
            owned
        })
    }

    /// Evaluates `ExprKind::Call`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_call(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Call { callee, args, tail } = &e.kind else {
            unreachable!("`eval_call` is called for its kind only")
        };
        // A function or a built-in named by the call is called without making its value (ADR 0036, G5).
        let target = match &callee.kind {
            ExprKind::Function(id) => Callee::Func {
                func: *id,
                subst: callee_subst_in(self.program, self.frame(), *id, &callee.ty),
                env: Vec::new(),
            },
            ExprKind::Builtin(b) => Callee::Builtin(*b),
            _ => {
                let f = self.eval_owned(callee, locals)?;
                callee_of(&f)
            }
        };
        match target {
            Callee::Func { func, subst, env } => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, locals)?);
                }
                // An intrinsic has no source location and no frame of its own to replace: it is called as an ordinary call
                // (its panic is reported at the call, M1 ticket #13), so only the functions of the program are tail-called.
                if *tail && !self.program.functions[func].file.is_empty() {
                    // The caller's `invoke` runs the call in its own frame (SPEC 7).
                    return Err(Flow::TailCall(Box::new(TailCall { func, args: values, subst, env })));
                }
                self.invoke(func, values, subst, &env, Some(e.span))
            }
            Callee::Builtin(b) if signature::runs_on_words(b) => {
                let words = self.eval_args_owned(args, locals)?;
                let arg_tys = self.concrete_args(args);
                let ret = closed_of(self.frame(), &e.ty).into_owned();
                self.builtin_words(b, words, &arg_tys, &ret, &e.span)
            }
            Callee::Builtin(b) => {
                let words = self.eval_args_owned(args, locals)?;
                self.builtin(b, words, &e.span)
            }
        }
    }

    /// Evaluates `ExprKind::Neg`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_neg(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Neg(x) = &e.kind else { unreachable!("`eval_neg` is called for its kind only") };
        let x = self.eval_owned(x, locals)?;
        let word = x.words()[0];
        Ok(match scalar(x.info().ty()) {
            Ty::Int => word_of(Ty::Int, self.checked_neg(word as i64, e)? as u64),
            Ty::Duration => word_of(Ty::Duration, self.checked_neg(word as i64, e)? as u64),
            Ty::Float => word_of(Ty::Float, (-f64::from_bits(word)).to_bits()),
            Ty::Length => word_of(Ty::Length, (-f64::from_bits(word)).to_bits()),
            Ty::Vec(n) => {
                let words = x.words()[..usize::from(*n)].iter().map(|w| (-f64::from_bits(*w)).to_bits()).collect();
                Owned::new(words, rt::type_info(x.info().ty()))
            }
            other => unreachable!("sema checks that a number is negated, found {other}"),
        })
    }

    /// The negation of `n` at the span of `e`; `i64::MIN` overflows (E0501).
    fn checked_neg(&self, n: i64, e: &Expr) -> Result<i64, Flow> {
        n.checked_neg().ok_or_else(|| self.fail("E0501", "integer overflow", e.span))
    }

    /// Evaluates `ExprKind::Binary`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_binary(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Binary { op, lhs, rhs } = &e.kind else {
            unreachable!("`eval_binary` is called for its kind only")
        };
        let boolean = |b: bool| Ok(word_of(Ty::Bool, u64::from(b)));
        match op {
            BinOp::And => boolean(self.bool(lhs, locals)? && self.bool(rhs, locals)?),
            BinOp::Or => boolean(self.bool(lhs, locals)? || self.bool(rhs, locals)?),
            BinOp::Eq | BinOp::Ne => {
                // Structural equality, as `value_ops::eq` gives it for the type: floats compare as IEEE 754 does
                // (NaN is not equal to itself, -0.0 equals 0.0), inside tuples, records and enums too.
                let l = self.eval_owned(lhs, locals)?;
                let r = self.eval_owned(rhs, locals)?;
                let same = value_ops::eq(l.info().ty(), l.words(), r.words());
                boolean(if *op == BinOp::Eq { same } else { !same })
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let l = self.eval_owned(lhs, locals)?;
                let r = self.eval_owned(rhs, locals)?;
                let o = value_ops::order(l.info().ty(), l.words(), r.words());
                boolean(match op {
                    BinOp::Lt => o.is_lt(),
                    BinOp::Le => o.is_le(),
                    BinOp::Gt => o.is_gt(),
                    _ => o.is_ge(),
                })
            }
            _ => {
                let l = self.eval_owned(lhs, locals)?;
                let r = self.eval_owned(rhs, locals)?;
                Ok(self.arith_rt(*op, &l, &r, &e.span)?)
            }
        }
    }

    /// Evaluates `ExprKind::While`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_while(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::While { cond, body } = &e.kind else { unreachable!("`eval_while` is called for its kind only") };
        Ok({
            while self.bool(cond, locals)? {
                match self.eval(body, locals) {
                    Ok(_) | Err(Flow::Continue) => {}
                    Err(Flow::Break) => break,
                    Err(other) => return Err(other),
                }
            }
            words::owned_unit()
        })
    }

    /// Evaluates `ExprKind::If`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_if(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::If { cond, then, els } = &e.kind else { unreachable!("`eval_if` is called for its kind only") };
        Ok({
            if self.bool(cond, locals)? {
                self.eval(then, locals)?
            } else {
                self.eval(els, locals)?
            }
        })
    }

    /// Evaluates `ExprKind::Array`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_array(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Array(items) = &e.kind else { unreachable!("`eval_array` is called for its kind only") };
        // The items stay owned until the array is built: a panic in a later item drops the earlier ones, which releases
        // them (into_words would give up their references without releasing them).
        let mut owned = Vec::with_capacity(items.len());
        for x in items {
            owned.push(self.eval_owned(x, locals)?);
        }
        let elems: Vec<Vec<u64>> = owned.into_iter().map(Owned::into_words).collect();
        let info = self.info_of(&e.ty);
        Ok(Owned::new(rt::build::array(info, elems), info))
    }

    /// Evaluates `ExprKind::Index`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_index(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Index { base, index } = &e.kind else { unreachable!("`eval_index` is called for its kind only") };
        let items = self.eval_owned(base, locals)?;
        let i = self.eval_owned(index, locals)?.words()[0] as i64;
        let len = items.array_len();
        match usize::try_from(i) {
            Ok(i) if i < len => Ok(items.element(i)),
            _ => Err(self.fail("E0503", &format!("index {i} out of bounds for length {len}"), e.span)),
        }
    }

    /// Evaluates `ExprKind::For`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_for(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::For { pat, iter, body } = &e.kind else { unreachable!("`eval_for` is called for its kind only") };
        Ok({
            let source = self.eval_owned(iter, locals)?;
            for n in 0..count_of(&source) {
                let item = item_at(&source, n);
                if !self.matches(pat, item, locals) {
                    unreachable!("sema checks that a for pattern is irrefutable")
                }
                match self.eval(body, locals) {
                    Ok(_) | Err(Flow::Continue) => {}
                    Err(Flow::Break) => break,
                    Err(other) => return Err(other),
                }
            }
            words::owned_unit()
        })
    }

    /// Evaluates `ExprKind::Variant`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_variant(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Variant { tag, args, .. } = &e.kind else {
            unreachable!("`eval_variant` is called for its kind only")
        };
        // The payload's parts are the words of the arguments, typed as the arguments are; the enum's type is the
        // expression's concrete type (ADR 0036, "Interpreter (M3-08)", G3).
        let mut payload = Vec::with_capacity(args.len());
        for a in args {
            payload.push(self.eval_owned(a, locals)?);
        }
        let parts = payload.iter().map(|p| (p.info().ty().clone(), p.layout().ptrs().to_vec())).collect();
        let words: Vec<u64> = payload.into_iter().flat_map(Owned::into_words).collect();
        let info = self.info_of(&e.ty);
        Ok(Owned::new(rt::build::variant(info, *tag as u64, parts, &words), info))
    }

    /// Evaluates `ExprKind::Try`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_try(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Try { operand, ok_tag } = &e.kind else { unreachable!("`eval_try` is called for its kind only") };
        let value = self.eval_owned(operand, locals)?;
        if value.tag() as usize == *ok_tag {
            let mut payload = value.payload();
            return Ok(payload.swap_remove(0));
        }
        // `None` or `Err`: the enclosing function returns the value itself (SPEC 7), at its own return type.
        Err(Flow::Return(self.returned(value)))
    }

    /// The words of `value` (an enum value) typed as the enclosing function's return type, which has the same layout
    /// (`?` returns `None` or `Err` of that type). A function without a function type keeps the type of `value`.
    fn returned(&self, value: Owned) -> Owned {
        let frame = self.frame();
        let Ty::Fn(_, ret) = &self.program.functions[frame.func].ty else { return value };
        let info = rt::type_info(&closed_of(frame, ret));
        if info.layout().ptrs() != value.layout().ptrs() {
            return value;
        }
        Owned::new(value.into_words(), info)
    }

    /// Evaluates `ExprKind::Assert`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_assert(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Assert { cond, text } = &e.kind else {
            unreachable!("`eval_assert` is called for its kind only")
        };
        Ok({
            if !self.bool(cond, locals)? {
                return Err(self.fail("E0504", &format!("assertion failed: {text}"), e.span));
            }
            words::owned_unit()
        })
    }

    /// Evaluates `ExprKind::Match`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_match(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Match { scrutinee, arms } = &e.kind else {
            unreachable!("`eval_match` is called for its kind only")
        };
        Ok({
            let value = self.eval_owned(scrutinee, locals)?;
            let mut chosen = None;
            for arm in arms {
                if !self.matches(&arm.pat, value.clone(), locals) {
                    continue;
                }
                if let Some(guard) = &arm.guard {
                    if !self.bool(guard, locals)? {
                        continue;
                    }
                }
                chosen = Some(&arm.body);
                break;
            }
            match chosen {
                Some(body) => self.eval(body, locals)?,
                None => unreachable!("sema checks that a match is exhaustive"),
            }
        })
    }

    /// Evaluates `ExprKind::Block`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_block(&mut self, e: &Expr, locals: &mut Vec<Owned>) -> Result<Owned, Flow> {
        let ExprKind::Block { stmts, tail } = &e.kind else { unreachable!("`eval_block` is called for its kind only") };
        Ok({
            for s in stmts {
                match s {
                    Stmt::Let { slot, value } => {
                        let v = self.eval(value, locals)?;
                        locals[*slot] = v;
                    }
                    Stmt::Expr(x) => {
                        self.eval(x, locals)?;
                    }
                    Stmt::Return(x) => {
                        let v = self.eval(x, locals)?;
                        return Err(Flow::Return(v));
                    }
                    Stmt::WriteState { slot, value, name, span } => {
                        let owned = self.eval_owned(value, locals)?;
                        let id = signal_of(&locals[*slot]);
                        let signals = self.st.signals();
                        if let Err((code, message)) = nodes::write_state(&signals, id, owned, name, *span) {
                            return Err(self.fail(code, &message, *span));
                        }
                    }
                    Stmt::Assign { slot, value } => {
                        // `xs = append(xs, v)` takes the array out of its variable, so that it is
                        // not shared and grows in place.
                        if let Some(item) = self.append_to_self(*slot, value, locals)? {
                            let array = std::mem::replace(&mut locals[*slot], words::owned_unit());
                            locals[*slot] = array.push(item);
                            continue;
                        }
                        let v = self.eval(value, locals)?;
                        locals[*slot] = v;
                    }
                    Stmt::Update { slot, root: _, path, value, span } => {
                        let v = self.eval_owned(value, locals)?;
                        let steps: Vec<Step<'_>> = path
                            .iter()
                            .map(|step| match step {
                                PathStep::Field(label) => Step::Field(label),
                                PathStep::Index(slot) => Step::Index(int_of(&locals[*slot])),
                            })
                            .collect();
                        let root = std::mem::replace(&mut locals[*slot], words::owned_unit());
                        let root = root;
                        if let Err(out) = root.check_path(&steps) {
                            return Err(self.index_error(out, span));
                        }
                        locals[*slot] = root.set_path(&steps, v);
                    }
                    Stmt::Break => return Err(Flow::Break),
                    Stmt::Continue => return Err(Flow::Continue),
                }
            }
            match tail {
                Some(t) => self.eval(t, locals)?,
                None => words::owned_unit(),
            }
        })
    }

    /// A built-in call. Sema has checked the arity and the argument type.
    /// `arg_tys` and `ret` are the concrete types of the call (used when the built-in runs on words).
    pub(crate) fn builtin(&mut self, b: Builtin, mut args: Vec<Owned>, span: &Span) -> Result<Owned, Flow> {
        // The built-ins that the backends run: `print`, `assert` and `panic` (the others run on words, `builtin_words`).
        let arg = args.pop().unwrap_or_else(|| unreachable!("sema checks the arity of built-ins"));
        match b {
            Builtin::Print => {
                let text = show_of(&arg);
                crate::log::stdout_line(&mut *self.out, &text);
                Ok(words::owned_unit())
            }
            // Called as a value, `assert` has no source text to name (a direct call names it, see `ExprKind::Assert`).
            Builtin::Assert if arg.words()[0] != 0 => Ok(words::owned_unit()),
            Builtin::Assert => Err(self.fail("E0504", "assertion failed", *span)),
            Builtin::Panic => {
                let message = text(&arg).to_string();
                Err(self.fail("E0505", &message, *span))
            }
            other => unreachable!("sema checks the argument of {}, found {}", other.name(), show_of(&arg)),
        }
    }

    /// A built-in that runs on words (`signature::runs_on_words`), called with its argument words `args` at `span`: the
    /// result is its words. `arg_tys` and `ret` are the concrete types of the call.
    fn builtin_words(
        &mut self,
        b: Builtin,
        args: Vec<Owned>,
        arg_tys: &[Ty],
        ret: &Ty,
        span: &Span,
    ) -> Result<Owned, Flow> {
        let native = kachel_rt::natives::builtin_fn(b).expect("a built-in on words has a native");
        let (params, sig_ret) = builtin_signature(b).expect("a built-in on words has a signature");
        let sig = Signature { params: &params, ret: &sig_ret };
        self.native_words(native, sig, args, arg_tys, ret, span)
    }

    /// Calls the native `native` with the argument words `args` (the words of the arguments of the call, in order) at
    /// `span`. The types come from the call expression, not from the values (ADR 0036, "Interpreter (M3-08)"): `arg_tys`
    /// are the concrete types of the arguments and `ret` the concrete type of the call. The result is its words.
    fn native_words(
        &mut self,
        native: NativeFn,
        sig: Signature<'_>,
        args: Vec<Owned>,
        arg_tys: &[Ty],
        ret: &Ty,
        span: &Span,
    ) -> Result<Owned, Flow> {
        let mut solved = solve(sig.params, arg_tys);
        bind(sig.ret, ret, &mut solved, false);
        let words: Vec<u64> = args.iter().flat_map(|o| o.words().iter().copied()).collect();
        let ret_ty = instantiate(sig.ret, &solved);
        let ret_info = rt::type_info(&ret_ty);
        // The type arguments, then the result type, then the parameter types (ADR 0036, "Services (M3-06)").
        let tys: Vec<&'static TypeInfo> = type_vars(sig.params, sig.ret)
            .iter()
            .map(|v| rt::type_info(&instantiate(&Ty::Var(*v), &solved)))
            .chain(std::iter::once(ret_info))
            .chain(sig.params.iter().map(|p| rt::type_info(&instantiate(p, &solved))))
            .collect();
        let mut out = vec![0u64; ret_info.layout().words()];

        let mut host = NativeHost {
            rt: RtCtx { call: Some(call_back), ..RtCtx::default() },
            // SAFETY: the machine outlives this call, and the native reaches it only through the callback, while this frame
            // holds no other use of it.
            machine: unsafe {
                std::mem::transmute::<*mut Machine<'_>, *mut Machine<'static>>(self as *mut Machine<'_>)
            },
            span: *span,
            pending: None,
        };
        // SAFETY: `host.rt` is a valid context with the callback; `tys` has one entry per type variable, `words` the words
        // of the parameters, and `out` room for the result (its size is the layout of the result type).
        let code = unsafe { native(&mut host.rt, tys.as_ptr(), words.as_ptr(), out.as_mut_ptr()) };
        drop(args);
        if let Some(flow) = host.pending.take() {
            return Err(flow);
        }
        if code == PANIC {
            let panic = host.rt.panic.take().expect("a native that returns PANIC has set its panic");
            return Err(self.fail(panic.code, &panic.message, *span));
        }
        debug_assert_eq!(code, OK);
        // The result stays words (ADR 0036, "Interpreter (M3-08)", G4): a read of it at its type is a plain word read.
        Ok(Owned::new(out, ret_info))
    }

    /// The words of the argument expressions `args`, in order (the arguments of a native or a built-in on words).
    fn eval_args_owned(&mut self, args: &[Expr], locals: &mut Vec<Owned>) -> Result<Vec<Owned>, Flow> {
        args.iter().map(|a| self.eval_owned(a, locals)).collect()
    }

    /// For `xs = append(xs, v)` on the variable `slot`: the value `v`, evaluated first, if the assignment has
    /// that form. The array is then taken out of the variable and grown in place.
    fn append_to_self(&mut self, slot: usize, value: &Expr, locals: &mut Vec<Owned>) -> Result<Option<Owned>, Flow> {
        let ExprKind::Call { callee, args, .. } = &value.kind else {
            return Ok(None);
        };
        let is_append = matches!(callee.kind, ExprKind::Builtin(Builtin::Append));
        let is_self = matches!(args.first().map(|a| &a.kind), Some(ExprKind::Local(s)) if *s == slot);
        if !(is_append && is_self) {
            return Ok(None);
        }
        Ok(Some(self.eval_owned(&args[1], locals)?))
    }

    /// The E0503 panic of an index outside its array, at `span`.
    fn index_error(&self, out: OutOfBounds, span: &Span) -> Flow {
        self.fail("E0503", &format!("index {} out of bounds for length {}", out.index, out.len), *span)
    }
    /// The text of a value for `print` and interpolation: a string is written as it is.
    /// The frame that runs now, for the services (`services::Caller`).
    fn caller(&self) -> Caller<'a> {
        Caller { program: self.program, func: self.frame().func }
    }

    /// The operations of `std/time` (ADR 0025), called by `eval_native` (`services::time_op`).
    fn time_op(&mut self, op: TimeOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::time_op(self, caller, op, args, span).map_err(panic_flow)
    }

    /// A read of a niri source (ADR 0027), called by `eval_global` (`services::niri_source`).
    fn niri_source(&mut self, op: NiriOp) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::niri_source(self, caller, op).map_err(panic_flow)
    }

    /// The actions of `kachel/niri` (ADR 0027), called by `eval_native` (`services::niri_native`).
    fn niri_native(&mut self, op: NiriOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::niri_native(self, caller, op, args, span).map_err(panic_flow)
    }

    /// The actions of `kachel/shell` (ADR 0030), called by `eval_native` (`services::shell_op`).
    fn shell_op(&mut self, op: ShellOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::shell_op(self, caller, op, args, span).map_err(panic_flow)
    }

    /// The operations of `kachel/calls` (ADR 0111), called by `eval_native` (`services::calls_op`).
    fn calls_op(&mut self, op: CallsOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::calls_op(self, caller, op, args, span).map_err(panic_flow)
    }

    /// The operations of `kachel/dbus` (ADR 0102), called by `eval_native` (`services::dbus_op`).
    fn dbus_op(&mut self, op: DbusOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::dbus_op(self, caller, op, args, span).map_err(panic_flow)
    }

    /// The operations of `std/fs` (ADR 0093), called by `eval_native` (`services::fs_op`).
    fn fs_op(&mut self, op: FsOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::fs_op(self, caller, op, args, span).map_err(panic_flow)
    }

    /// The pictures of `kachel/material` (ADR 0092), called by `eval_native` (`services::picture_op`).
    fn picture_op(&mut self, op: PictureOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::picture_op(self, caller, op, args, span).map_err(panic_flow)
    }

    /// The operations of `std/proc` (SPEC 9.3), called by `eval_native` (`services::proc_op`).
    fn cover_op(&mut self, op: CoverOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::cover_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn apps_op(&mut self, op: AppsOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::apps_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn audio_op(&mut self, op: AudioOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::audio_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn brightness_op(&mut self, op: BrightnessOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::brightness_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn clipboard_op(&mut self, op: ClipboardOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::clipboard_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn keyboard_op(&mut self, op: KeyboardOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::keyboard_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn idle_op(&mut self, op: IdleOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::idle_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn system_op(&mut self, op: SystemOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::system_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn nightlight_op(&mut self, op: NightlightOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::nightlight_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn lock_op(&mut self, op: LockOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::lock_op(self, caller, op, args, span).map_err(panic_flow)
    }

    fn proc_op(&mut self, op: ProcOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::proc_op(self, caller, op, args, span).map_err(panic_flow)
    }

    /// The operations of `std/http` (ADR 0125, #342), called by `eval_native` (`services::http_op`).
    fn http_op(&mut self, op: HttpOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::http_op(self, caller, op, args, span).map_err(panic_flow)
    }

    /// The operations of `kachel/polkit` (ADR 0121), called by `eval_native` (`services::polkit_op`).
    fn polkit_op(&mut self, op: PolkitOp, args: Vec<Owned>, span: Span) -> Result<Owned, Flow> {
        let caller = self.caller();
        services::polkit_op(self, caller, op, args, span).map_err(panic_flow)
    }
}

/// What a native sees behind its context: the `RtCtx` first (the callback gets the host back from it), then the machine
/// that runs the closures, the span of the call, and the flow of a closure that panicked.
#[repr(C)]
struct NativeHost {
    rt: RtCtx,
    machine: *mut Machine<'static>,
    span: Span,
    pending: Option<Flow>,
}

/// The callback of `RtCtx::call`: runs the closure `closure` in the interpreter.
///
/// # Safety
/// `ctx` is the `rt` field of a `NativeHost` of `Machine::native_words`, and the arguments follow `kachel_rt::CallHook`.
unsafe extern "C" fn call_back(
    ctx: *mut RtCtx,
    closure: u64,
    tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    // SAFETY: `RtCtx` is the first field of the `repr(C)` `NativeHost`, which `native_words` made.
    let host = &mut *(ctx as *mut NativeHost);
    match host.call_closure(closure, tys, args, ret) {
        Ok(()) => OK,
        Err(flow) => {
            host.pending = Some(flow);
            host.rt.panicking = 1;
            PANIC
        }
    }
}

impl NativeHost {
    /// Runs the closure object `closure` (borrowed) with the parameter words `args` and the result type of `tys` (ADR
    /// 0036, "Interpreter (M3-08)", G5): a function of the program runs with the substitution of its instance and its
    /// captures, and a built-in runs with the types the native passed.
    fn call_closure(
        &mut self,
        closure: u64,
        tys: *const &'static TypeInfo,
        args: *const u64,
        ret: *mut u64,
    ) -> Result<(), Flow> {
        // SAFETY: the machine is the one that runs the native, and the native does not use it while the callback runs.
        let machine = unsafe { &mut *self.machine };
        let program = machine.program;
        // The function value is shared for the call (its references are given back when it ends).
        let fn_info = rt::type_info(&Ty::Fn(Vec::new(), Box::new(Ty::Unit)));
        let function = rt::share_words(&[closure], fn_info);
        let named = words::named_of(&function);
        let arity = match &named {
            words::Named::Builtin(b) => builtin_arity(*b),
            words::Named::Closure { func, .. } => program.functions[*func].params,
        };
        // SAFETY: the native passes one type per parameter, then the result type (`kachel_rt::CallHook`).
        let sig = unsafe { std::slice::from_raw_parts(tys, arity + 1) };
        let param_tys: Vec<Ty> = sig[..arity].iter().map(|t| t.ty().clone()).collect();
        let ret_ty = sig[arity].ty().clone();
        let words: usize = sig[..arity].iter().map(|t| t.layout().words()).sum();
        // SAFETY: the native passes the words of the parameters, `words` of them.
        let arg_words = unsafe { std::slice::from_raw_parts(args, words) };
        let mut owned_args = Vec::with_capacity(arity);
        let mut at = 0;
        for info in &sig[..arity] {
            let n = info.layout().words();
            owned_args.push(rt::share_words(&arg_words[at..at + n], info));
            at += n;
        }
        let result: Owned = match named {
            words::Named::Builtin(b) if signature::runs_on_words(b) => {
                machine.builtin_words(b, owned_args, &param_tys, &ret_ty, &self.span)?
            }
            words::Named::Builtin(b) => machine.builtin(b, owned_args, &self.span)?,
            words::Named::Closure { func, subst, env } => {
                let values = owned_args;
                machine.invoke(func, values, subst, &env, Some(self.span))?
            }
        };
        drop(function);
        for (i, word) in result.into_words().into_iter().enumerate() {
            // SAFETY: `ret` has room for the words of the result, which the native sized from the result type.
            unsafe { *ret.add(i) = word };
        }
        Ok(())
    }
}

/// The number of arguments of a built-in used as a value. `print`, `assert` and `panic` take one argument; the others
/// have a signature (`builtin_signature`).
fn builtin_arity(builtin: Builtin) -> usize {
    builtin_signature(builtin).map_or(1, |(params, _)| params.len())
}

/// A string argument of a native operation that the interpreter still runs (`shell.bar`). Sema has checked the type.
fn text(v: &Owned) -> &str {
    words::text_of(v).unwrap_or_else(|| unreachable!("sema checks that a string is passed, found {}", v.info().ty()))
}

#[cfg(test)]
#[path = "interp_words_tests.rs"]
mod words_tests;
