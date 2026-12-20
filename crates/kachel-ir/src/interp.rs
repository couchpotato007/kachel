//! The tree-walking interpreter. Panics carry a stack: frame 0 is the function where the failing
//! operation is, each following frame is a caller at the call expression, ending with `main`.

use crate::event::{Action, ProcKind, Sched};
use crate::shell::{Anchor, Watcher};
use crate::rt_conv::{self};
use crate::signal::{self, EqFn, Host, NodeId, Signals};
use crate::signature::{self, bind, builtin_signature, instantiate, solve, type_vars, Signature};
use crate::{proc as process, BinOp, Builtin, Child, ElementKind, Expr, ExprKind, FnId, MatchPat, Native, PathStep, Program, Stmt, StrPart, Ty};
use indexmap::IndexMap;
use kachel_diag::Span;
use kachel_rt::subst::{self, Subst};
use kachel_rt::{self as rt, value_ops, NativeFn, OutOfBounds, Owned, RtCtx, Step, TypeInfo, OK, PANIC};
use kachel_std::{NiriOp, ProcOp, ShellOp, TimeOp};
use niri_ipc::{Action as NiriAction, WorkspaceReferenceArg};
use serde::Serialize;
use std::borrow::Cow;
use std::cell::RefCell;

use std::hash::{Hash, Hasher};
use std::io::Write;
use std::rc::Rc;

/// A runtime value. Top-level functions and builtins are referred to by id; a lambda is a closure.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f64),
    /// A `Length` in pixels (M2).
    Length(f64),
    /// A `Duration` in milliseconds (M2).
    Duration(i64),
    /// A `Time`: UTC milliseconds since the epoch (M2 ticket #24).
    Time(i64),
    /// A `Color` as RGBA bytes (M2).
    Color([u8; 4]),
    Str(Rc<str>),
    Bool(bool),
    Unit,
    Function(FnId),
    Closure(Rc<Closure>),
    Builtin(Builtin),
    /// A tuple: its items in order.
    Tuple(Rc<[Value]>),
    /// A record: its fields sorted by label.
    Record(Rc<Vec<(Rc<str>, Value)>>),
    /// A variant of an enum: the enum's index in `Program::enums`, the tag, and the payload in order.
    Variant {
        enum_id: usize,
        tag: usize,
        payload: Rc<[Value]>,
    },
    /// An array: its elements in order.
    Array(Rc<Vec<Value>>),
    /// A range: the integers from the first up to, not including, the second.
    Range(i64, i64),
    /// A map: its entries in insertion order. Keys are compared structurally (`Key`).
    Map(Rc<IndexMap<Key, Value>>),
    /// A compiled regular expression (M2 ticket #23, ADR 0021). It has no constraint, so it is never a key.
    Regex(Rc<kachel_rt::natives::re::Compiled>),
    /// An element description (SPEC 10.1): evaluating an element does not run component bodies.
    Element(Rc<ElementValue>),
    /// A signal of the runtime (SPEC 10.2): a `state` cell, a `derived` memo, a prop, or a binding of an element prop.
    /// A read of it gives the value it holds; a program never sees the id.
    Signal(NodeId),
    /// A control-flow region of an element description, built by the UI one branch or item at a time (SPEC 10.2).
    Region(Rc<Region>),
    /// A value of the runtime layout (ADR 0036, M3-08): its words and its type. No construct makes one yet; a value
    /// that is destructured is first read into the variant above by `Machine::legacy`.
    Rt(Owned),
}

/// A control-flow region: the binding that says which branch or items are taken, and the closures that build them.
#[derive(Debug, Clone, PartialEq)]
pub enum Region {
    /// `if` or `match`: `select` is the binding of `(index, value)`; `branches[index]` gives the children of the branch.
    Select {
        select: NodeId,
        branches: Vec<Owned>,
        span: Span,
    },
    /// `for`: `items` is the binding of the items; `key` and `body` are closures of one item.
    Each {
        items: NodeId,
        key: Owned,
        body: Owned,
        key_span: Span,
        span: Span,
        in_place: bool,
    },
}

/// What a signal of a component body is: its name, whether it is a `derived` value (else a `state`), and the JSON shape
/// of a `state`'s type (what `--state` decodes into).
#[derive(Debug, Clone)]
pub struct Declared {
    pub name: Rc<str>,
    pub derived: bool,
    pub schema: Option<crate::JsonSchema>,
    /// The type of a `state`, as the checker prints it (ADR 0034).
    pub ty: Option<String>,
}

/// The equality that cuts off a memo or a binding whose new value equals the old one.
fn value_eq() -> EqFn<Owned> {
    Rc::new(|a: &Owned, b: &Owned| a == b)
}

/// An element description: what it builds, its props (by label) and its children, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementValue {
    pub kind: ElementKind,
    /// Each prop is a signal handle (a binding of the element).
    pub props: Vec<(Rc<str>, Owned)>,
    /// Each child is an element or a region, as words (see `rt_conv::element_or_region`).
    pub children: Vec<Owned>,
}

/// A map key: a value compared and hashed structurally. Sema allows only keys with `hash`, so a float or a
/// function never gets here; their hashes are arbitrary but consistent.
#[derive(Debug, Clone, PartialEq)]
pub struct Key(pub Value);

impl Eq for Key {}

impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_value(&self.0, state);
    }
}

fn hash_value<H: Hasher>(v: &Value, state: &mut H) {
    match v {
        Value::Element(_) => unreachable!("sema rejects elements as keys"),
        Value::Signal(_) | Value::Region(_) => unreachable!("a signal is never a key"),
        Value::Rt(_) => unreachable!("a key is read by `legacy` before it is hashed"),
        Value::Int(n) => {
            0u8.hash(state);
            n.hash(state);
        }
        Value::Str(s) => {
            1u8.hash(state);
            s.hash(state);
        }
        Value::Bool(b) => {
            2u8.hash(state);
            b.hash(state);
        }
        Value::Unit => 3u8.hash(state),
        Value::Float(x) => {
            4u8.hash(state);
            x.to_bits().hash(state);
        }
        // Sema rejects a `Length` as a map key (no `hash`, like a float); the arm only keeps the match total.
        Value::Length(x) => {
            11u8.hash(state);
            x.to_bits().hash(state);
        }
        Value::Duration(n) => {
            12u8.hash(state);
            n.hash(state);
        }
        Value::Time(n) => {
            14u8.hash(state);
            n.hash(state);
        }
        Value::Color(rgba) => {
            13u8.hash(state);
            rgba.hash(state);
        }
        Value::Tuple(items) => {
            5u8.hash(state);
            for x in items.iter() {
                hash_value(x, state);
            }
        }
        Value::Record(fields) => {
            6u8.hash(state);
            for (label, x) in fields.iter() {
                label.hash(state);
                hash_value(x, state);
            }
        }
        Value::Variant { enum_id, tag, payload } => {
            7u8.hash(state);
            enum_id.hash(state);
            tag.hash(state);
            for x in payload.iter() {
                hash_value(x, state);
            }
        }
        Value::Array(items) => {
            8u8.hash(state);
            items.len().hash(state);
            for x in items.iter() {
                hash_value(x, state);
            }
        }
        Value::Range(a, b) => {
            9u8.hash(state);
            a.hash(state);
            b.hash(state);
        }
        Value::Map(_) | Value::Function(_) | Value::Closure(_) | Value::Builtin(_) | Value::Regex(_) => {
            10u8.hash(state)
        }
    }
}

/// A lambda value: its function and its environment, the values it captured when it was created.
/// Captures are copies and cannot be assigned (sema E0206), so a call starts from the same values.
#[derive(Debug)]
pub struct Closure {
    pub func: FnId,
    pub env: Vec<Value>,
    /// The substitution of the frame that made the lambda: its body's types are in that frame's variables (ADR 0036,
    /// "Interpreter (M3-08)", G2 and G5). A closure read from words has the substitution of its instance.
    pub subst: Subst,
}

impl PartialEq for Closure {
    /// Closures are equal only to themselves (`==` on functions is not allowed by sema anyway).
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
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
    Return(Value),
    /// `break` and `continue` unwind to the innermost loop. Sema keeps them inside a loop body.
    Break,
    Continue,
    /// Boxed: a panic is rare, and the size of `Flow` is the size of every `Result` the evaluator returns, which
    /// decides how much stack one call of the program takes.
    Panic(Box<Panic>),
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
fn word_of(ty: Ty, word: u64) -> Owned {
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
    let ty = scalar(l.info().ty());
    let (a, b) = (l.words().first().copied().unwrap_or(0), r.words().first().copied().unwrap_or(0));
    Ok(match ty {
        Ty::Float => word_of(Ty::Float, float_op(op, f64::from_bits(a), f64::from_bits(b)).to_bits()),
        Ty::Length => word_of(Ty::Length, float_op(op, f64::from_bits(a), f64::from_bits(b)).to_bits()),
        Ty::Int => word_of(Ty::Int, int_op(op, a as i64, b as i64)? as u64),
        Ty::Duration => word_of(Ty::Duration, int_op(op, a as i64, b as i64)? as u64),
        Ty::Str => {
            let (Some(x), Some(y)) = (rt_conv::text_of(l), rt_conv::text_of(r)) else {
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

/// Whether the words `owned` are the literal pattern `lit` (ADR 0036, "Interpreter (M3-08)", G3). A literal pattern is an
/// int, a bool or a string (`lower.rs`), compared by its words; any other literal is a bug.
pub(crate) fn literal_words_match(lit: &Value, owned: &Owned) -> bool {
    match lit {
        Value::Int(n) => owned.words()[0] == *n as u64,
        Value::Bool(b) => owned.words()[0] == u64::from(*b),
        Value::Str(s) => rt_conv::text_of(owned) == Some(&**s),
        other => unreachable!("a literal pattern is an int, a bool or a string, found {other:?}"),
    }
}

/// The words of an element description: an opaque object of type `Element` (see `rt_conv::element_or_region`).
fn element_words(element: ElementValue) -> Owned {
    Owned::new(vec![rt::opaque_new(Box::new(element))], rt::type_info(&Ty::Element))
}

/// The words of a control-flow region: an opaque object of type `Element`, as an element description is.
fn region_words(region: Region) -> Owned {
    Owned::new(vec![rt::opaque_new(Box::new(region))], rt::type_info(&Ty::Element))
}

/// The interpreter's value of `v` in the frame `frame`, whose expression type is `ty` (see `Machine::legacy`).
pub(crate) fn legacy_in(program: &Program, frame: &CallFrame, v: Value, ty: &Ty) -> Value {
    match v {
        Value::Rt(owned) => {
            rt_conv::from_rt(&owned, &closed_of(frame, ty), program).unwrap_or_else(|err| panic!("internal error: {err}"))
        }
        other => other,
    }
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
    Func { func: FnId, subst: Subst, env: Vec<Value> },
    Builtin(Builtin),
}

pub(crate) struct Machine<'a> {
    pub(crate) program: &'a Program,
    out: &'a mut dyn Write,
    globals: Vec<Option<Value>>,
    /// The call frames being run, innermost last.
    stack: Vec<CallFrame>,
    /// The signals of the program: cells, memos and bindings (SPEC 10.2). They hold the words of the runtime layout (ADR
    /// 0036, "Signals and UI"); the interpreter converts at its reads and writes (`owned` and `value_of`). M3-08 removes
    /// the conversions with the interpreter's own values.
    signals: Signals<Owned, Panic>,
    /// Every signal made so far, in order, with its declaration if it is a `state` or `derived` value. The UI takes the
    /// ones made by a closure from the position before the call.
    made: Vec<(NodeId, Option<Declared>)>,
    /// The event loop's state: the clock, the timers and the due queue (ADR 0025).
    sched: Rc<RefCell<Sched>>,
    /// The scope that owns the signals made now: a component instance (its index in the UI tree), or `ROOT_OWNER` for the
    /// program. A binding made in a scope keeps its owner, and so does a source opened by its computation.
    owner: usize,
    /// The sources opened so far (`time.now`), in order. A source is open until its owner is released.
    sources: Vec<Source>,
}

/// The owner of the signals of `main` and of the handlers: the program itself, which lives until the run ends.
pub const ROOT_OWNER: usize = usize::MAX;

/// An open source (SPEC 9.1): its identity is the owner, the call site and the arguments, or for a niri source (ADR 0027)
/// the owner and the operation. Its cell holds its value; its timer or process, or the niri service, updates the cell.
struct Source {
    owner: usize,
    site: Option<(FnId, Span)>,
    /// The arguments of the call, as runtime words (identity is compared on them).
    args: Vec<Owned>,
    cell: NodeId,
    name: String,
    niri: Option<NiriOp>,
}

impl<'a> Machine<'a> {
    /// The words of a value, for the signal graph (see the field `signals`).
    /// M3-08: a conversion at the boundary of the interpreter, removed with its own values.
    pub(crate) fn owned(&self, value: &Value) -> Owned {
        rt_conv::owned_of(value, self.program).unwrap_or_else(|err| panic!("internal error: {err}"))
    }

    /// The value of words the signal graph holds (see `owned`).
    /// M3-08: a conversion at the boundary of the interpreter, removed with its own values.
    pub(crate) fn value_of(&self, owned: &Owned) -> Value {
        rt_conv::value_from(owned, self.program).unwrap_or_else(|err| panic!("internal error: {err}"))
    }

    /// The words of the arguments of a call, as a source identifies them (see `Source::args`).
    fn owned_args(&self, args: &[Value]) -> Vec<Owned> {
        args.iter().map(|arg| self.owned(arg)).collect()
    }
}

impl<'a> Host<Owned, Panic> for Machine<'a> {
    fn run_thunk(&mut self, thunk: &Owned, span: Span) -> Result<Owned, Panic> {
        let closure = self.value_of(thunk);
        let value = self.call_closure(&closure, Vec::new(), span)?;
        Ok(self.owned(&value))
    }

    fn run_thunk_in(&mut self, owner: usize, thunk: &Owned, span: Span) -> Result<Owned, Panic> {
        let saved = std::mem::replace(&mut self.owner, owner);
        let result = self.run_thunk(thunk, span);
        self.owner = saved;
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

/// A program whose top-level lets are set, which the caller can call function by function (the runtime of
/// `kachel render`, which runs component bodies to build a tree). Program output goes to `out`.
pub struct Session<'a> {
    machine: Machine<'a>,
}

impl<'a> Session<'a> {
    /// Sets the top-level lets, in initialisation order, on the event loop `sched`.
    pub(crate) fn new(program: &'a Program, out: &'a mut dyn Write, sched: Rc<RefCell<Sched>>) -> Result<Session<'a>, Panic> {
        crate::rt_conv::install(program);
        kachel_rt::time::install_zone(sched.borrow().zone());
        let mut machine = Machine {
            signals: Signals::new(),
            made: Vec::new(),
            program,
            out,
            globals: vec![None; program.global_count],
            stack: Vec::new(),
            sched,
            owner: ROOT_OWNER,
            sources: Vec::new(),
        };
        for &(global, init) in &program.inits {
            // A source is read at each use, not set once (ADR 0027).
            if program.source_of(global).is_some() {
                continue;
            }
            let value = machine.call(init, Vec::new(), None).map_err(into_panic)?;
            machine.globals[global] = Some(value);
        }
        Ok(Session { machine })
    }

    /// Calls function `func` with `args`, as a computation of `owner` (a component's body, or `ROOT_OWNER`).
    pub fn call(&mut self, owner: usize, func: FnId, args: Vec<Owned>) -> Result<Owned, Panic> {
        // The arguments are words: a props record keeps the signal of each prop in its fields (ADR 0036, G6).
        let args: Vec<Value> = args.into_iter().map(Value::Rt).collect();
        let saved = std::mem::replace(&mut self.machine.owner, owner);
        let result = self.machine.call(func, args, None).map_err(into_panic);
        self.machine.owner = saved;
        result.map(|value| self.machine.owned(&value))
    }

    /// Calls a closure value of the program (the thunk of a binding, or a branch or item of a region) with `args`, as a
    /// computation of `owner`. `span` is where the UI calls it, for the stack of a panic.
    pub fn call_closure(&mut self, owner: usize, f: &Owned, args: Vec<Owned>, span: Span) -> Result<Owned, Panic> {
        let f = self.machine.value_of(f);
        let args: Vec<Value> = args.into_iter().map(Value::Rt).collect();
        let saved = std::mem::replace(&mut self.machine.owner, owner);
        let result = self.machine.call_closure(&f, args, span);
        self.machine.owner = saved;
        result.map(|value| self.machine.owned(&value))
    }

    /// Destroys the sources that `owner` opened: their timers are cancelled and their cells released (a scope that is
    /// gone takes its sources with it, SPEC 9.1).
    pub fn release_owner(&mut self, owner: usize) {
        let cells: Vec<NodeId> = self.machine.sources.iter().filter(|s| s.owner == owner).map(|s| s.cell).collect();
        if cells.is_empty() {
            return;
        }
        self.machine.sources.retain(|s| s.owner != owner);
        self.machine.sched.borrow_mut().release_cells(&cells);
        self.machine.signals.release(&cells);
    }

    /// The number of timers that are scheduled and not yet handled (the loop waits for them, SPEC 7).
    pub fn pending_timers(&self) -> usize {
        self.machine.sched.borrow().pending_count()
    }

    /// The number of open processes (SPEC 9.3): one-shot runs and callbacks until they finish, and `lines` sources until
    /// their owner is released.
    pub fn open_procs(&self) -> usize {
        self.machine.sched.borrow().open_proc_count()
    }

    /// The open sources: their cell, the owner, and the name the scene shows (`time.now(1s)`, with `source` before it).
    pub fn sources(&self) -> Vec<(NodeId, usize, String)> {
        self.machine
            .sources
            .iter()
            .map(|s| (s.cell, s.owner, s.name.clone()))
            .collect()
    }

    /// Calls the `each_output` callbacks for the outputs that appeared, and closes the surfaces of those that went (ADR 0030).
    pub(crate) fn check_outputs(&mut self) {
        self.machine.check_outputs();
    }

    /// Writes the niri sources that are open again, after an event of the service changed its state (ADR 0027).
    pub(crate) fn refresh_niri(&mut self) {
        let cells: Vec<(NodeId, NiriOp)> = self
            .machine
            .sources
            .iter()
            .filter_map(|s| s.niri.map(|op| (s.cell, op)))
            .collect();
        for (cell, op) in cells {
            let value = self.machine.niri_value(op);
            self.machine.signals.write(cell, value);
        }
    }

    /// The outcome a signal holds now, without refreshing it: its value, or the panic of its computation.
    pub fn peek(&self, id: NodeId) -> Result<Owned, Panic> {
        self.machine.signals.peek(id)
    }

    /// A new cell holding `value`, made by the UI (the prop of a component instance). It is logged like the cells of the
    /// program, so that the instance that owns it can release it.
    pub fn new_cell(&mut self, value: Owned) -> NodeId {
        let id = self.machine.signals.cell(value);
        self.machine.made.push((id, None));
        id
    }

    /// Stores a value in a cell (a prop, or a `state` written by the UI). Its readers run at the next `flush`.
    pub fn write(&self, id: NodeId, value: Owned) {
        self.machine.signals.write(id, value)
    }

    /// Starts a transaction of writes (ADR 0031): until `commit_writes` or `rollback_writes`, the writes are logged.
    pub fn begin_writes(&mut self) {
        self.machine.signals.begin_journal();
    }

    /// Ends the transaction: its writes stay.
    pub fn commit_writes(&mut self) {
        self.machine.signals.commit_journal();
    }

    /// Ends the transaction and undoes its writes (a handler that panics changes nothing, ADR 0009).
    pub fn rollback_writes(&mut self) {
        self.machine.signals.rollback_journal();
    }

    /// Refreshes the signals that changed, and gives the bindings whose outcome changed, in the order they ran.
    pub fn flush(&mut self) -> Vec<NodeId> {
        let sig = self.machine.signals.clone();
        sig.flush(&mut self.machine)
    }

    /// Destroys signals that are no longer needed, e.g. the ones of a scope that is gone.
    pub fn release(&mut self, ids: &[NodeId]) {
        self.machine.signals.release(ids)
    }

    /// Whether a signal is still alive.
    pub fn is_live(&self, id: NodeId) -> bool {
        self.machine.signals.is_live(id)
    }

    /// The dependencies a binding or memo read on its last run.
    pub fn deps(&self, id: NodeId) -> Vec<NodeId> {
        self.machine.signals.deps(id)
    }

    /// How many signals have been made so far: a mark for `made_since`.
    pub fn made_mark(&self) -> usize {
        self.machine.made.len()
    }

    /// The signals made since `mark`, in order, with their declaration if they are a `state` or `derived` value.
    pub fn made_since(&self, mark: usize) -> Vec<(NodeId, Option<Declared>)> {
        self.machine.made[mark..].to_vec()
    }

    /// The items of an array, a range or a map (its pairs), in order: what a `for` region iterates over.
    pub fn items(&self, source: &Owned) -> Vec<Owned> {
        (0..count_of(source)).map(|n| item_at(source, n)).collect()
    }

    /// The text of a value as a string interpolation shows it: the key of an item, in a component path.
    pub fn show(&self, value: &Owned) -> String {
        self.machine.show(&self.machine.value_of(value))
    }

    /// The panic of a `for` whose items share a key (E0508): at the key closure's span, from its function.
    pub fn duplicate_key(&self, key: &Owned, span: Span) -> Panic {
        let key = self.machine.value_of(key);
        let function = match &key {
            Value::Closure(c) => c.func,
            Value::Function(id) => *id,
            other => unreachable!("a key is a closure, found {other:?}"),
        };
        let f = &self.machine.program.functions[function];
        Panic {
            code: "E0508",
            message: "two items of a `for` in an element have the same key".to_string(),
            file: f.file.clone(),
            span,
            stack: vec![Frame {
                function: f.name.clone(),
                file: f.file.clone(),
                span,
            }],
        }
    }
}

/// A stack overflow keeps the innermost `KEPT_INNER` frames and the outermost one; one frame in between says how many
/// were left out, and carries the location of the last of them (the call that was left out last).
pub(crate) fn shorten_overflow(mut panic: Panic) -> Panic {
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
        Ty::Range => rt_conv::owned_int(source.range().0.wrapping_add(n as i64)),
        Ty::Map(..) => source.map_item(n as usize),
        _ => unreachable!("checked by count_of"),
    }
}

/// The signal a slot holds: its handle as words (a signal captured by a closure, G5), or a legacy signal value.
fn signal_of(v: &Value) -> NodeId {
    match v {
        Value::Rt(owned) => NodeId::from_word(owned.words()[0]),
        Value::Signal(id) => *id,
        other => unreachable!("a signal slot holds a signal, found {other:?}"),
    }
}

/// The int an index local holds: its words, or a legacy int (until every producer gives words).
fn int_of(v: &Value) -> i64 {
    match v {
        Value::Rt(owned) => owned.words()[0] as i64,
        Value::Int(i) => *i,
        other => unreachable!("sema checks that an index is an int, found {other:?}"),
    }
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
    fn matches(&self, pat: &MatchPat, value: Value, locals: &mut [Value]) -> bool {
        match (pat, value) {
            (MatchPat::Wild, _) => true,
            (MatchPat::Bind(slot), v) => {
                locals[*slot] = v;
                true
            }
            (MatchPat::Tuple(pats), Value::Rt(owned)) => {
                pats.iter().enumerate().all(|(i, p)| self.matches(p, Value::Rt(owned.item(i)), locals))
            }
            (MatchPat::Record(fields), Value::Rt(owned)) => {
                fields.iter().all(|(label, p)| self.matches(p, Value::Rt(owned.field(label)), locals))
            }
            (MatchPat::Variant { tag, args, .. }, Value::Rt(owned)) => {
                owned.tag() as usize == *tag && {
                    let payload = owned.payload();
                    args.iter().zip(payload).all(|(p, part)| self.matches(p, Value::Rt(part), locals))
                }
            }
            (MatchPat::Lit(lit), Value::Rt(owned)) => literal_words_match(lit, &owned),
            // A value that is not words (a legacy value, until G6) is matched as a value.
            (pat, v) => match_pattern(pat, &v, locals),
        }
    }

    /// The runtime type of `ty` in the current frame, interned (see `concrete_of`).
    fn info_of(&self, ty: &Ty) -> &'static rt::TypeInfo {
        rt::type_info(&closed_of(self.frame(), ty))
    }
}

fn match_pattern(pat: &MatchPat, value: &Value, locals: &mut [Value]) -> bool {
    match (pat, value) {
        (MatchPat::Wild, _) => true,
        (MatchPat::Bind(slot), v) => {
            locals[*slot] = v.clone();
            true
        }
        (MatchPat::Lit(lit), v) => lit == v,
        (
            MatchPat::Variant { enum_id, tag, args },
            Value::Variant {
                enum_id: e,
                tag: t,
                payload,
            },
        ) => {
            enum_id == e
                && tag == t
                && args.iter().zip(payload.iter()).all(|(p, x)| match_pattern(p, x, locals))
        }
        (MatchPat::Tuple(pats), Value::Tuple(items)) => {
            pats.iter().zip(items.iter()).all(|(p, x)| match_pattern(p, x, locals))
        }
        (MatchPat::Record(fields), Value::Record(values)) => fields.iter().all(|(label, p)| {
            match values.iter().find(|(l, _)| l == label) {
                Some((_, x)) => match_pattern(p, x, locals),
                None => false,
            }
        }),
        _ => false,
    }
}

fn into_panic(flow: Flow) -> Panic {
    match flow {
        Flow::Panic(p) => *p,
        Flow::Return(_) | Flow::Break | Flow::Continue => {
            unreachable!("a return or a jump cannot leave its function")
        }
    }
}

impl<'a> Machine<'a> {
    /// Calls a function. `call_span` is the call expression in the caller, or `None` when the
    /// runtime itself calls (the entry point and the initializers).
    fn call(&mut self, id: FnId, args: Vec<Value>, call_span: Option<Span>) -> Result<Value, Flow> {
        self.invoke(id, args, Subst::new(), &[], call_span)
    }

    /// Calls function `id` with the substitution `subst` of its type variables (empty for a monomorphic function); `env`
    /// are the values a lambda captured (empty for a function of the program).
    pub(crate) fn invoke(
        &mut self,
        id: FnId,
        args: Vec<Value>,
        subst: Subst,
        env: &[Value],
        call_span: Option<Span>,
    ) -> Result<Value, Flow> {
        let program = self.program;
        if self.stack.len() >= MAX_DEPTH {
            return Err(self.overflow(call_span));
        }
        let function = &program.functions[id];
        let mut locals = args;
        locals.resize(function.slots, Value::Rt(rt_conv::owned_unit()));
        for (value, &slot) in env.iter().zip(&function.captures) {
            locals[slot] = value.clone();
        }
        let instance = subst::instance(id, &subst);
        self.stack.push(CallFrame { func: id, instance, subst });
        let result = self.eval(&function.body, &mut locals);
        self.stack.pop();
        match result {
            Ok(v) | Err(Flow::Return(v)) => Ok(v),
            Err(Flow::Break | Flow::Continue) => unreachable!("sema keeps jumps inside a loop"),
            Err(Flow::Panic(mut panic)) => {
                if let (Some(caller), Some(span)) = (self.stack.last().map(|frame| frame.func), call_span) {
                    let caller = &program.functions[caller];
                    // An intrinsic has no source location: its own panic is reported at the call, and its frame
                    // is left out of the stack (M1 ticket #13).
                    if function.file.is_empty() && panic.stack.len() == 1 {
                        panic.stack.clear();
                        panic.file = caller.file.clone();
                        panic.span = span.clone();
                    }
                    panic.stack.push(Frame {
                        function: caller.name.clone(),
                        file: caller.file.clone(),
                        span,
                    });
                }
                Err(Flow::Panic(panic))
            }
        }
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
            stack: vec![Frame {
                function: function.name.clone(),
                file: function.file.clone(),
                span,
            }],
        }))
    }

    /// A panic in the current function, at `span`. Frame 0 of the stack.
    pub(crate) fn fail(&self, code: &'static str, message: &str, span: Span) -> Flow {
        let id = self.stack.last().expect("code runs inside a function").func;
        let function = &self.program.functions[id];
        Flow::Panic(Box::new(Panic {
            code,
            message: message.to_string(),
            file: function.file.clone(),
            span,
            stack: vec![Frame {
                function: function.name.clone(),
                file: function.file.clone(),
                span,
            }],
        }))
    }

    /// The concrete type of `ty` in the current frame: the frame's substitution applied to it (ADR 0036, "Interpreter
    /// (M3-08)"). A monomorphic frame has an empty substitution, and `ty` is used as it is.
    /// The interpreter's value of `v`, whose expression type is `ty`: a `Value::Rt` is read into its variant through
    /// `rt_conv::from_rt`, at the concrete type; any other value is returned unchanged.
    pub(crate) fn legacy(&self, v: Value, ty: &Ty) -> Value {
        legacy_in(self.program, self.frame(), v, ty)
    }

    /// The argument values `values` (the values of the expressions `args`), each normalised by `legacy` at its expression's
    /// type, for the sites that read their arguments as values.
    fn legacy_args(&self, values: Vec<Value>, args: &[Expr]) -> Vec<Value> {
        values.into_iter().zip(args).map(|(v, a)| self.legacy(v, &a.ty)).collect()
    }

    /// The concrete types of the argument expressions `args` in the current frame.
    fn concrete_args(&self, args: &[Expr]) -> Vec<Ty> {
        args.iter().map(|a| closed_of(self.frame(), &a.ty).into_owned()).collect()
    }

    /// The frame that runs now.
    fn frame(&self) -> &CallFrame {
        self.stack.last().expect("code runs inside a function")
    }

    /// The value of `e`, normalised by `legacy`: what a site that destructures the value reads.
    fn eval_value(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let v = self.eval(e, locals)?;
        Ok(self.legacy(v, &e.ty))
    }

    /// The words of the value of `e` (G1): a `Value::Rt` is taken as it is; any other value is converted at the
    /// concrete type of `e`, until its producer gives words.
    fn eval_owned(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Owned, Flow> {
        let v = self.eval(e, locals)?;
        Ok(self.words_of(v, &e.ty))
    }

    /// The words of `v`, a value of the expression type `ty`: a `Value::Rt` is taken as it is, and any other value is
    /// converted at the concrete type of `ty`.
    fn words_of(&self, v: Value, ty: &Ty) -> Owned {
        match v {
            Value::Rt(owned) => owned,
            other => {
                let ty = closed_of(self.frame(), ty);
                rt_conv::to_rt(&other, &ty, self.program).unwrap_or_else(|err| panic!("internal error: {err}"))
            }
        }
    }

    /// `arith_words` with the machine's panics at `span`.
    fn arith_rt(&self, op: BinOp, l: &Owned, r: &Owned, span: &Span) -> Result<Owned, Flow> {
        arith_words(op, l, r).map_err(|err| match err {
            ArithError::Overflow => self.fail("E0501", "integer overflow", *span),
            ArithError::DivZero => self.fail("E0502", "division by zero", *span),
        })
    }

    fn bool(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<bool, Flow> {
        match self.eval(e, locals)? {
            Value::Rt(owned) => Ok(owned.words()[0] != 0),
            Value::Bool(b) => Ok(b),
            other => unreachable!("sema checks that a bool is expected, found {other:?}"),
        }
    }

    fn eval(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        match &e.kind {
            ExprKind::Int(n) => Ok(Value::Rt(rt_conv::owned_int(*n))),
            ExprKind::Float(x) => Ok(Value::Rt(word_of(Ty::Float, x.to_bits()))),
            ExprKind::Length(x) => Ok(Value::Rt(word_of(Ty::Length, x.to_bits()))),
            ExprKind::Duration(n) => Ok(Value::Rt(word_of(Ty::Duration, *n as u64))),
            ExprKind::Color(rgba) => Ok(Value::Rt(word_of(Ty::Color, u64::from(u32::from_le_bytes(*rgba))))),
            ExprKind::Str(..) => self.eval_str(e, locals),
            ExprKind::Bool(b) => Ok(Value::Rt(word_of(Ty::Bool, u64::from(*b)))),
            ExprKind::Unit => Ok(Value::Rt(rt_conv::owned_unit())),
            ExprKind::Local(slot) => Ok(locals[*slot].clone()),
            ExprKind::Global(..) => self.eval_global(e),
            ExprKind::Function(id) => Ok(Value::Rt(self.function_value(*id, &e.ty))),
            ExprKind::Lambda { .. } => self.eval_lambda(e, locals),
            ExprKind::Builtin(b) => Ok(Value::Rt(rt_conv::builtin_value(self.info_of(&e.ty), *b))),
            ExprKind::Tuple(..) => self.eval_tuple(e, locals),
            ExprKind::Record(..) => self.eval_record(e, locals),
            ExprKind::RecordUpdate { .. } => self.eval_record_update(e, locals),
            ExprKind::Field { .. } => self.eval_field(e, locals),
            ExprKind::TupleItem { .. } => self.eval_tuple_item(e, locals),
            ExprKind::Native { .. } => self.eval_native(e, locals),
            ExprKind::Call { .. } => self.eval_call(e, locals),
            ExprKind::Neg(..) => self.eval_neg(e, locals),
            ExprKind::Not(x) => Ok(Value::Rt(word_of(Ty::Bool, u64::from(!self.bool(x, locals)?)))),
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
    fn eval_element(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Element { kind, props, children } = &e.kind else {
            unreachable!("`eval_element` is called for its kind only")
        };
        let mut values = Vec::with_capacity(props.len());
        for (label, x) in props {
            let thunk = self.eval_owned(x, locals)?;
            let id = self.binding(thunk, x.span);
            values.push((label.clone(), rt_conv::owned_signal(id)));
        }
        let mut kids = Vec::with_capacity(children.len());
        self.children(children, locals, &mut kids)?;
        Ok(Value::Rt(element_words(ElementValue {
            kind: *kind,
            props: values,
            children: kids,
        })))
    }

    /// Makes a binding of the closure `thunk`: its value is the closure's, and it is recomputed when what it read changes.
    fn binding(&mut self, thunk: Owned, span: Span) -> NodeId {
        let sig = self.signals.clone();
        let owner = self.owner;
        let id = sig.binding(self, span, Some(value_eq()), move |_sig, cx| {
            cx.run_thunk_in(owner, &thunk, span)
        });
        self.made.push((id, None));
        id
    }

    /// Calls a closure or function value from outside a call of the program (a binding, a region of the UI), with the
    /// span of the call for the stack.
    pub(crate) fn call_closure(&mut self, f: &Value, args: Vec<Value>, span: Span) -> Result<Value, Panic> {
        let result = match f {
            Value::Closure(c) => self.invoke(c.func, args, c.subst.clone(), &c.env, Some(span)),
            Value::Function(id) => self.invoke(*id, args, Subst::new(), &[], Some(span)),
            other => unreachable!("sema checks that a closure is called, found {other:?}"),
        };
        result.map_err(into_panic)
    }

    /// Evaluates `ExprKind::Children`, called by `eval`: the children of a branch or item, as an array.
    fn eval_children(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Children(list) = &e.kind else {
            unreachable!("`eval_children` is called for its kind only")
        };
        let mut out = Vec::with_capacity(list.len());
        self.children(list, locals, &mut out)?;
        let info = rt::type_info(&Ty::Array(Box::new(Ty::Element)));
        Ok(Value::Rt(Owned::new(rt::build::array(info, out.into_iter().map(Owned::into_words).collect()), info)))
    }

    /// Evaluates `ExprKind::Signal`, called by `eval`: a tracked read of the signal in the slot.
    fn eval_signal(&mut self, slot: usize, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let id = signal_of(&locals[slot]);
        let sig = self.signals.clone();
        let owned = sig.read(self, id).map_err(|p| Flow::Panic(Box::new(p)))?;
        Ok(Value::Rt(owned))
    }

    /// Evaluates `ExprKind::NewState`, called by `eval`: a new cell holding the value.
    fn eval_new_state(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::NewState { value, name, schema, ty } = &e.kind else {
            unreachable!("`eval_new_state` is called for its kind only")
        };
        let owned = self.eval_owned(value, locals)?;
        let id = self.signals.clone().cell(owned);
        self.made.push((
            id,
            Some(Declared {
                name: name.clone(),
                derived: false,
                schema: schema.clone(),
                ty: ty.clone(),
            }),
        ));
        Ok(Value::Rt(rt_conv::owned_signal(id)))
    }

    /// Evaluates `ExprKind::NewDerived`, called by `eval`: a memo of the closure, computed now.
    fn eval_new_derived(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::NewDerived { thunk, name } = &e.kind else {
            unreachable!("`eval_new_derived` is called for its kind only")
        };
        let closure = self.eval_owned(thunk, locals)?;
        let span = e.span;
        let sig = self.signals.clone();
        let owner = self.owner;
        let id = sig.memo(self, span, Some(value_eq()), move |_sig, cx| {
            cx.run_thunk_in(owner, &closure, span)
        });
        self.made.push((
            id,
            Some(Declared {
                name: name.clone(),
                derived: true,
                schema: None,
                ty: None,
            }),
        ));
        Ok(Value::Rt(rt_conv::owned_signal(id)))
    }

    /// Evaluates the children of an element in order, appending the elements and regions they give to `out`. A region is
    /// a binding and the closures of its branches or items; the UI builds them (SPEC 10.2).
    fn children(&mut self, children: &[Child], locals: &mut Vec<Value>, out: &mut Vec<Owned>) -> Result<(), Flow> {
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
                    region_words(Region::Select {
                        select: select_id,
                        branches: closures,
                        span: select.span,
                    })
                }
                Child::Each {
                    items,
                    key,
                    body,
                    key_span,
                    in_place,
                } => {
                    let thunk = self.eval_owned(items, locals)?;
                    let items_id = self.binding(thunk, items.span);
                    let key = self.eval_owned(key, locals)?;
                    let body = self.eval_owned(body, locals)?;
                    region_words(Region::Each {
                        items: items_id,
                        key,
                        body,
                        key_span: *key_span,
                        span: items.span,
                        in_place: *in_place,
                    })
                }
            };
            out.push(value);
        }
        Ok(())
    }

    /// Evaluates `ExprKind::Str`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_str(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Str(parts) = &e.kind else {
            unreachable!("`eval_str` is called for its kind only")
        };
        let mut text = String::new();
        for part in parts {
            match part {
                StrPart::Text(t) => text.push_str(t),
                StrPart::Value(x) => match self.eval(x, locals)? {
                    Value::Rt(owned) => text.push_str(&value_ops::show(owned.info().ty(), owned.words())),
                    other => text.push_str(&self.show(&other)),
                },
            }
        }
        Ok(Value::Rt(Owned::new(vec![rt::str_new(&text)], rt::type_info(&Ty::Str))))
    }

    /// Evaluates `ExprKind::Global`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_global(&mut self, e: &Expr) -> Result<Value, Flow> {
        let ExprKind::Global(g) = &e.kind else {
            unreachable!("`eval_global` is called for its kind only")
        };
        if let Some(Native::Niri(op)) = self.program.source_of(*g) {
            return self.niri_source(op);
        }
        Ok(match &self.globals[*g] {
                // A generalised global (`let nothing = []`) is read at the type of this use (ADR 0036, G4).
                Some(Value::Rt(owned)) => {
                    let ty = closed_of(self.frame(), &e.ty);
                    Value::Rt(owned.clone().retype(&ty))
                }
                Some(v) => v.clone(),
                // Sema rejects direct uses of a later top-level `let`; a use through a function
                // called by an earlier initializer is not checked yet (see the M1 tracer notes).
                None => unreachable!("global {g} is read before its initializer ran"),
            })
    }

    /// Evaluates `ExprKind::Lambda`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_lambda(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Lambda { func, captures } = &e.kind else {
            unreachable!("`eval_lambda` is called for its kind only")
        };
        let env = captures.iter().map(|&slot| self.capture(&locals[slot])).collect();
        let instance = subst::instance(*func, &self.frame().subst);
        Ok(Value::Rt(rt_conv::function_value(self.info_of(&e.ty), *func as u64, u64::from(instance), env)))
    }

    /// The words of a captured local: a `Value::Rt` is shared, and any other value is converted at its own type.
    fn capture(&self, v: &Value) -> Owned {
        match v {
            Value::Rt(owned) => owned.clone(),
            other => {
                let ty = rt_conv::infer(other, self.program).unwrap_or_else(|err| panic!("internal error: {err}"));
                rt_conv::to_rt(other, &ty, self.program).unwrap_or_else(|err| panic!("internal error: {err}"))
            }
        }
    }

    /// The function value of the top-level function `func`, whose type in the expression is `ty`: its instance is the
    /// substitution the call would make (see `callee_subst_in`).
    fn function_value(&self, func: FnId, ty: &Ty) -> Owned {
        let subst = callee_subst_in(self.program, self.frame(), func, ty);
        let instance = subst::instance(func, &subst);
        rt_conv::function_value(self.info_of(ty), func as u64, u64::from(instance), Vec::new())
    }

    /// Evaluates `ExprKind::Tuple`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_tuple(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Tuple(items) = &e.kind else {
            unreachable!("`eval_tuple` is called for its kind only")
        };
        let mut parts = Vec::with_capacity(items.len());
        for x in items {
            parts.push(self.eval_owned(x, locals)?);
        }
        let info = self.info_of(&e.ty);
        let words = rt::build::tuple(info, parts.into_iter().map(Owned::into_words).collect());
        Ok(Value::Rt(Owned::new(words, info)))
    }

    /// Evaluates `ExprKind::Record`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_record(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Record(fields) = &e.kind else {
            unreachable!("`eval_record` is called for its kind only")
        };
        let mut parts: Vec<(&str, Owned)> = Vec::with_capacity(fields.len());
        for (label, x) in fields {
            parts.push((&**label, self.eval_owned(x, locals)?));
        }
        let info = self.info_of(&e.ty);
        let fields: Vec<(&str, Vec<u64>)> = parts.into_iter().map(|(l, v)| (l, v.into_words())).collect();
        Ok(Value::Rt(Owned::new(rt::build::record(info, fields), info)))
    }

    /// Evaluates `ExprKind::RecordUpdate`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506). The record is
    /// changed in place when it is not shared (`Owned::with_field`).
    fn eval_record_update(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::RecordUpdate { base, fields } = &e.kind else {
            unreachable!("`eval_record_update` is called for its kind only")
        };
        match self.eval(base, locals)? {
            Value::Rt(mut record) => {
                for (label, x) in fields {
                    let v = self.eval_owned(x, locals)?;
                    record = record.with_field(label, v);
                }
                Ok(Value::Rt(record))
            }
            Value::Record(old) => {
                let mut values: Vec<(Rc<str>, Value)> = old.to_vec();
                for (label, x) in fields {
                    let v = self.eval_value(x, locals)?;
                    let i = values
                        .iter()
                        .position(|(l, _)| **l == **label)
                        .expect("sema checks that the updated field exists");
                    values[i].1 = v;
                }
                Ok(Value::Record(Rc::new(values)))
            }
            _ => unreachable!("sema checks that a record update changes a record"),
        }
    }

    /// Evaluates `ExprKind::Field`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_field(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Field { base, label } = &e.kind else {
            unreachable!("`eval_field` is called for its kind only")
        };
        match self.eval(base, locals)? {
            Value::Rt(record) => Ok(Value::Rt(record.field(label))),
            Value::Record(fields) => match fields.iter().find(|(l, _)| **l == **label) {
                Some((_, v)) => Ok(v.clone()),
                None => unreachable!("sema checks that the field exists"),
            },
            _ => unreachable!("sema checks that a field is read from a record"),
        }
    }

    /// Evaluates `ExprKind::TupleItem`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_tuple_item(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::TupleItem { base, index } = &e.kind else {
            unreachable!("`eval_tuple_item` is called for its kind only")
        };
        match self.eval(base, locals)? {
            Value::Rt(tuple) => Ok(Value::Rt(tuple.item(*index))),
            Value::Tuple(items) => Ok(items[*index].clone()),
            _ => unreachable!("sema checks that a tuple pattern matches a tuple"),
        }
    }

    /// Evaluates `ExprKind::JsonDecode`, called by `eval` (ADR 0020): the text, decoded to the schema's type.
    fn eval_json_decode(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::JsonDecode { schema, arg } = &e.kind else {
            unreachable!("`eval_json_decode` is called for its kind only")
        };
        let Value::Str(text) = self.eval_value(arg, locals)? else {
            unreachable!("sema checks that json.decode takes a string")
        };
        Ok(Value::Rt(crate::json::decode(self.program, schema, &text)))
    }

    /// Evaluates `ExprKind::Native`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_native(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Native { native, args } = &e.kind else {
            unreachable!("`eval_native` is called for its kind only")
        };
        Ok({
                if let Some(native_fn) = kachel_rt::natives::native_fn(*native) {
                    let words = self.eval_args_owned(args, locals)?;
                    // The patterns are the expression types (their variables give the natives their type arguments, in
                    // the order of the natives' signatures); the concrete types they are solved against come from the frame.
                    let params: Vec<Ty> = args.iter().map(|a| a.ty.clone()).collect();
                    let arg_tys = self.concrete_args(args);
                    let ret = closed_of(self.frame(), &e.ty).into_owned();
                    let sig = Signature { params: &params, ret: &e.ty };
                    return self.native_words(native_fn, sig, words, &arg_tys, &ret, &e.span).map(Value::Rt);
                }
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, locals)?);
                }
                let values = self.legacy_args(values, args);
                match native {
                    Native::Float(_) | Native::Math(_) | Native::Str(_) | Native::Array(_) | Native::Map(_) | Native::Re(_) => {
                        unreachable!("kachel-rt runs {native:?}")
                    }
                    Native::Json(_) => unreachable!("kachel-rt runs json.encode; json.decode is lowered with its type"),
                    Native::Time(op) => self.time_op(*op, values, e.span)?,
                    Native::Proc(op) => self.proc_op(*op, values, e.span)?,
                    Native::Niri(op) => self.niri_native(*op, values, e.span)?,
                    Native::Shell(op) => self.shell_op(*op, values, e.span)?,
                }
            })
    }

    /// Evaluates `ExprKind::Call`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_call(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Call { callee, args } = &e.kind else {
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
                let f = self.eval(callee, locals)?;
                self.callee_of(f, &callee.ty)
            }
        };
        match target {
            Callee::Func { func, subst, env } => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, locals)?);
                }
                self.invoke(func, values, subst, &env, Some(e.span))
            }
            Callee::Builtin(b) if signature::runs_on_words(b) => {
                let words = self.eval_args_owned(args, locals)?;
                let arg_tys = self.concrete_args(args);
                let ret = closed_of(self.frame(), &e.ty).into_owned();
                self.builtin_words(b, words, &arg_tys, &ret, &e.span).map(Value::Rt)
            }
            Callee::Builtin(b) => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, locals)?);
                }
                let values = self.legacy_args(values, args);
                self.builtin(b, values, &e.span)
            }
        }
    }

    /// What the callee value `f` (of the expression type `ty`) names: a function value is read from its words (its
    /// instance gives the substitution and its captures the environment), and a legacy value as it is.
    fn callee_of(&self, f: Value, ty: &Ty) -> Callee {
        match f {
            Value::Rt(owned) => match rt_conv::named_of(&owned) {
                rt_conv::Named::Builtin(b) => Callee::Builtin(b),
                rt_conv::Named::Closure { func, subst, env } => Callee::Func {
                    func,
                    subst,
                    env: env.into_iter().map(Value::Rt).collect(),
                },
            },
            Value::Function(id) => Callee::Func {
                func: id,
                subst: callee_subst_in(self.program, self.frame(), id, ty),
                env: Vec::new(),
            },
            Value::Closure(c) => Callee::Func {
                func: c.func,
                subst: c.subst.clone(),
                env: c.env.clone(),
            },
            Value::Builtin(b) => Callee::Builtin(b),
            other => unreachable!("sema checks that callees are functions, found {other:?}"),
        }
    }

    /// Evaluates `ExprKind::Neg`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_neg(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Neg(x) = &e.kind else {
            unreachable!("`eval_neg` is called for its kind only")
        };
        let x = self.eval_owned(x, locals)?;
        let word = x.words()[0];
        Ok(Value::Rt(match scalar(x.info().ty()) {
            Ty::Int => word_of(Ty::Int, self.checked_neg(word as i64, e)? as u64),
            Ty::Duration => word_of(Ty::Duration, self.checked_neg(word as i64, e)? as u64),
            Ty::Float => word_of(Ty::Float, (-f64::from_bits(word)).to_bits()),
            Ty::Length => word_of(Ty::Length, (-f64::from_bits(word)).to_bits()),
            other => unreachable!("sema checks that a number is negated, found {other}"),
        }))
    }

    /// The negation of `n` at the span of `e`; `i64::MIN` overflows (E0501).
    fn checked_neg(&self, n: i64, e: &Expr) -> Result<i64, Flow> {
        n.checked_neg().ok_or_else(|| self.fail("E0501", "integer overflow", e.span))
    }

    /// Evaluates `ExprKind::Binary`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_binary(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Binary { op, lhs, rhs } = &e.kind else {
            unreachable!("`eval_binary` is called for its kind only")
        };
        let boolean = |b: bool| Ok(Value::Rt(word_of(Ty::Bool, u64::from(b))));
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
                Ok(Value::Rt(self.arith_rt(*op, &l, &r, &e.span)?))
            }
        }
    }

    /// Evaluates `ExprKind::While`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_while(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::While { cond, body } = &e.kind else {
            unreachable!("`eval_while` is called for its kind only")
        };
        Ok({
                while self.bool(cond, locals)? {
                    match self.eval(body, locals) {
                        Ok(_) | Err(Flow::Continue) => {}
                        Err(Flow::Break) => break,
                        Err(other) => return Err(other),
                    }
                }
                Value::Rt(rt_conv::owned_unit())
            })
    }

    /// Evaluates `ExprKind::If`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_if(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::If { cond, then, els } = &e.kind else {
            unreachable!("`eval_if` is called for its kind only")
        };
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
    fn eval_array(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Array(items) = &e.kind else {
            unreachable!("`eval_array` is called for its kind only")
        };
        let mut elems = Vec::with_capacity(items.len());
        for x in items {
            elems.push(self.eval_owned(x, locals)?.into_words());
        }
        let info = self.info_of(&e.ty);
        Ok(Value::Rt(Owned::new(rt::build::array(info, elems), info)))
    }

    /// Evaluates `ExprKind::Index`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_index(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Index { base, index } = &e.kind else {
            unreachable!("`eval_index` is called for its kind only")
        };
        let items = self.eval_owned(base, locals)?;
        let i = self.eval_owned(index, locals)?.words()[0] as i64;
        let len = items.array_len();
        match usize::try_from(i) {
            Ok(i) if i < len => Ok(Value::Rt(items.element(i))),
            _ => Err(self.fail("E0503", &format!("index {i} out of bounds for length {len}"), e.span)),
        }
    }

    /// Evaluates `ExprKind::For`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_for(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::For { pat, iter, body } = &e.kind else {
            unreachable!("`eval_for` is called for its kind only")
        };
        Ok({
                let source = self.eval_owned(iter, locals)?;
                for n in 0..count_of(&source) {
                    let item = item_at(&source, n);
                    if !self.matches(pat, Value::Rt(item), locals) {
                        unreachable!("sema checks that a for pattern is irrefutable")
                    }
                    match self.eval_value(body, locals) {
                        Ok(_) | Err(Flow::Continue) => {}
                        Err(Flow::Break) => break,
                        Err(other) => return Err(other),
                    }
                }
                Value::Rt(rt_conv::owned_unit())
            })
    }

    /// Evaluates `ExprKind::Variant`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_variant(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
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
        Ok(Value::Rt(Owned::new(rt::build::variant(info, *tag as u64, parts, &words), info)))
    }

    /// Evaluates `ExprKind::Try`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_try(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Try { operand, ok_tag } = &e.kind else {
            unreachable!("`eval_try` is called for its kind only")
        };
        let value = self.eval_owned(operand, locals)?;
        if value.tag() as usize == *ok_tag {
            let mut payload = value.payload();
            return Ok(Value::Rt(payload.swap_remove(0)));
        }
        // `None` or `Err`: the enclosing function returns the value itself (SPEC 7), at its own return type.
        Err(Flow::Return(Value::Rt(self.returned(value))))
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
    fn eval_assert(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Assert { cond, text } = &e.kind else {
            unreachable!("`eval_assert` is called for its kind only")
        };
        Ok({
                if !self.bool(cond, locals)? {
                    return Err(self.fail("E0504", &format!("assertion failed: {text}"), e.span.clone()));
                }
                Value::Rt(rt_conv::owned_unit())
            })
    }

    /// Evaluates `ExprKind::Match`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_match(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Match { scrutinee, arms } = &e.kind else {
            unreachable!("`eval_match` is called for its kind only")
        };
        Ok({
                let value = self.eval(scrutinee, locals)?;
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
    fn eval_block(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Block { stmts, tail } = &e.kind else {
            unreachable!("`eval_block` is called for its kind only")
        };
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
                        Stmt::WriteState {
                            slot,
                            value,
                            name,
                            span,
                        } => {
                            let owned = self.eval_owned(value, locals)?;
                            let id = signal_of(&locals[*slot]);
                            if let Err(forbidden) = signal::forbid_in_computation(&format!("state {name}"), *span) {
                                let at = forbidden.origin.start;
                                return Err(self.fail(
                                    "E0510",
                                    &format!(
                                        "state `{name}` is written in a binding or derived value, computed at {}:{}",
                                        at.line, at.col
                                    ),
                                    *span,
                                ));
                            }
                            self.signals.clone().write(id, owned);
                        }
                        Stmt::Assign { slot, value } => {
                            // `xs = append(xs, v)` takes the array out of its variable, so that it is
                            // not shared and grows in place.
                            if let Some(item) = self.append_to_self(*slot, value, locals)? {
                                let array = self.words_of(std::mem::replace(&mut locals[*slot], Value::Rt(rt_conv::owned_unit())), &value.ty);
                                locals[*slot] = Value::Rt(array.push(item));
                                continue;
                            }
                            let v = self.eval(value, locals)?;
                            locals[*slot] = v;
                        }
                        Stmt::Update {
                            slot,
                            root: root_ty,
                            path,
                            value,
                            span,
                        } => {
                            let v = self.eval_owned(value, locals)?;
                            let steps: Vec<Step<'_>> = path
                                .iter()
                                .map(|step| match step {
                                    PathStep::Field(label) => Step::Field(label),
                                    PathStep::Index(slot) => Step::Index(int_of(&locals[*slot])),
                                })
                                .collect();
                            let root = std::mem::replace(&mut locals[*slot], Value::Rt(rt_conv::owned_unit()));
                            let root = self.words_of(root, root_ty);
                            if let Err(out) = root.check_path(&steps) {
                                return Err(self.index_error(out, span));
                            }
                            locals[*slot] = Value::Rt(root.set_path(&steps, v));
                        }
                        Stmt::Break => return Err(Flow::Break),
                        Stmt::Continue => return Err(Flow::Continue),
                    }
                }
                match tail {
                    Some(t) => self.eval(t, locals)?,
                    None => Value::Rt(rt_conv::owned_unit()),
                }
            })
    }

    /// A built-in call. Sema has checked the arity and the argument type.
    /// `arg_tys` and `ret` are the concrete types of the call (used when the built-in runs on words).
    pub(crate) fn builtin(&mut self, b: Builtin, mut args: Vec<Value>, span: &Span) -> Result<Value, Flow> {
        // The built-ins that the backends run: `print`, `assert` and `panic` (the others run on words, `builtin_words`).
        let arg = args.pop().unwrap_or_else(|| unreachable!("sema checks the arity of built-ins"));
        Ok(match (b, arg) {
            (Builtin::Print, v) => {
                let text = self.show(&v);
                let _ = writeln!(self.out, "{text}");
                Value::Rt(rt_conv::owned_unit())
            }
            (Builtin::Assert, Value::Bool(true)) => Value::Rt(rt_conv::owned_unit()),
            // Called as a value, `assert` has no source text to name (a direct call names it, see `ExprKind::Assert`).
            (Builtin::Assert, Value::Bool(false)) => {
                return Err(self.fail("E0504", "assertion failed", span.clone()));
            }
            (Builtin::Panic, Value::Str(message)) => {
                return Err(self.fail("E0505", &message, span.clone()));
            }
            (b, v) => unreachable!("sema checks the argument of {}, found {v:?}", b.name()),
        })
    }

    /// A built-in that runs on words (`signature::runs_on_words`), called with its argument words `args` at `span`: the
    /// result is its words. `arg_tys` and `ret` are the concrete types of the call.
    fn builtin_words(&mut self, b: Builtin, args: Vec<Owned>, arg_tys: &[Ty], ret: &Ty, span: &Span) -> Result<Owned, Flow> {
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
            machine: unsafe { std::mem::transmute::<*mut Machine<'_>, *mut Machine<'static>>(self as *mut Machine<'_>) },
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
        // The result stays words (ADR 0036, "Interpreter (M3-08)", G4): a read of it at its type is a `legacy` read.
        Ok(Owned::new(out, ret_info))
    }

    /// The words of the argument expressions `args`, in order (the arguments of a native or a built-in on words).
    fn eval_args_owned(&mut self, args: &[Expr], locals: &mut Vec<Value>) -> Result<Vec<Owned>, Flow> {
        args.iter().map(|a| self.eval_owned(a, locals)).collect()
    }

    /// For `xs = append(xs, v)` on the variable `slot`: the value `v`, evaluated first, if the assignment has
    /// that form. The array is then taken out of the variable and grown in place.
    fn append_to_self(&mut self, slot: usize, value: &Expr, locals: &mut Vec<Value>) -> Result<Option<Owned>, Flow> {
        let ExprKind::Call { callee, args } = &value.kind else {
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
    /// The operations of `std/time` (ADR 0025), called by `eval_native`. `now` is a source: reading it is a tracked read of
    /// its cell. `after` is an action, which a binding may not run (E0510).
    fn time_op(&mut self, op: TimeOp, mut args: Vec<Value>, span: Span) -> Result<Value, Flow> {
        match op {
            TimeOp::Format => unreachable!("kachel-rt runs time.format"),
            TimeOp::Now => {
                let Value::Duration(interval) = args[0] else {
                    unreachable!("sema checks that now takes a Duration")
                };
                if interval <= 0 {
                    let message = format!("`time.now` needs a positive interval, found {}", self.show(&args[0]));
                    return Err(self.fail("E0511", &message, span));
                }
                let cell = self.source_cell(interval, span);
                self.read_source(cell)
            }
            TimeOp::After => {
                if let Some(flow) = self.action_in_computation("time.after", span) {
                    return Err(flow);
                }
                let Value::Duration(delay) = &args[0] else {
                    unreachable!("sema checks that after takes a Duration")
                };
                let delay = *delay;
                let callback = args.pop().expect("two arguments");
                let callback = self.owned(&callback);
                self.sched.borrow_mut().schedule(delay, Action::Once { callback, span });
                Ok(Value::Rt(rt_conv::owned_unit()))
            }
        }
    }

    /// The cell of the `time.now(interval)` source that the call at `span` names, which is opened now if it is not open
    /// yet. Its identity is the owner, the call site and the interval (SPEC 9.1). It holds the start of the current interval
    /// and its timer keeps it up to date.
    fn source_cell(&mut self, interval: i64, span: Span) -> NodeId {
        let args = [self.owned(&Value::Duration(interval))];
        if let Some(cell) = self.open_source(&args, span) {
            return cell;
        }
        let now = self.sched.borrow().now_ms();
        let start = now - now.rem_euclid(interval);
        let owned = self.owned(&Value::Time(start));
        let cell = self.signals.clone().cell(owned);
        let name = format!("source time.now({})", self.show(&Value::Duration(interval)));
        self.record_source(args.to_vec(), span, name, cell);
        let delay = start.saturating_add(interval).saturating_sub(now);
        self.sched.borrow_mut().schedule(delay, Action::Tick { cell, interval });
        cell
    }

    /// The cell of the open source that the call at `span` names with `args` (SPEC 9.1), if there is one: the identity is
    /// the owner, the call site and the arguments.
    fn open_source(&self, args: &[Owned], span: Span) -> Option<NodeId> {
        let site = (self.stack.last().expect("code runs inside a function").func, span);
        self.sources
            .iter()
            .find(|s| s.owner == self.owner && s.site == Some(site) && s.args.as_slice() == args)
            .map(|s| s.cell)
    }

    /// Records a source that was just opened by the call at `span`, owned by the current owner.
    fn record_source(&mut self, args: Vec<Owned>, span: Span, name: String, cell: NodeId) {
        let site = (self.stack.last().expect("code runs inside a function").func, span);
        let owner = self.owner;
        self.sources.push(Source {
            owner,
            site: Some(site),
            args,
            cell,
            name,
            niri: None,
        });
    }

    /// A tracked read of a source's cell: reading it makes the binding depend on the source (SPEC 9.2).
    fn read_source(&mut self, cell: NodeId) -> Result<Value, Flow> {
        let sig = self.signals.clone();
        let owned = sig.read(self, cell).map_err(|p| Flow::Panic(Box::new(p)))?;
        Ok(Value::Rt(owned))
    }

    /// The error of an action that is called in a binding or a `derived` value (E0510), if it is one.
    fn action_in_computation(&self, name: &str, span: Span) -> Option<Flow> {
        let forbidden = signal::forbid_in_computation(name, span).err()?;
        let at = forbidden.origin.start;
        let message = format!("`{name}` is called in a binding or derived value, computed at {}:{}", at.line, at.col);
        Some(self.fail("E0510", &message, span))
    }

    /// The value of a niri source now, from the service (ADR 0027).
    fn niri_value(&mut self, op: NiriOp) -> Owned {
        let program = self.program;
        self.sched.borrow_mut().niri_value(program, op)
    }

    /// A read of a niri source (ADR 0027): the cell of the source that the owner opened, which is opened now if it is not
    /// open yet. Its identity is the owner and the operation, and the service writes it when its state changes.
    fn niri_source(&mut self, op: NiriOp) -> Result<Value, Flow> {
        let cell = match self.sources.iter().find(|s| s.owner == self.owner && s.niri == Some(op)) {
            Some(source) => source.cell,
            None => {
                let owned = self.niri_value(op);
                let cell = self.signals.clone().cell(owned);
                let name = format!("source niri.{}", niri_source_name(op));
                self.sources.push(Source {
                    owner: self.owner,
                    site: None,
                    args: Vec::new(),
                    cell,
                    name,
                    niri: Some(op),
                });
                cell
            }
        };
        self.read_source(cell)
    }

    /// The actions of `kachel/niri` (ADR 0027), called by `eval_native`. A source operation is read as a source. An action
    /// is an error inside a binding (E0510); otherwise the service applies it, and the events it reports run on the loop.
    fn niri_native(&mut self, op: NiriOp, args: Vec<Value>, span: Span) -> Result<Value, Flow> {
        if op.is_source() {
            return self.niri_source(op);
        }
        let Value::Int(id) = args[0] else {
            unreachable!("sema checks that the id of a niri action is an int")
        };
        let name = match op {
            NiriOp::FocusWorkspace => "niri.focus_workspace",
            _ => "niri.focus_window",
        };
        if let Some(flow) = self.action_in_computation(name, span) {
            return Err(flow);
        }
        // A negative id names nothing: it is not sent, and the warning says so (W0005, ADR 0027).
        let Ok(id) = u64::try_from(id) else {
            eprintln!("warning[W0005]: niri: invalid id {id}; the action is not sent");
            return Ok(Value::Rt(rt_conv::owned_unit()));
        };
        let action = match op {
            NiriOp::FocusWorkspace => NiriAction::FocusWorkspace {
                reference: WorkspaceReferenceArg::Id(id),
            },
            _ => NiriAction::FocusWindow { id },
        };
        let events = self.sched.borrow_mut().niri_act(action);
        for event in events {
            self.sched.borrow_mut().schedule(0, Action::Niri(event));
        }
        Ok(Value::Rt(rt_conv::owned_unit()))
    }

    /// The actions of `kachel/shell` (ADR 0030), called by `eval_native`. Both are errors inside a binding (E0510).
    fn shell_op(&mut self, op: ShellOp, mut args: Vec<Value>, span: Span) -> Result<Value, Flow> {
        match op {
            ShellOp::Bar => {
                if let Some(flow) = self.action_in_computation("shell.bar", span) {
                    return Err(flow);
                }
                let Value::Element(root) = args.pop().expect("four arguments") else {
                    unreachable!("sema checks that the root of a bar is an element")
                };
                let Value::Length(height) = args.pop().expect("three arguments") else {
                    unreachable!("sema checks that the height of a bar is a length")
                };
                let Value::Int(tag) = args.pop().expect("two arguments") else {
                    unreachable!("sema checks that the anchor of a bar is an int, its tag")
                };
                let output = text(&args.pop().expect("one argument")).to_string();
                let anchor = Anchor::from_tag(tag as usize);
                let root = self.owned(&Value::Element(root));
                self.sched.borrow_mut().open_surface(&output, anchor, height, root);
                Ok(Value::Rt(rt_conv::owned_unit()))
            }
            ShellOp::EachOutput => {
                if let Some(flow) = self.action_in_computation("shell.each_output", span) {
                    return Err(flow);
                }
                let callback = args.pop().expect("one argument");
                let callback = self.owned(&callback);
                self.sched.borrow_mut().surfaces.watchers.push(Watcher {
                    callback,
                    span,
                    known: Vec::new(),
                });
                self.check_outputs();
                Ok(Value::Rt(rt_conv::owned_unit()))
            }
        }
    }

    /// Calls each `each_output` callback for the outputs it has not seen yet, as a handler, with the surfaces it opens in
    /// the group of that output. The surfaces of an output that is gone are closed and the output is forgotten, so that it
    /// is called again if it comes back. A callback that panics is reported and the others still run (ADR 0009, ADR 0030).
    pub(crate) fn check_outputs(&mut self) {
        let watchers = self.sched.borrow().surfaces.watchers.len();
        for index in 0..watchers {
            let names: Vec<String> = {
                let mut sched = self.sched.borrow_mut();
                sched.niri_start();
                sched.niri.output_names()
            };
            let gone: Vec<String> = {
                let sched = self.sched.borrow();
                sched.surfaces.watchers[index]
                    .known
                    .iter()
                    .filter(|name| !names.contains(name))
                    .cloned()
                    .collect()
            };
            for name in gone {
                let mut sched = self.sched.borrow_mut();
                sched.surfaces.watchers[index].known.retain(|known| *known != name);
                sched.close_group(&name);
            }
            for name in names {
                let (callback, span, fresh) = {
                    let sched = self.sched.borrow();
                    let watcher = &sched.surfaces.watchers[index];
                    (watcher.callback.clone(), watcher.span, !watcher.known.contains(&name))
                };
                if !fresh {
                    continue;
                }
                let Some(record) = self.sched.borrow().niri.output_record(&name) else {
                    continue;
                };
                let record = self.value_of(&record);
                // The name is known before the callback runs, so that a call that reenters the check does not call it again.
                self.sched.borrow_mut().surfaces.watchers[index].known.push(name.clone());
                let saved = self.sched.borrow_mut().surfaces.group.replace(name.clone());
                let callback = self.value_of(&callback);
                let result = self.call_closure(&callback, vec![record], span);
                self.sched.borrow_mut().surfaces.group = saved;
                if let Err(panic) = result {
                    self.sched.borrow_mut().panics.push(panic);
                }
            }
        }
    }

    /// The operations of `std/proc` (SPEC 9.3, ADR 0026), called by `eval_native`. `run_raw` and `lines_raw` are sources,
    /// identified like `time.now`; `spawn_raw` is an action, which starts a process each time it is called.
    fn proc_op(&mut self, op: ProcOp, mut args: Vec<Value>, span: Span) -> Result<Value, Flow> {
        match op {
            ProcOp::Spawn => {
                if let Some(flow) = self.action_in_computation("proc.spawn", span) {
                    return Err(flow);
                }
                let callback = args.pop().expect("five arguments");
                let callback = self.owned(&callback);
                let spec = process::spec(&self.spec_args(&args));
                self.sched.borrow_mut().open_proc(ProcKind::Spawn { callback, span }, spec);
                Ok(Value::Rt(rt_conv::owned_unit()))
            }
            ProcOp::Run => {
                let name = format!("source proc.run({})", self.show_nested(&args[0]));
                let owned_args = self.owned_args(&args);
                let cell = match self.open_source(&owned_args, span) {
                    Some(cell) => cell,
                    None => {
                        let pending = process::pending(self.program);
                        let cell = self.signals.clone().cell(pending);
                        self.record_source(owned_args, span, name, cell);
                        let spec = process::spec(&self.spec_args(&args));
                        self.sched.borrow_mut().open_proc(ProcKind::Run { cell }, spec);
                        cell
                    }
                };
                self.read_source(cell)
            }
            ProcOp::Lines => {
                let Value::Int(keep) = args[4] else {
                    unreachable!("sema checks that keep is an int")
                };
                let spec = process::spec(&self.spec_args(&args));
                if spec.argv.is_empty() {
                    let message = "`proc.lines` needs a command, but its argv is empty";
                    return Err(self.fail("E0512", message, span));
                }
                let owned_args = self.owned_args(&args);
                let cell = match self.open_source(&owned_args, span) {
                    Some(cell) => cell,
                    None => {
                        let owned = self.owned(&Value::Array(Rc::new(Vec::new())));
                        let cell = self.signals.clone().cell(owned);
                        let name = format!("source proc.lines({})", self.show_nested(&args[0]));
                        self.record_source(owned_args, span, name, cell);
                        let keep = usize::try_from(keep).unwrap_or(0);
                        let kind = ProcKind::Lines {
                            cell,
                            keep,
                            lines: std::collections::VecDeque::new(),
                            credits: process::Credits::new(process::LINE_CAPACITY),
                        };
                        self.sched.borrow_mut().open_proc(kind, spec);
                        cell
                    }
                };
                self.read_source(cell)
            }
        }
    }

    /// The leading four arguments of a `*_raw` call on the runtime layout (`process::arg_types`), for `process::spec`.
    fn spec_args(&self, args: &[Value]) -> Vec<kachel_rt::Owned> {
        process::arg_types()
            .iter()
            .zip(args)
            .map(|(ty, v)| crate::rt_conv::to_rt(v, ty, self.program).unwrap_or_else(|err| panic!("internal error: {err}")))
            .collect()
    }

    /// The text of a value as `show` gives it, from the runtime's `show` (ADR 0036).
    fn show(&self, v: &Value) -> String {
        self.show_text(v, false)
    }

    /// The text of a value inside a compound value (every string quoted), from the runtime's `show_nested`.
    fn show_nested(&self, v: &Value) -> String {
        self.show_text(v, true)
    }

    /// The text of a value as `show` (`nested` false) or `show_nested` gives it, from the runtime's `value_ops`.
    fn show_text(&self, v: &Value, nested: bool) -> String {
        let ty = rt_conv::infer(v, self.program).unwrap_or_else(unsupported);
        let owned = rt_conv::to_rt(v, &ty, self.program).unwrap_or_else(unsupported);
        if nested {
            value_ops::show_nested(&ty, owned.words())
        } else {
            value_ops::show(&ty, owned.words())
        }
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
unsafe extern "C" fn call_back(ctx: *mut RtCtx, closure: u64, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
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
    fn call_closure(&mut self, closure: u64, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> Result<(), Flow> {
        // SAFETY: the machine is the one that runs the native, and the native does not use it while the callback runs.
        let machine = unsafe { &mut *self.machine };
        let program = machine.program;
        // The function value is shared for the call (its references are given back when it ends).
        let fn_info = rt::type_info(&Ty::Fn(Vec::new(), Box::new(Ty::Unit)));
        let function = rt::share_words(&[closure], fn_info);
        let named = rt_conv::named_of(&function);
        let arity = match &named {
            rt_conv::Named::Builtin(b) => builtin_arity(*b),
            rt_conv::Named::Closure { func, .. } => program.functions[*func].params,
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
            rt_conv::Named::Builtin(b) if signature::runs_on_words(b) => {
                machine.builtin_words(b, owned_args, &param_tys, &ret_ty, &self.span)?
            }
            rt_conv::Named::Builtin(b) => {
                let values: Vec<Value> =
                    owned_args.into_iter().zip(&param_tys).map(|(o, t)| machine.legacy(Value::Rt(o), t)).collect();
                let value = machine.builtin(b, values, &self.span)?;
                rt_conv::to_rt(&value, &ret_ty, program).unwrap_or_else(unsupported)
            }
            rt_conv::Named::Closure { func, subst, env } => {
                let values: Vec<Value> = owned_args.into_iter().map(Value::Rt).collect();
                let env: Vec<Value> = env.into_iter().map(Value::Rt).collect();
                let value = machine.invoke(func, values, subst, &env, Some(self.span))?;
                rt_conv::to_rt(&value, &ret_ty, program).unwrap_or_else(unsupported)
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

/// A value the layout does not cover reaches a native or a built-in: an internal error, as the layout is total for the
/// values of programs that do not use elements or signals.
fn unsupported<T>(e: rt_conv::Unsupported) -> T {
    panic!("internal error: {e}")
}

/// A string argument of a native operation that the interpreter still runs (`shell.bar`). Sema has checked the type.
fn text(v: &Value) -> &str {
    match v {
        Value::Str(s) => s,
        other => unreachable!("sema checks that a string is passed, found {other:?}"),
    }
}

/// The name of a niri source in the scene (`source niri.NAME`).
fn niri_source_name(op: NiriOp) -> &'static str {
    match op {
        NiriOp::Outputs => "outputs",
        NiriOp::Workspaces => "workspaces",
        NiriOp::Windows => "windows",
        NiriOp::FocusedWindow => "focused_window",
        NiriOp::FocusWorkspace | NiriOp::FocusWindow => unreachable!("an action is not a source"),
    }
}

#[cfg(test)]
#[path = "interp_words_tests.rs"]
mod words_tests;
