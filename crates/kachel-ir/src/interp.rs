//! The tree-walking interpreter. Panics carry a stack: frame 0 is the function where the failing
//! operation is, each following frame is a caller at the call expression, ending with `main`.

use crate::event::{Action, ProcKind, Sched};
use crate::shell::{Anchor, Watcher};
use crate::signal::{self, EqFn, Host, NodeId, Signals};
use crate::{proc as process, time, BinOp, Builtin, Child, ElementKind, Expr, ExprKind, FnId, MatchPat, Native, PathStep, Program, Stmt, StrPart};
use indexmap::IndexMap;
use kachel_diag::Span;
use kachel_std::{ArrayOp, MapOp, MathOp, NiriOp, ProcOp, ShellOp, StrOp, TimeOp};
use niri_ipc::{Action as NiriAction, WorkspaceReferenceArg};
use serde::Serialize;
use std::cell::RefCell;
use std::cmp::Ordering;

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
    Regex(Rc<crate::re::Compiled>),
    /// An element description (SPEC 10.1): evaluating an element does not run component bodies.
    Element(Rc<ElementValue>),
    /// A signal of the runtime (SPEC 10.2): a `state` cell, a `derived` memo, a prop, or a binding of an element prop.
    /// A read of it gives the value it holds; a program never sees the id.
    Signal(NodeId),
    /// A control-flow region of an element description, built by the UI one branch or item at a time (SPEC 10.2).
    Region(Rc<Region>),
}

/// A control-flow region: the binding that says which branch or items are taken, and the closures that build them.
#[derive(Debug, Clone, PartialEq)]
pub enum Region {
    /// `if` or `match`: `select` is the binding of `(index, value)`; `branches[index]` gives the children of the branch.
    Select {
        select: NodeId,
        branches: Vec<Value>,
        span: Span,
    },
    /// `for`: `items` is the binding of the items; `key` and `body` are closures of one item.
    Each {
        items: NodeId,
        key: Value,
        body: Value,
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
fn value_eq() -> EqFn<Value> {
    Rc::new(|a: &Value, b: &Value| a == b)
}

/// An element description: what it builds, its props (by label) and its children, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementValue {
    pub kind: ElementKind,
    pub props: Vec<(Rc<str>, Value)>,
    pub children: Vec<Value>,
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

/// A step of an update with its index already read.
#[derive(Debug)]
enum Step {
    Field(Rc<str>),
    Index(i64),
}

pub(crate) struct Machine<'a> {
    pub(crate) program: &'a Program,
    out: &'a mut dyn Write,
    globals: Vec<Option<Value>>,
    /// The functions being run, innermost last.
    stack: Vec<FnId>,
    /// The signals of the program: cells, memos and bindings (SPEC 10.2).
    signals: Signals<Value, Panic>,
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
    args: Vec<Value>,
    cell: NodeId,
    name: String,
    niri: Option<NiriOp>,
}

impl<'a> Host<Value, Panic> for Machine<'a> {
    fn run_thunk(&mut self, thunk: &Value, span: Span) -> Result<Value, Panic> {
        self.call_closure(thunk, Vec::new(), span)
    }

    fn run_thunk_in(&mut self, owner: usize, thunk: &Value, span: Span) -> Result<Value, Panic> {
        let saved = std::mem::replace(&mut self.owner, owner);
        let result = self.call_closure(thunk, Vec::new(), span);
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
    pub fn call(&mut self, owner: usize, func: FnId, args: Vec<Value>) -> Result<Value, Panic> {
        let saved = std::mem::replace(&mut self.machine.owner, owner);
        let result = self.machine.call(func, args, None).map_err(into_panic);
        self.machine.owner = saved;
        result
    }

    /// Calls a closure value of the program (the thunk of a binding, or a branch or item of a region) with `args`, as a
    /// computation of `owner`. `span` is where the UI calls it, for the stack of a panic.
    pub fn call_closure(&mut self, owner: usize, f: &Value, args: Vec<Value>, span: Span) -> Result<Value, Panic> {
        let saved = std::mem::replace(&mut self.machine.owner, owner);
        let result = self.machine.call_closure(f, args, span);
        self.machine.owner = saved;
        result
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
    pub fn peek(&self, id: NodeId) -> Result<Value, Panic> {
        self.machine.signals.peek(id)
    }

    /// A new cell holding `value`, made by the UI (the prop of a component instance). It is logged like the cells of the
    /// program, so that the instance that owns it can release it.
    pub fn new_cell(&mut self, value: Value) -> NodeId {
        let id = self.machine.signals.cell(value);
        self.machine.made.push((id, None));
        id
    }

    /// Stores a value in a cell (a prop, or a `state` written by the UI). Its readers run at the next `flush`.
    pub fn write(&self, id: NodeId, value: Value) {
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
    pub fn items(&self, source: &Value) -> Vec<Value> {
        (0..count_of(source)).map(|n| item_at(source, n)).collect()
    }

    /// The text of a value as a string interpolation shows it: the key of an item, in a component path.
    pub fn show(&self, value: &Value) -> String {
        self.machine.show(value)
    }

    /// The panic of a `for` whose items share a key (E0508): at the key closure's span, from its function.
    pub fn duplicate_key(&self, key: &Value, span: Span) -> Panic {
        let function = match key {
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
fn count_of(source: &Value) -> u64 {
    // The length of a range can be 2^64 - 1 (`range(i64::MIN, i64::MAX)`), so it is counted in i128.
    match source {
        Value::Array(items) => items.len() as u64,
        Value::Range(a, b) => (i128::from(*b) - i128::from(*a)).clamp(0, i128::from(u64::MAX)) as u64,
        Value::Map(entries) => entries.len() as u64,
        other => unreachable!("sema checks that a for loop iterates, found {other:?}"),
    }
}

/// The item `n` (below `count_of(source)`) of a `for` loop over `source`.
fn item_at(source: &Value, n: u64) -> Value {
    match source {
        Value::Array(items) => items[n as usize].clone(),
        // `a + n` is below `b`, so it fits i64; wrapping gives it exactly for n above i64::MAX.
        Value::Range(a, _) => Value::Int(a.wrapping_add(n as i64)),
        Value::Map(entries) => {
            let (k, v) = entries.get_index(n as usize).expect("n is below the length");
            Value::Tuple(Rc::from(vec![k.0.clone(), v.clone()]))
        }
        _ => unreachable!("checked by count_of"),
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
        self.invoke(id, args, None, call_span)
    }

    /// Calls function `id`; `closure` is its environment when it is a lambda.
    pub(crate) fn invoke(
        &mut self,
        id: FnId,
        args: Vec<Value>,
        closure: Option<&Closure>,
        call_span: Option<Span>,
    ) -> Result<Value, Flow> {
        let program = self.program;
        if self.stack.len() >= MAX_DEPTH {
            return Err(self.overflow(call_span));
        }
        let function = &program.functions[id];
        let mut locals = args;
        locals.resize(function.slots, Value::Unit);
        if let Some(c) = closure {
            for (value, &slot) in c.env.iter().zip(&function.captures) {
                locals[slot] = value.clone();
            }
        }
        self.stack.push(id);
        let result = self.eval(&function.body, &mut locals);
        self.stack.pop();
        match result {
            Ok(v) | Err(Flow::Return(v)) => Ok(v),
            Err(Flow::Break | Flow::Continue) => unreachable!("sema keeps jumps inside a loop"),
            Err(Flow::Panic(mut panic)) => {
                if let (Some(&caller), Some(span)) = (self.stack.last(), call_span) {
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
        let caller = *self.stack.last().expect("a call beyond the depth limit has a caller");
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
        let id = *self.stack.last().expect("code runs inside a function");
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

    fn bool(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<bool, Flow> {
        match self.eval(e, locals)? {
            Value::Bool(b) => Ok(b),
            other => unreachable!("sema checks that a bool is expected, found {other:?}"),
        }
    }

    fn eval(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        match &e.kind {
            ExprKind::Int(n) => Ok(Value::Int(*n)),
            ExprKind::Float(x) => Ok(Value::Float(*x)),
            ExprKind::Length(x) => Ok(Value::Length(*x)),
            ExprKind::Duration(n) => Ok(Value::Duration(*n)),
            ExprKind::Color(rgba) => Ok(Value::Color(*rgba)),
            ExprKind::Str(..) => self.eval_str(e, locals),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Unit => Ok(Value::Unit),
            ExprKind::Local(slot) => Ok(locals[*slot].clone()),
            ExprKind::Global(..) => self.eval_global(e),
            ExprKind::Function(id) => Ok(Value::Function(*id)),
            ExprKind::Lambda { .. } => self.eval_lambda(e, locals),
            ExprKind::Builtin(b) => Ok(Value::Builtin(*b)),
            ExprKind::Tuple(..) => self.eval_tuple(e, locals),
            ExprKind::Record(..) => self.eval_record(e, locals),
            ExprKind::RecordUpdate { .. } => self.eval_record_update(e, locals),
            ExprKind::Field { .. } => self.eval_field(e, locals),
            ExprKind::TupleItem { .. } => self.eval_tuple_item(e, locals),
            ExprKind::Native { .. } => self.eval_native(e, locals),
            ExprKind::Call { .. } => self.eval_call(e, locals),
            ExprKind::Neg(..) => self.eval_neg(e, locals),
            ExprKind::Not(x) => Ok(Value::Bool(!self.bool(x, locals)?)),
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
            let thunk = self.eval(x, locals)?;
            let id = self.binding(&thunk, x.span);
            values.push((label.clone(), Value::Signal(id)));
        }
        let mut kids = Vec::with_capacity(children.len());
        self.children(children, locals, &mut kids)?;
        Ok(Value::Element(Rc::new(ElementValue {
            kind: *kind,
            props: values,
            children: kids,
        })))
    }

    /// Makes a binding of the closure `thunk`: its value is the closure's, and it is recomputed when what it read changes.
    fn binding(&mut self, thunk: &Value, span: Span) -> NodeId {
        let sig = self.signals.clone();
        let thunk = thunk.clone();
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
            Value::Closure(c) => self.invoke(c.func, args, Some(&**c), Some(span)),
            Value::Function(id) => self.invoke(*id, args, None, Some(span)),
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
        Ok(Value::Array(Rc::new(out)))
    }

    /// Evaluates `ExprKind::Signal`, called by `eval`: a tracked read of the signal in the slot.
    fn eval_signal(&mut self, slot: usize, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let Value::Signal(id) = locals[slot] else {
            unreachable!("a signal slot holds a signal")
        };
        let sig = self.signals.clone();
        sig.read(self, id).map_err(|p| Flow::Panic(Box::new(p)))
    }

    /// Evaluates `ExprKind::NewState`, called by `eval`: a new cell holding the value.
    fn eval_new_state(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::NewState { value, name, schema, ty } = &e.kind else {
            unreachable!("`eval_new_state` is called for its kind only")
        };
        let v = self.eval(value, locals)?;
        let id = self.signals.clone().cell(v);
        self.made.push((
            id,
            Some(Declared {
                name: name.clone(),
                derived: false,
                schema: schema.clone(),
                ty: ty.clone(),
            }),
        ));
        Ok(Value::Signal(id))
    }

    /// Evaluates `ExprKind::NewDerived`, called by `eval`: a memo of the closure, computed now.
    fn eval_new_derived(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::NewDerived { thunk, name } = &e.kind else {
            unreachable!("`eval_new_derived` is called for its kind only")
        };
        let closure = self.eval(thunk, locals)?;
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
        Ok(Value::Signal(id))
    }

    /// Evaluates the children of an element in order, appending the elements and regions they give to `out`. A region is
    /// a binding and the closures of its branches or items; the UI builds them (SPEC 10.2).
    fn children(&mut self, children: &[Child], locals: &mut Vec<Value>, out: &mut Vec<Value>) -> Result<(), Flow> {
        for child in children {
            let value = match child {
                Child::One(x) => self.eval(x, locals)?,
                Child::Select { select, branches } => {
                    let thunk = self.eval(select, locals)?;
                    let select_id = self.binding(&thunk, select.span);
                    let mut closures = Vec::with_capacity(branches.len());
                    for b in branches {
                        closures.push(self.eval(b, locals)?);
                    }
                    Value::Region(Rc::new(Region::Select {
                        select: select_id,
                        branches: closures,
                        span: select.span,
                    }))
                }
                Child::Each {
                    items,
                    key,
                    body,
                    key_span,
                    in_place,
                } => {
                    let thunk = self.eval(items, locals)?;
                    let items_id = self.binding(&thunk, items.span);
                    let key = self.eval(key, locals)?;
                    let body = self.eval(body, locals)?;
                    Value::Region(Rc::new(Region::Each {
                        items: items_id,
                        key,
                        body,
                        key_span: *key_span,
                        span: items.span,
                        in_place: *in_place,
                    }))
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
        Ok({
                let mut text = String::new();
                for part in parts {
                    match part {
                        StrPart::Text(t) => text.push_str(t),
                        StrPart::Value(x) => {
                            let v = self.eval(x, locals)?;
                            text.push_str(&self.show(&v));
                        }
                    }
                }
                Value::Str(text.into())
            })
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
        Ok({
                let env = captures.iter().map(|&slot| locals[slot].clone()).collect();
                Value::Closure(Rc::new(Closure {
                    func: *func,
                    env,
                }))
            })
    }

    /// Evaluates `ExprKind::Tuple`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_tuple(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Tuple(items) = &e.kind else {
            unreachable!("`eval_tuple` is called for its kind only")
        };
        Ok({
                let mut values = Vec::with_capacity(items.len());
                for x in items {
                    values.push(self.eval(x, locals)?);
                }
                Value::Tuple(Rc::from(values))
            })
    }

    /// Evaluates `ExprKind::Record`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_record(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Record(fields) = &e.kind else {
            unreachable!("`eval_record` is called for its kind only")
        };
        Ok({
                let mut values = Vec::with_capacity(fields.len());
                for (label, x) in fields {
                    values.push((label.clone(), self.eval(x, locals)?));
                }
                values.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Record(Rc::new(values))
            })
    }

    /// Evaluates `ExprKind::RecordUpdate`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_record_update(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::RecordUpdate { base, fields } = &e.kind else {
            unreachable!("`eval_record_update` is called for its kind only")
        };
        Ok({
                let Value::Record(old) = self.eval(base, locals)? else {
                    unreachable!("sema checks that a record update changes a record");
                };
                let mut values: Vec<(Rc<str>, Value)> = old.to_vec();
                for (label, x) in fields {
                    let v = self.eval(x, locals)?;
                    let i = values
                        .iter()
                        .position(|(l, _)| **l == **label)
                        .expect("sema checks that the updated field exists");
                    values[i].1 = v;
                }
                Value::Record(Rc::new(values))
            })
    }

    /// Evaluates `ExprKind::Field`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_field(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Field { base, label } = &e.kind else {
            unreachable!("`eval_field` is called for its kind only")
        };
        Ok({
                let Value::Record(fields) = self.eval(base, locals)? else {
                    unreachable!("sema checks that a field is read from a record");
                };
                match fields.iter().find(|(l, _)| **l == **label) {
                    Some((_, v)) => v.clone(),
                    None => unreachable!("sema checks that the field exists"),
                }
            })
    }

    /// Evaluates `ExprKind::TupleItem`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_tuple_item(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::TupleItem { base, index } = &e.kind else {
            unreachable!("`eval_tuple_item` is called for its kind only")
        };
        Ok({
                let Value::Tuple(items) = self.eval(base, locals)? else {
                    unreachable!("sema checks that a tuple pattern matches a tuple");
                };
                items[*index].clone()
            })
    }

    /// Evaluates `ExprKind::JsonDecode`, called by `eval` (ADR 0020): the text, decoded to the schema's type.
    fn eval_json_decode(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::JsonDecode { schema, arg } = &e.kind else {
            unreachable!("`eval_json_decode` is called for its kind only")
        };
        let Value::Str(text) = self.eval(arg, locals)? else {
            unreachable!("sema checks that json.decode takes a string")
        };
        Ok(crate::json::decode(self.program, schema, &text))
    }

    /// Evaluates `ExprKind::Native`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_native(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Native { native, args } = &e.kind else {
            unreachable!("`eval_native` is called for its kind only")
        };
        Ok({
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, locals)?);
                }
                match native {
                    Native::Float(f) => {
                        let floats: Vec<f64> = values
                            .iter()
                            .map(|v| match v {
                                Value::Float(x) => *x,
                                other => unreachable!("sema checks that {native:?} takes floats, found {other:?}"),
                            })
                            .collect();
                        Value::Float(f(&floats))
                    }
                    Native::Map(op) => self.map_op(*op, values),
                    Native::Json(op) => match op {
                        kachel_std::JsonOp::Encode => Value::Str(crate::json::encode(self.program, &values[0]).into()),
                        kachel_std::JsonOp::Decode => unreachable!("json.decode is lowered with the type its call expects"),
                    },
                    Native::Re(op) => crate::re::run(self.program, *op, values),
                    Native::Time(op) => self.time_op(*op, values, e.span)?,
                    Native::Proc(op) => self.proc_op(*op, values, e.span)?,
                    Native::Niri(op) => self.niri_native(*op, values, e.span)?,
                    Native::Shell(op) => self.shell_op(*op, values, e.span)?,
                    Native::Math(op) => math_op(*op, &values),
                    Native::Str(op) => self.str_op(*op, values, &e.span)?,
                    Native::Array(op) => self.array_op(*op, values, &e.span)?,
                }
            })
    }

    /// Evaluates `ExprKind::Call`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_call(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Call { callee, args } = &e.kind else {
            unreachable!("`eval_call` is called for its kind only")
        };
        Ok({
                let f = self.eval(callee, locals)?;
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, locals)?);
                }
                match f {
                    Value::Function(id) => return self.call(id, values, Some(e.span.clone())),
                    Value::Closure(c) => {
                        return self.invoke(c.func, values, Some(&*c), Some(e.span.clone()));
                    }
                    Value::Builtin(b) => self.builtin(b, values, &e.span)?,
                    other => unreachable!("sema checks that callees are functions, found {other:?}"),
                }
            })
    }

    /// Evaluates `ExprKind::Neg`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_neg(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Neg(x) = &e.kind else {
            unreachable!("`eval_neg` is called for its kind only")
        };
        Ok(match self.eval(x, locals)? {
                Value::Int(n) => match n.checked_neg() {
                    Some(v) => Value::Int(v),
                    None => return Err(self.fail("E0501", "integer overflow", e.span.clone())),
                },
                Value::Float(f) => Value::Float(-f),
                Value::Length(f) => Value::Length(-f),
                Value::Duration(n) => match n.checked_neg() {
                    Some(v) => Value::Duration(v),
                    None => return Err(self.fail("E0501", "integer overflow", e.span.clone())),
                },
                other => unreachable!("sema checks that a number is negated, found {other:?}"),
            })
    }

    /// Evaluates `ExprKind::Binary`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_binary(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Binary { op, lhs, rhs } = &e.kind else {
            unreachable!("`eval_binary` is called for its kind only")
        };
        Ok(match op {
                BinOp::And => Value::Bool(self.bool(lhs, locals)? && self.bool(rhs, locals)?),
                BinOp::Or => Value::Bool(self.bool(lhs, locals)? || self.bool(rhs, locals)?),
                BinOp::Eq | BinOp::Ne => {
                    // Structural equality: the derived `PartialEq` compares floats as IEEE 754 does (NaN is
                    // not equal to itself, -0.0 equals 0.0), inside tuples, records and enums too.
                    let l = self.eval(lhs, locals)?;
                    let r = self.eval(rhs, locals)?;
                    let same = l == r;
                    Value::Bool(if *op == BinOp::Eq { same } else { !same })
                }
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let l = self.eval(lhs, locals)?;
                    let r = self.eval(rhs, locals)?;
                    let o = order(&l, &r);
                    Value::Bool(match op {
                        BinOp::Lt => o.is_lt(),
                        BinOp::Le => o.is_le(),
                        BinOp::Gt => o.is_gt(),
                        _ => o.is_ge(),
                    })
                }
                _ => {
                    let l = self.eval(lhs, locals)?;
                    let r = self.eval(rhs, locals)?;
                    self.arith(*op, l, r, &e.span)?
                }
            })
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
                Value::Unit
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
        Ok({
                let mut values = Vec::with_capacity(items.len());
                for x in items {
                    values.push(self.eval(x, locals)?);
                }
                Value::Array(Rc::new(values))
            })
    }

    /// Evaluates `ExprKind::Index`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_index(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Index { base, index } = &e.kind else {
            unreachable!("`eval_index` is called for its kind only")
        };
        Ok({
                let items = self.eval(base, locals)?;
                let i = self.eval(index, locals)?;
                let Value::Array(items) = items else {
                    unreachable!("sema checks that only an array is indexed")
                };
                let Value::Int(i) = i else {
                    unreachable!("sema checks that an index is an int")
                };
                self.element(&items, i, &e.span)?.clone()
            })
    }

    /// Evaluates `ExprKind::For`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_for(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::For { pat, iter, body } = &e.kind else {
            unreachable!("`eval_for` is called for its kind only")
        };
        Ok({
                let source = self.eval(iter, locals)?;
                for n in 0..count_of(&source) {
                    let item = item_at(&source, n);
                    if !match_pattern(pat, &item, locals) {
                        unreachable!("sema checks that a for pattern is irrefutable")
                    }
                    match self.eval(body, locals) {
                        Ok(_) | Err(Flow::Continue) => {}
                        Err(Flow::Break) => break,
                        Err(other) => return Err(other),
                    }
                }
                Value::Unit
            })
    }

    /// Evaluates `ExprKind::Variant`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_variant(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Variant { enum_id, tag, args } = &e.kind else {
            unreachable!("`eval_variant` is called for its kind only")
        };
        Ok({
                let mut payload = Vec::with_capacity(args.len());
                for a in args {
                    payload.push(self.eval(a, locals)?);
                }
                Value::Variant {
                    enum_id: *enum_id,
                    tag: *tag,
                    payload: Rc::from(payload),
                }
            })
    }

    /// Evaluates `ExprKind::Try`, called by `eval`. Separate methods keep the frame of `eval` small: a debug build reserves
    /// the frame of every arm of `eval` for each call of the program, which limits the call depth (E0506).
    fn eval_try(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        let ExprKind::Try { operand, ok_tag } = &e.kind else {
            unreachable!("`eval_try` is called for its kind only")
        };
        Ok(match self.eval(operand, locals)? {
                Value::Variant { tag, payload, .. } if tag == *ok_tag => payload[0].clone(),
                // `None` or `Err`: the enclosing function returns the value itself (SPEC 7).
                other => return Err(Flow::Return(other)),
            })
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
                Value::Unit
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
                    if !match_pattern(&arm.pat, &value, locals) {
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
                            let v = self.eval(value, locals)?;
                            let Value::Signal(id) = locals[*slot] else {
                                unreachable!("a state slot holds a cell")
                            };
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
                            self.signals.clone().write(id, v);
                        }
                        Stmt::Assign { slot, value } => {
                            // `xs = append(xs, v)` takes the array out of its variable, so that it is
                            // not shared and grows in place.
                            if let Some(item) = self.append_to_self(*slot, value, locals)? {
                                let Value::Array(mut items) = std::mem::replace(&mut locals[*slot], Value::Unit)
                                else {
                                    unreachable!("sema checks that append takes an array")
                                };
                                Rc::make_mut(&mut items).push(item);
                                locals[*slot] = Value::Array(items);
                                continue;
                            }
                            let v = self.eval(value, locals)?;
                            locals[*slot] = v;
                        }
                        Stmt::Update {
                            slot,
                            path,
                            value,
                            span,
                        } => {
                            let v = self.eval(value, locals)?;
                            let steps = self.resolve_path(path, locals);
                            let root = std::mem::replace(&mut locals[*slot], Value::Unit);
                            let updated = self.update(root, &steps, v, span)?;
                            locals[*slot] = updated;
                        }
                        Stmt::Break => return Err(Flow::Break),
                        Stmt::Continue => return Err(Flow::Continue),
                    }
                }
                match tail {
                    Some(t) => self.eval(t, locals)?,
                    None => Value::Unit,
                }
            })
    }

    /// A built-in call. Sema has checked the arity and the argument type.
    fn builtin(&mut self, b: Builtin, mut args: Vec<Value>, span: &Span) -> Result<Value, Flow> {
        if let (Some(native), Some((params, ret))) = (kachel_rt::natives::builtin_fn(b), crate::natives::builtin_signature(b)) {
            let sig = crate::natives::Signature { params: &params, ret: &ret };
            return crate::natives::call(self, native, sig, args, span);
        }
        match b {
            Builtin::Append => {
                let item = args.pop().expect("two arguments");
                let Some(Value::Array(mut items)) = args.pop() else {
                    unreachable!("sema checks that append takes an array")
                };
                Rc::make_mut(&mut items).push(item);
                return Ok(Value::Array(items));
            }
            Builtin::Range => {
                let (Some(Value::Int(end)), Some(Value::Int(start))) = (args.pop(), args.pop()) else {
                    unreachable!("sema checks that range takes two ints")
                };
                return Ok(Value::Range(start, end));
            }
            Builtin::Min | Builtin::Max => {
                let second = args.pop().expect("two arguments");
                let first = args.pop().expect("two arguments");
                // On equal values the first argument is kept.
                let take_second = match b {
                    Builtin::Min => order(&second, &first).is_lt(),
                    _ => order(&first, &second).is_lt(),
                };
                return Ok(if take_second { second } else { first });
            }
            Builtin::Sort => {
                let Some(Value::Array(mut items)) = args.pop() else {
                    unreachable!("sema checks that sort takes an array")
                };
                // The sort is stable (`sort_by` keeps equal elements in order).
                Rc::make_mut(&mut items).sort_by(order);
                return Ok(Value::Array(items));
            }
            _ => {}
        }
        let arg = args.pop().unwrap_or_else(|| unreachable!("sema checks the arity of built-ins"));
        Ok(match (b, arg) {
            (Builtin::Print, v) => {
                let text = self.show(&v);
                let _ = writeln!(self.out, "{text}");
                Value::Unit
            }
            (Builtin::Show, v) => Value::Str(self.show(&v).into()),
            (Builtin::Assert, Value::Bool(true)) => Value::Unit,
            // Called as a value, `assert` has no source text to name (a direct call names it, see `ExprKind::Assert`).
            (Builtin::Assert, Value::Bool(false)) => {
                return Err(self.fail("E0504", "assertion failed", span.clone()));
            }
            (Builtin::Panic, Value::Str(message)) => {
                return Err(self.fail("E0505", &message, span.clone()));
            }
            (Builtin::Float, Value::Int(n)) => Value::Float(n as f64),
            (Builtin::Float, Value::Length(x)) => Value::Float(x),
            (Builtin::Float, Value::Duration(n)) => Value::Float(n as f64),
            (Builtin::Px, Value::Float(x)) => Value::Length(x),
            (Builtin::Ms, Value::Int(n)) => Value::Duration(n),
            (Builtin::Int, Value::Float(x)) => {
                if x.is_nan() {
                    return Err(self.fail("E0507", "cannot convert NaN to int", span.clone()));
                }
                // The bounds are the powers of two that i64 cannot reach: values in [-2^63, 2^63) fit.
                if !(-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&x) {
                    return Err(self.fail("E0507", "float out of int range", span.clone()));
                }
                Value::Int(x as i64)
            }
            (b, v) => unreachable!("sema checks the argument of {}, found {v:?}", b.name()),
        })
    }

    /// The element `i` of an array. An index below zero or at the length or more panics (E0503).
    fn element<'v>(&self, items: &'v [Value], i: i64, span: &Span) -> Result<&'v Value, Flow> {
        let len = items.len();
        match usize::try_from(i).ok().and_then(|i| items.get(i)) {
            Some(v) => Ok(v),
            None => Err(self.fail("E0503", &format!("index {i} out of bounds for length {len}"), span.clone())),
        }
    }

    /// For `xs = append(xs, v)` on the variable `slot`: the value `v`, evaluated first, if the assignment has
    /// that form. The array is then taken out of the variable and grown in place.
    fn append_to_self(&mut self, slot: usize, value: &Expr, locals: &mut Vec<Value>) -> Result<Option<Value>, Flow> {
        let ExprKind::Call { callee, args } = &value.kind else {
            return Ok(None);
        };
        let is_append = matches!(callee.kind, ExprKind::Builtin(Builtin::Append));
        let is_self = matches!(args.first().map(|a| &a.kind), Some(ExprKind::Local(s)) if *s == slot);
        if !(is_append && is_self) {
            return Ok(None);
        }
        Ok(Some(self.eval(&args[1], locals)?))
    }

    /// The indexes of a path, read from their slots, as the steps of an update.
    fn resolve_path(&self, path: &[PathStep], locals: &[Value]) -> Vec<Step> {
        path.iter()
            .map(|step| match step {
                PathStep::Field(label) => Step::Field(label.clone()),
                PathStep::Index(slot) => match locals[*slot] {
                    Value::Int(i) => Step::Index(i),
                    ref other => unreachable!("sema checks that an index is an int, found {other:?}"),
                },
            })
            .collect()
    }

    /// `current` with the part that `steps` names replaced by `value`. Each container is taken apart, so an
    /// unshared array or record is changed in place.
    fn update(&mut self, current: Value, steps: &[Step], value: Value, span: &Span) -> Result<Value, Flow> {
        let Some((step, rest)) = steps.split_first() else {
            return Ok(value);
        };
        match (step, current) {
            (Step::Field(label), Value::Record(mut fields)) => {
                let fields_mut = Rc::make_mut(&mut fields);
                let i = fields_mut
                    .iter()
                    .position(|(l, _)| **l == **label)
                    .expect("sema checks that the field exists");
                let old = std::mem::replace(&mut fields_mut[i].1, Value::Unit);
                fields_mut[i].1 = self.update(old, rest, value, span)?;
                Ok(Value::Record(fields))
            }
            (Step::Index(i), Value::Array(mut items)) => {
                let index = i.to_owned();
                self.element(&items, index, span)?;
                let items_mut = Rc::make_mut(&mut items);
                let at = index as usize;
                let old = std::mem::replace(&mut items_mut[at], Value::Unit);
                items_mut[at] = self.update(old, rest, value, span)?;
                Ok(Value::Array(items))
            }
            (step, other) => unreachable!("sema checks that {step:?} is taken from {other:?}"),
        }
    }
    /// An arithmetic operator or `..`. Sema has checked the operand types, so the values are of one kind:
    /// two ints, two floats, or two strings (for `..`). Comparisons are `order`, equality is `PartialEq`.
    fn arith(&self, op: BinOp, lv: Value, rv: Value, span: &Span) -> Result<Value, Flow> {
        match (&lv, &rv) {
            (Value::Float(l), Value::Float(r)) => {
                let (l, r) = (*l, *r);
                return Ok(Value::Float(match op {
                    BinOp::Add => l + r,
                    BinOp::Sub => l - r,
                    BinOp::Mul => l * r,
                    BinOp::Div => l / r,
                    BinOp::Rem => l % r,
                    _ => unreachable!("sema rejects this operator on float"),
                }));
            }
            // A `Length` computes like a float (ADR 0019).
            (Value::Length(l), Value::Length(r)) => {
                let (l, r) = (*l, *r);
                return Ok(Value::Length(match op {
                    BinOp::Add => l + r,
                    BinOp::Sub => l - r,
                    BinOp::Mul => l * r,
                    BinOp::Div => l / r,
                    BinOp::Rem => l % r,
                    _ => unreachable!("sema rejects this operator on Length"),
                }));
            }
            // A `Duration` computes like an int, in milliseconds (ADR 0019).
            (Value::Duration(l), Value::Duration(r)) => {
                let (l, r) = (Value::Int(*l), Value::Int(*r));
                return match self.arith(op, l, r, span)? {
                    Value::Int(n) => Ok(Value::Duration(n)),
                    other => unreachable!("int arithmetic gives an int, found {other:?}"),
                };
            }
            (Value::Str(l), Value::Str(r)) => {
                return match op {
                    BinOp::Concat => Ok(Value::Str(format!("{l}{r}").into())),
                    _ => unreachable!("sema rejects this operator on string"),
                };
            }
            _ => {}
        }
        let (Value::Int(l), Value::Int(r)) = (lv, rv) else {
            unreachable!("sema checks the operand types of {op:?}")
        };
        let checked = |v: Option<i64>| match v {
            Some(n) => Ok(Value::Int(n)),
            None => Err(self.fail("E0501", "integer overflow", span.clone())),
        };
        match op {
            BinOp::Add => checked(l.checked_add(r)),
            BinOp::Sub => checked(l.checked_sub(r)),
            BinOp::Mul => checked(l.checked_mul(r)),
            BinOp::Div => {
                if r == 0 {
                    return Err(self.fail("E0502", "division by zero", span.clone()));
                }
                checked(l.checked_div(r))
            }
            BinOp::Rem => {
                if r == 0 {
                    return Err(self.fail("E0502", "division by zero", span.clone()));
                }
                // `i64::MIN % -1` is mathematically 0; `checked_rem` reports it as an overflow.
                Ok(Value::Int(l.checked_rem(r).unwrap_or(0)))
            }
            _ => unreachable!("sema checks the operator {op:?} on int"),
        }
    }

    /// The text of a value for `print` and interpolation: a string is written as it is.
    /// The operations of `std/time` (ADR 0025), called by `eval_native`. `now` is a source: reading it is a tracked read of
    /// its cell. `after` is an action, which a binding may not run (E0510).
    fn time_op(&mut self, op: TimeOp, mut args: Vec<Value>, span: Span) -> Result<Value, Flow> {
        match op {
            TimeOp::Format => {
                let (Value::Time(ms), Value::Str(fmt)) = (&args[0], &args[1]) else {
                    unreachable!("sema checks that format takes a Time and a string")
                };
                let zone = self.sched.borrow().zone();
                Ok(Value::Str(time::format(*ms, fmt, zone).into()))
            }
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
                self.sched.borrow_mut().schedule(delay, Action::Once { callback, span });
                Ok(Value::Unit)
            }
        }
    }

    /// The cell of the `time.now(interval)` source that the call at `span` names, which is opened now if it is not open
    /// yet. Its identity is the owner, the call site and the interval (SPEC 9.1). It holds the start of the current interval
    /// and its timer keeps it up to date.
    fn source_cell(&mut self, interval: i64, span: Span) -> NodeId {
        let args = [Value::Duration(interval)];
        if let Some(cell) = self.open_source(&args, span) {
            return cell;
        }
        let now = self.sched.borrow().now_ms();
        let start = now - now.rem_euclid(interval);
        let cell = self.signals.clone().cell(Value::Time(start));
        let name = format!("source time.now({})", self.show(&Value::Duration(interval)));
        self.record_source(args.to_vec(), span, name, cell);
        let delay = start.saturating_add(interval).saturating_sub(now);
        self.sched.borrow_mut().schedule(delay, Action::Tick { cell, interval });
        cell
    }

    /// The cell of the open source that the call at `span` names with `args` (SPEC 9.1), if there is one: the identity is
    /// the owner, the call site and the arguments.
    fn open_source(&self, args: &[Value], span: Span) -> Option<NodeId> {
        let site = (*self.stack.last().expect("code runs inside a function"), span);
        self.sources
            .iter()
            .find(|s| s.owner == self.owner && s.site == Some(site) && s.args.as_slice() == args)
            .map(|s| s.cell)
    }

    /// Records a source that was just opened by the call at `span`, owned by the current owner.
    fn record_source(&mut self, args: Vec<Value>, span: Span, name: String, cell: NodeId) {
        let site = (*self.stack.last().expect("code runs inside a function"), span);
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
        sig.read(self, cell).map_err(|p| Flow::Panic(Box::new(p)))
    }

    /// The error of an action that is called in a binding or a `derived` value (E0510), if it is one.
    fn action_in_computation(&self, name: &str, span: Span) -> Option<Flow> {
        let forbidden = signal::forbid_in_computation(name, span).err()?;
        let at = forbidden.origin.start;
        let message = format!("`{name}` is called in a binding or derived value, computed at {}:{}", at.line, at.col);
        Some(self.fail("E0510", &message, span))
    }

    /// The value of a niri source now, from the service (ADR 0027).
    fn niri_value(&mut self, op: NiriOp) -> Value {
        let program = self.program;
        self.sched.borrow_mut().niri_value(program, op)
    }

    /// A read of a niri source (ADR 0027): the cell of the source that the owner opened, which is opened now if it is not
    /// open yet. Its identity is the owner and the operation, and the service writes it when its state changes.
    fn niri_source(&mut self, op: NiriOp) -> Result<Value, Flow> {
        let cell = match self.sources.iter().find(|s| s.owner == self.owner && s.niri == Some(op)) {
            Some(source) => source.cell,
            None => {
                let value = self.niri_value(op);
                let cell = self.signals.clone().cell(value);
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
            return Ok(Value::Unit);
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
        Ok(Value::Unit)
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
                self.sched.borrow_mut().open_surface(&output, anchor, height, root);
                Ok(Value::Unit)
            }
            ShellOp::EachOutput => {
                if let Some(flow) = self.action_in_computation("shell.each_output", span) {
                    return Err(flow);
                }
                let callback = args.pop().expect("one argument");
                self.sched.borrow_mut().surfaces.watchers.push(Watcher {
                    callback,
                    span,
                    known: Vec::new(),
                });
                self.check_outputs();
                Ok(Value::Unit)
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
                // The name is known before the callback runs, so that a call that reenters the check does not call it again.
                self.sched.borrow_mut().surfaces.watchers[index].known.push(name.clone());
                let saved = self.sched.borrow_mut().surfaces.group.replace(name.clone());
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
                let spec = process::spec(&args);
                self.sched.borrow_mut().open_proc(ProcKind::Spawn { callback, span }, spec);
                Ok(Value::Unit)
            }
            ProcOp::Run => {
                let name = format!("source proc.run({})", self.show_nested(&args[0]));
                let cell = match self.open_source(&args, span) {
                    Some(cell) => cell,
                    None => {
                        let cell = self.signals.clone().cell(process::pending(self.program));
                        self.record_source(args.clone(), span, name, cell);
                        let spec = process::spec(&args);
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
                let spec = process::spec(&args);
                if spec.argv.is_empty() {
                    let message = "`proc.lines` needs a command, but its argv is empty";
                    return Err(self.fail("E0512", message, span));
                }
                let cell = match self.open_source(&args, span) {
                    Some(cell) => cell,
                    None => {
                        let cell = self.signals.clone().cell(Value::Array(Rc::new(Vec::new())));
                        let name = format!("source proc.lines({})", self.show_nested(&args[0]));
                        self.record_source(args.clone(), span, name, cell);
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

    fn show(&self, v: &Value) -> String {
        match v {
            Value::Str(s) => s.to_string(),
            other => self.show_nested(other),
        }
    }

    /// The text of a value inside a tuple, record or variant (SPEC 7 and `docs/LANGUAGE.md`): a string is
    /// quoted with `\n`, `\t`, `\\` and `\"` escaped; a record shows its fields in label order.
    fn show_nested(&self, v: &Value) -> String {
        match v {
            Value::Signal(_) | Value::Region(_) => "<signal>".to_string(),
            Value::Element(element) => match element.kind {
                ElementKind::Text => "<Element Text>".to_string(),
                ElementKind::Row => "<Element Row>".to_string(),
                ElementKind::Column => "<Element Column>".to_string(),
                ElementKind::Box => "<Element Box>".to_string(),
                ElementKind::Button => "<Element Button>".to_string(),
                ElementKind::Component(function) => {
                    let name = self.program.components.iter().find(|c| c.function == function);
                    format!("<Element {}>", name.map_or("?", |c| c.name.as_str()))
                }
            },
            Value::Int(n) => n.to_string(),
            Value::Float(x) => format!("{x:?}"),
            // Like a float, without the `.0` of a whole number of pixels.
            Value::Length(x) => format!("{}px", format!("{x:?}").trim_end_matches(".0")),
            // Whole seconds are shown in `s`, everything else in `ms`; zero is `0ms`.
            Value::Duration(n) if *n != 0 && n % 1000 == 0 => format!("{}s", n / 1000),
            Value::Duration(n) => format!("{n}ms"),
            Value::Time(n) => time::show(*n),
            Value::Color([r, g, b, a]) if *a == 0xff => format!("#{r:02x}{g:02x}{b:02x}"),
            Value::Color([r, g, b, a]) => format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
            Value::Str(s) => quote(s),
            Value::Bool(b) => b.to_string(),
            Value::Unit => "()".to_string(),
            Value::Function(_) | Value::Closure(_) | Value::Builtin(_) => "<fn>".to_string(),
            Value::Tuple(items) => {
                let parts: Vec<String> = items.iter().map(|x| self.show_nested(x)).collect();
                format!("({})", parts.join(", "))
            }
            Value::Variant { enum_id, tag, payload } => {
                let name = &self.program.enums[*enum_id].variants[*tag].0;
                if payload.is_empty() {
                    return name.clone();
                }
                let parts: Vec<String> = payload.iter().map(|x| self.show_nested(x)).collect();
                format!("{name}({})", parts.join(", "))
            }
            Value::Record(fields) => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(label, x)| format!("{label} = {}", self.show_nested(x)))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            Value::Array(items) => {
                let parts: Vec<String> = items.iter().map(|x| self.show_nested(x)).collect();
                format!("[{}]", parts.join(", "))
            }
            Value::Range(a, b) => format!("range({a}, {b})"),
            Value::Regex(re) => format!("re({})", quote(&re.pattern)),
            Value::Map(entries) => {
                if entries.is_empty() {
                    return "map{}".to_string();
                }
                let parts: Vec<String> = entries
                    .iter()
                    .map(|(k, v)| format!("{}: {}", self.show_nested(&k.0), self.show_nested(v)))
                    .collect();
                format!("map{{{}}}", parts.join(", "))
            }
        }
    }

    /// An operation of `std/str` (M1 ticket #13). Indexes count scalar values. Only `slice` can fail (E0503).
    fn str_op(&self, op: StrOp, args: Vec<Value>, span: &Span) -> Result<Value, Flow> {
        Ok(match op {
            StrOp::Len => Value::Int(text(&args[0]).chars().count() as i64),
            StrOp::Contains => Value::Bool(text(&args[0]).contains(text(&args[1]))),
            StrOp::StartsWith => Value::Bool(text(&args[0]).starts_with(text(&args[1]))),
            StrOp::EndsWith => Value::Bool(text(&args[0]).ends_with(text(&args[1]))),
            StrOp::FindAt => Value::Int(match text(&args[0]).find(text(&args[1])) {
                Some(offset) => text(&args[0])[..offset].chars().count() as i64,
                None => -1,
            }),
            StrOp::Slice => {
                let s = text(&args[0]);
                let (start, end) = (int_arg(&args[1]), int_arg(&args[2]));
                let len = s.chars().count();
                if !in_slice_range(start, end, len) {
                    let message = format!("slice {start}..{end} out of bounds for length {len}");
                    return Err(self.fail("E0503", &message, span.clone()));
                }
                string_value(&s[byte_offset(s, start as usize)..byte_offset(s, end as usize)])
            }
            StrOp::Split => {
                let (s, sep) = (text(&args[0]), text(&args[1]));
                if sep.is_empty() {
                    string_array(s.chars().map(String::from))
                } else {
                    string_array(s.split(sep).map(String::from))
                }
            }
            StrOp::Lines => string_array(text(&args[0]).lines().map(String::from)),
            StrOp::Join => {
                let parts: Vec<String> = texts(&args[0]).iter().map(|p| p.to_string()).collect();
                string_value(&parts.join(text(&args[1])))
            }
            StrOp::Trim => string_value(text(&args[0]).trim()),
            StrOp::TrimStart => string_value(text(&args[0]).trim_start()),
            StrOp::TrimEnd => string_value(text(&args[0]).trim_end()),
            StrOp::Upper => string_value(&text(&args[0]).to_uppercase()),
            StrOp::Lower => string_value(&text(&args[0]).to_lowercase()),
            StrOp::Replace => string_value(&text(&args[0]).replace(text(&args[1]), text(&args[2]))),
            StrOp::Repeat => {
                let n = int_arg(&args[1]).max(0) as usize;
                let s = text(&args[0]);
                // The result must be a valid allocation: its byte length must not overflow or exceed isize::MAX.
                match s.len().checked_mul(n) {
                    Some(len) if len <= isize::MAX as usize => string_value(&s.repeat(n)),
                    _ => return Err(self.fail("E0501", "str.repeat: result too large", span.clone())),
                }
            }
            StrOp::Chars => string_array(text(&args[0]).chars().map(String::from)),
            StrOp::ParseInt => parsed(text(&args[0]).parse::<i64>().ok().map(Value::Int), Value::Int(0)),
            StrOp::ParseFloat => parsed(text(&args[0]).parse::<f64>().ok().map(Value::Float), Value::Float(0.0)),
        })
    }

    /// An operation of `std/array` that calls for host code (M1 ticket #13). Only `slice` can fail (E0503).
    fn array_op(&mut self, op: ArrayOp, args: Vec<Value>, span: &Span) -> Result<Value, Flow> {
        let Value::Array(items) = &args[0] else {
            unreachable!("sema checks that an array is passed")
        };
        match op {
            ArrayOp::Slice => {
                let (start, end) = (int_arg(&args[1]), int_arg(&args[2]));
                let len = items.len();
                if !in_slice_range(start, end, len) {
                    let message = format!("slice {start}..{end} out of bounds for length {len}");
                    return Err(self.fail("E0503", &message, span.clone()));
                }
                Ok(Value::Array(Rc::new(items[start as usize..end as usize].to_vec())))
            }
            ArrayOp::SortBy => {
                let sorted = self.merge_sort(items.to_vec(), &args[1], span)?;
                Ok(Value::Array(Rc::new(sorted)))
            }
        }
    }

    /// A stable bottom-up merge sort ordered by the Kachel function `less` (a strict less-than). A panic in `less`
    /// stops the sort.
    fn merge_sort(&mut self, mut src: Vec<Value>, less: &Value, span: &Span) -> Result<Vec<Value>, Flow> {
        let n = src.len();
        let mut width = 1;
        while width < n {
            let mut dst = Vec::with_capacity(n);
            let mut lo = 0;
            while lo < n {
                let mid = (lo + width).min(n);
                let hi = (lo + 2 * width).min(n);
                let (mut a, mut b) = (lo, mid);
                while a < mid && b < hi {
                    // The right element goes first only when it is strictly less: equal elements keep their order.
                    if self.less_than(less, &src[b], &src[a], span)? {
                        dst.push(src[b].clone());
                        b += 1;
                    } else {
                        dst.push(src[a].clone());
                        a += 1;
                    }
                }
                dst.extend_from_slice(&src[a..mid]);
                dst.extend_from_slice(&src[b..hi]);
                lo = hi;
            }
            src = dst;
            width *= 2;
        }
        Ok(src)
    }

    /// Calls the Kachel function `less` on two elements and returns its boolean result.
    fn less_than(&mut self, less: &Value, a: &Value, b: &Value, span: &Span) -> Result<bool, Flow> {
        let args = vec![a.clone(), b.clone()];
        let result = match less {
            Value::Function(id) => self.invoke(*id, args, None, Some(span.clone()))?,
            Value::Closure(c) => self.invoke(c.func, args, Some(&**c), Some(span.clone()))?,
            other => unreachable!("sema checks that a function is passed, found {other:?}"),
        };
        match result {
            Value::Bool(b) => Ok(b),
            other => unreachable!("sema checks that the comparison returns a bool, found {other:?}"),
        }
    }

    /// An operation on a map (SPEC 9, `std/map`). Keys have `hash` (sema), so they are structural values.
    fn map_op(&self, op: MapOp, mut args: Vec<Value>) -> Value {
        match op {
            MapOp::New => Value::Map(Rc::new(IndexMap::new())),
            MapOp::From => {
                let Some(Value::Array(pairs)) = args.pop() else {
                    unreachable!("sema checks that from takes an array of pairs")
                };
                let mut map = IndexMap::new();
                for pair in pairs.iter() {
                    let Value::Tuple(kv) = pair else {
                        unreachable!("sema checks that from takes pairs")
                    };
                    map.insert(Key(kv[0].clone()), kv[1].clone());
                }
                Value::Map(Rc::new(map))
            }
            MapOp::Has => {
                let key = Key(args.pop().expect("two arguments"));
                let Some(Value::Map(map)) = args.pop() else {
                    unreachable!("sema checks that has takes a map")
                };
                Value::Bool(map.contains_key(&key))
            }
            MapOp::Fetch => {
                let key = Key(args.pop().expect("two arguments"));
                let Some(Value::Map(map)) = args.pop() else {
                    unreachable!("sema checks that fetch takes a map")
                };
                // `get` checks `has` before it fetches, so the key is present.
                map.get(&key).cloned().expect("fetch is called for a key that is present")
            }
            MapOp::Insert => {
                let value = args.pop().expect("three arguments");
                let key = Key(args.pop().expect("three arguments"));
                let Some(Value::Map(mut map)) = args.pop() else {
                    unreachable!("sema checks that insert takes a map")
                };
                // An existing key keeps its position and gets the new value.
                Rc::make_mut(&mut map).insert(key, value);
                Value::Map(map)
            }
            MapOp::Remove => {
                let key = Key(args.pop().expect("two arguments"));
                let Some(Value::Map(mut map)) = args.pop() else {
                    unreachable!("sema checks that remove takes a map")
                };
                Rc::make_mut(&mut map).shift_remove(&key);
                Value::Map(map)
            }
            MapOp::Len => match args.pop() {
                Some(Value::Map(map)) => Value::Int(map.len() as i64),
                _ => unreachable!("sema checks that len takes a map"),
            },
            MapOp::Keys => match args.pop() {
                Some(Value::Map(map)) => Value::Array(Rc::new(map.keys().map(|k| k.0.clone()).collect())),
                _ => unreachable!("sema checks that keys takes a map"),
            },
            MapOp::Values => match args.pop() {
                Some(Value::Map(map)) => Value::Array(Rc::new(map.values().cloned().collect())),
                _ => unreachable!("sema checks that values takes a map"),
            },
        }
    }
}

/// An operation of `std/math` that is not float to float (M1 ticket #13).
fn math_op(op: MathOp, args: &[Value]) -> Value {
    let int = |i: usize| match args[i] {
        Value::Int(n) => n,
        ref other => unreachable!("sema checks that {op:?} takes ints, found {other:?}"),
    };
    let float = |i: usize| match args[i] {
        Value::Float(x) => x,
        ref other => unreachable!("sema checks that {op:?} takes floats, found {other:?}"),
    };
    match op {
        MathOp::IsNan => Value::Bool(float(0).is_nan()),
        MathOp::IsFinite => Value::Bool(float(0).is_finite()),
        MathOp::WrappingAdd => Value::Int(int(0).wrapping_add(int(1))),
        MathOp::WrappingSub => Value::Int(int(0).wrapping_sub(int(1))),
        MathOp::WrappingMul => Value::Int(int(0).wrapping_mul(int(1))),
    }
}

/// The byte offset of the scalar value at index `i` of `s`, or the length of `s` when `i` is that length or more.
fn byte_offset(s: &str, i: usize) -> usize {
    s.char_indices().nth(i).map_or(s.len(), |(offset, _)| offset)
}

/// The result of a parse as `std/str` returns it: whether it succeeded, and the value (`zero` if not).
fn parsed(value: Option<Value>, zero: Value) -> Value {
    let ok = value.is_some();
    Value::Tuple(Rc::from([Value::Bool(ok), value.unwrap_or(zero)]))
}

/// A string argument of a native operation. Sema has checked the type.
fn text(v: &Value) -> &str {
    match v {
        Value::Str(s) => s,
        other => unreachable!("sema checks that a string is passed, found {other:?}"),
    }
}

/// The strings of an array argument, for `join`.
fn texts(v: &Value) -> Vec<Rc<str>> {
    match v {
        Value::Array(items) => items
            .iter()
            .map(|x| match x {
                Value::Str(s) => s.clone(),
                other => unreachable!("sema checks that an array of strings is passed, found {other:?}"),
            })
            .collect(),
        other => unreachable!("sema checks that an array is passed, found {other:?}"),
    }
}

fn int_arg(v: &Value) -> i64 {
    match v {
        Value::Int(n) => *n,
        other => unreachable!("sema checks that an int is passed, found {other:?}"),
    }
}

fn string_value(s: &str) -> Value {
    Value::Str(s.into())
}

fn string_array(parts: impl Iterator<Item = String>) -> Value {
    Value::Array(Rc::new(parts.map(|p| Value::Str(p.into())).collect()))
}

/// Whether `start..end` is a range of scalar indexes of a sequence of `len` elements (`slice`, E0503 otherwise).
fn in_slice_range(start: i64, end: i64, len: usize) -> bool {
    start >= 0 && start <= end && (end as u64) <= len as u64
}

/// A string shown inside a compound value: in double quotes, with `\n`, `\t`, `\\` and `\"` escaped.
fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The order of two values of one ordered type (SPEC 6.5): ints numerically, floats by `float_order`,
/// `false < true`, strings by their Unicode scalar values, tuples and arrays
/// lexicographically, and enum variants by declaration order and then their payload. Sema has checked that
/// the type is `ord`.
fn order(l: &Value, r: &Value) -> Ordering {
    match (l, r) {
        (Value::Int(a), Value::Int(b)) => a.cmp(b),
        (Value::Float(a), Value::Float(b)) => float_order(*a, *b),
        (Value::Length(a), Value::Length(b)) => float_order(*a, *b),
        (Value::Duration(a), Value::Duration(b)) => a.cmp(b),
        (Value::Time(a), Value::Time(b)) => a.cmp(b),
        (Value::Str(a), Value::Str(b)) => a.cmp(b),
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        (Value::Tuple(a), Value::Tuple(b)) => lexicographic(a, b),
        (Value::Array(a), Value::Array(b)) => lexicographic(a, b),
        (Value::Variant { tag: t, payload: p, .. }, Value::Variant { tag: u, payload: q, .. }) => {
            t.cmp(u).then_with(|| lexicographic(p, q))
        }
        _ => unreachable!("sema checks that only ordered types are compared"),
    }
}

/// The order of two floats (SPEC 6.5, refined in ADR 0015): every NaN is equal to every other NaN and greater
/// than every other float, `+inf` included, whatever its sign bit; other floats follow `f64::total_cmp`, so
/// `-0.0 < 0.0`.
fn float_order(a: f64, b: f64) -> Ordering {
    if a.is_nan() || b.is_nan() {
        a.is_nan().cmp(&b.is_nan())
    } else {
        a.total_cmp(&b)
    }
}

fn lexicographic(a: &[Value], b: &[Value]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        match order(x, y) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    a.len().cmp(&b.len())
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
