//! The state the compiled code shares with Rust, and the helpers it calls (ADR 0039).
//!
//! Compiled code receives a pointer to a `JitCtx` as its hidden first argument. It reads `panicking` at offset 0 after
//! every call and reads the global values through `globals`. A panic is recorded by `kachel_jit_panic`, and every caller
//! on the way out adds its frame by `kachel_jit_push_frame`, so the stack of a panic is built exactly as the
//! interpreter builds it (`kachel_ir::Panic`).

use kachel_diag::Span;
use kachel_ir::services::{self, Caller, ServiceHost};
use kachel_ir::signal::{Host, NodeId};
use kachel_ir::{
    call_from_compiled, nodes, owned_signal, Declared, DetachedSession, ElementKind, ElementValue, FnId, Frame, Native,
    Panic, Program, Region, SessionState, Ty, MAX_DEPTH,
};
use kachel_rt::subst::Subst;
use kachel_rt::{value_ops, Owned, RtCtx, Step, TypeInfo};

use std::io::Write;
use std::sync::Arc;

/// The site of a call of a dynamic function (`ExprKind::InterpCall`, ADR 0050, Amendment): the program it runs on, the
/// function and its substitution, the layout of the arguments and of the result, and the words of the globals that the
/// interpreter reads (`None` for a source, or a global without an initializer).
pub(crate) struct InterpSite {
    pub program: Arc<Program>,
    pub function: FnId,
    pub subst: Subst,
    pub args: Vec<&'static TypeInfo>,
    /// The first word of each global in the globals array, and its type (`GlobalLayout`).
    pub globals: Vec<Option<(usize, &'static TypeInfo)>>,
}

/// The site of a panic in compiled code: what `kachel_jit_panic` records, indexed by the id the code passes.
pub(crate) struct PanicSite {
    pub code: &'static str,
    pub message: String,
    /// The function the panic is in: frame 0 of the stack.
    pub function: String,
    pub file: String,
    pub span: Span,
}

/// The call site of a function that may panic: the frame `kachel_jit_push_frame` adds (the caller at the call).
pub(crate) struct FrameSite {
    pub function: String,
    pub file: String,
    pub span: Span,
    /// The callee has no source location (an intrinsic of the standard library): its own panic is reported at this call,
    /// and its frame is left out (the same rule as the interpreter).
    pub callee_intrinsic: bool,
}

/// The closure object a lambda or a function value makes (`kachel_jit_closure_new`): its function word (the key of the
/// instance it is, `keys::closure_word`, stable across compilations), and the layout of its environment (one part per
/// captured value, with the pointer mask of its words).
pub(crate) struct ClosureSite {
    pub function: u64,
    pub env: Vec<kachel_rt::Part>,
}

/// The site of a signal node in compiled code (ADR 0049): the function that holds the node, which is the frame a panic in
/// its thunks and in its writes gets, and the type or declaration the helper needs.
pub(crate) struct SignalSite {
    pub function: String,
    pub file: String,
    pub span: Span,
    /// The type the helper works on: the value of a `state` or of a write, or the closure of a `derived` value.
    pub info: Option<&'static TypeInfo>,
    /// The declaration a `state` or `derived` value is logged with (`SessionState::log_made`).
    pub declared: Option<Declared>,
    /// The name of the state a write changes (E0510 names it).
    pub name: String,
}

/// The tables of one compiled program. The code refers to them by index.
#[derive(Default)]
pub(crate) struct Tables {
    /// The signal nodes: the sites of `kachel_jit_new_state`, `kachel_jit_new_derived`, `kachel_jit_signal_read`,
    /// `kachel_jit_write_state` and `kachel_jit_binding`.
    pub signals: Vec<SignalSite>,
    pub sites: Vec<PanicSite>,
    pub frames: Vec<FrameSite>,
    pub closures: Vec<ClosureSite>,
    /// The layout of each boxed tuple or record (`kachel_jit_boxed_new`): one part per item, with its pointer mask.
    pub boxes: Vec<Vec<kachel_rt::Part>>,
    /// The type arguments of each native call site (`kachel_ir::native_type_args`), one boxed slice per site. The boxes
    /// do not move, so the code can embed their addresses.
    pub type_args: Vec<Box<[&'static TypeInfo]>>,
    /// The tag and the payload parts of each variant object (`kachel_jit_variant_new`), one per variant expression.
    pub variants: Vec<(u64, Vec<kachel_rt::Part>)>,
    /// The string objects of the literals, one reference each, owned by the tables: a read of a literal retains it, and
    /// dropping the tables releases the objects (see `Drop for Tables`).
    pub literals: Vec<u64>,
    /// The place of each `Stmt::Update` (`kachel_jit_update`).
    pub updates: Vec<UpdateSite>,
    /// The elements and the children of branches (`kachel_jit_element`, `kachel_jit_children`), by site.
    pub elements: Vec<ElementSite>,
    /// The `json.decode` calls, by site (`kachel_jit_json_decode`): the schema of the decoded type and the prelude enums.
    pub json: Vec<JsonSite>,
    /// The service calls (`std/time`, `std/proc`, `kachel/niri`, `kachel/shell`), by site (`kachel_jit_service`).
    pub services: Vec<ServiceSite>,
    /// The calls of dynamic functions that run on the interpreter, by site (`kachel_jit_interp_call`).
    pub interps: Vec<InterpSite>,
}

/// The site of a service call (ADR 0025–0030): the operation, the program function that makes the call (the frame of
/// its panics and the owner of its sources), the types of the arguments and of the result, and the signal site that
/// gives the frame of a panic raised in a closure the service runs (`CtxHost`).
pub(crate) struct ServiceSite {
    pub op: Native,
    pub func: FnId,
    pub args: Vec<&'static TypeInfo>,
    pub span: Span,
    pub reader: u32,
}

/// The site of a `json.decode` call: the schema of the type it expects, and the prelude enums of the program.
pub(crate) struct JsonSite {
    pub schema: kachel_ir::JsonSchema,
    pub enums: kachel_ir::DecodeEnums,
}

/// The site of an element (`ExprKind::Element`) or of the children of a branch or item (`ExprKind::Children`): the kind
/// (None for the children), the label of each prop, and the children. The words the code stores for the site are the
/// binding of each prop, then the words of each child (see `ChildSite`).
pub(crate) struct ElementSite {
    pub kind: Option<ElementKind>,
    pub labels: Vec<Arc<str>>,
    pub children: Vec<ChildSite>,
}

/// One child of an element site: an element (one word), or a region whose words are the binding of its selector (or of
/// its items) and the closures of its branches (or of its key and body). `span` and `key_span` are those of the region.
pub(crate) enum ChildSite {
    One,
    Select { branches: Vec<&'static TypeInfo>, span: Span },
    Each { key: &'static TypeInfo, body: &'static TypeInfo, key_span: Span, span: Span },
}

impl ElementSite {
    /// The number of words the code stores for the site.
    fn words(&self) -> usize {
        let children: usize = self
            .children
            .iter()
            .map(|child| match child {
                ChildSite::One => 1,
                ChildSite::Select { branches, .. } => 1 + branches.len(),
                ChildSite::Each { .. } => 3,
            })
            .sum();
        self.labels.len() + children
    }
}

/// One step of the path of a `Stmt::Update`: a field by its label, or an index, which is read from the index words of the
/// call in order.
pub(crate) enum UpdateStep {
    Field(String),
    Index,
}

/// The place of a `Stmt::Update`: the types of the root variable and of the new value, and the steps of the path.
pub(crate) struct UpdateSite {
    pub root: &'static TypeInfo,
    pub value: &'static TypeInfo,
    pub steps: Vec<UpdateStep>,
}

impl Drop for Tables {
    fn drop(&mut self) {
        for &literal in &self.literals {
            // SAFETY: each literal object was made by `str_new` for these tables and holds the one reference they own.
            unsafe { kachel_rt::release(literal) };
        }
    }
}

/// The context of one run of the program. Its address is the first argument of every compiled function, and the first
/// argument of every native (the runtime's `RtCtx` is its first field, so the two addresses are the same).
#[repr(C)]
pub(crate) struct JitCtx<'a> {
    /// The runtime's context of natives. Its panic flag is the byte at offset 0, which the code loads after every call
    /// (ADR 0039, point 5), and the pending panic of a native is in `rt.panic` until its call site takes it.
    pub rt: RtCtx,
    /// The values of the top-level lets, one `i64` each (a `bool` is 0 or 1).
    pub globals: *mut i64,
    pub out: &'a mut dyn Write,
    /// The tables of the program. They live as long as the compiled program that owns them (`Compiled`), which outlives
    /// the context; a pointer, so that a context can live in the same struct as the program (`JitEvaluator`).
    pub tables: *const Tables,
    /// The panic that is pending while `panicking` is set.
    pub pending: Option<Panic>,
    /// The test-only fault switch (`KACHEL_JIT_FAULT=print_plus_one`, read once by `Compiled::compile`): `print` of an int
    /// writes the number plus one. It makes the JIT differ from the interpreter on purpose, so that the golden tests of
    /// `--backend=both` (ADR 0040) can show a mismatch. Never set outside the test environment.
    pub plus_one: bool,
    /// The number of non-tail calls that are active (the frames of the stack, less the one of the function that runs).
    /// Each non-tail call site adds one before the call and removes it after (ADR 0035, point 7). Starts at 0 per run.
    pub depth: i64,
    /// The state of the session the code runs in (ADR 0049), which the helpers reach (signals, clock, sources). Null when
    /// the code runs without a session (`Compiled::run`), until `session_state` makes one.
    pub state: *mut SessionState,
    /// The program of the session (the services read its enums and its function names). None without a session.
    pub program: Option<&'a Program>,
    /// The session of a run that has none (`Compiled::run`): made when package state or a dynamic function first needs it,
    /// and kept for the rest of the run (ADR 0050, Amendment, point 3).
    pub detached: Option<Box<DetachedSession>>,
}

impl<'a> JitCtx<'a> {
    /// A context with no panic pending and no call active.
    pub(crate) fn new(
        tables: *const Tables,
        globals: *mut i64,
        out: &'a mut dyn Write,
        plus_one: bool,
        state: *mut SessionState,
        program: Option<&'a Program>,
    ) -> JitCtx<'a> {
        JitCtx {
            rt: RtCtx { call: Some(kachel_jit_call_hook), ..RtCtx::default() },
            globals,
            out,
            tables,
            pending: None,
            plus_one,
            depth: 0,
            state,
            program,
            detached: None,
        }
    }

    /// The tables of the program (see the field `tables`).
    pub fn tables<'t>(&self) -> &'t Tables {
        // SAFETY: the tables are owned by the compiled program that the context was made with, which outlives the context
        // (`JitEvaluator` and `Compiled::run` keep both), and nothing takes them mutably while a run uses them.
        unsafe { &*self.tables }
    }

    /// The pending panic. Only called when the flag is set, which a panic site does after it records the panic.
    pub fn take_panic(&mut self) -> Panic {
        self.rt.panicking = 0;
        self.pending.take().expect("a set panic flag has a pending panic")
    }
}

/// The context as the helpers see it. The lifetime is erased: the context lives for the whole run that passes it, and
/// the helpers only run during that run.
///
/// # Safety
/// `ctx` must point to a live `JitCtx` created by `Compiled::run` or by `JitEvaluator`, which are the only callers of
/// compiled code.
unsafe fn context<'c>(ctx: *mut u8) -> &'c mut JitCtx<'static> {
    // SAFETY: `ctx` is a live context by the contract above, and the helpers use the borrow only during the run.
    unsafe { &mut *(ctx as *mut JitCtx<'static>) }
}

/// Records the panic of site `site` and raises the flag. The compiled code returns right after the call.
pub(crate) extern "C" fn kachel_jit_panic(ctx: *mut u8, site: u32) {
    // SAFETY: called by compiled code with the context of the running `Compiled::run`.
    let ctx = unsafe { context(ctx) };
    let message = ctx.tables().sites[site as usize].message.clone();
    record_panic(ctx, site, message);
}

/// Records the panic of site `site` with the message of the string object `text` (the built-in `panic`, E0505): the
/// message is copied here, so the caller may release the string after the call. The compiled code returns right after.
pub(crate) extern "C" fn kachel_jit_panic_text(ctx: *mut u8, site: u32, text: u64) {
    // SAFETY: as in `kachel_jit_panic`; `text` is a live string object that the caller holds for the call.
    let ctx = unsafe { context(ctx) };
    let message = unsafe { kachel_rt::str_get(text) }.to_string();
    record_panic(ctx, site, message);
}

/// Makes the pending panic of site `site` with `message` at the site's span, and raises the flag.
fn record_panic(ctx: &mut JitCtx<'_>, site: u32, message: String) {
    let site = &ctx.tables().sites[site as usize];
    let span = site.span;
    ctx.pending = Some(Panic {
        code: site.code,
        message,
        file: site.file.clone(),
        span,
        stack: vec![Frame { function: site.function.clone(), file: site.file.clone(), span }],
    });
    ctx.rt.panicking = 1;
}

/// Turns the panic that a native raised (in `rt.panic`, with its code and message) into the pending panic of site `site`:
/// it is reported where the native is called, as the interpreter reports a native's panic (`Machine::fail`).
pub(crate) extern "C" fn kachel_jit_native_panic(ctx: *mut u8, site: u32) {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site = &ctx.tables().sites[site as usize];
    let span = site.span;
    if let Some(panic) = ctx.pending.as_mut() {
        // A closure that the native called panicked: its panic, with its own stack, stays the pending one, and this call
        // site adds its frame to it (as `kachel_jit_push_frame` does for a call of a Kachel function).
        ctx.rt.panic = None;
        panic.stack.push(Frame { function: site.function.clone(), file: site.file.clone(), span });
        return;
    }
    let raised = ctx.rt.panic.take().expect("a native that returns PANIC has set its panic");
    ctx.pending = Some(Panic {
        code: raised.code,
        message: raised.message,
        file: site.file.clone(),
        span,
        stack: vec![Frame { function: site.function.clone(), file: site.file.clone(), span }],
    });
    ctx.rt.panicking = 1;
}

/// Adds the frame of call site `frame` to the pending panic, as the caller returns it.
pub(crate) extern "C" fn kachel_jit_push_frame(ctx: *mut u8, frame: u32) {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site = &ctx.tables().frames[frame as usize];
    let panic = ctx.pending.as_mut().expect("a frame is pushed while a panic is pending");
    // A panic that came from an intrinsic (a frame without a file: a built-in or a native called as a value) is reported
    // at this call, whichever call it is: as the interpreter reports it (`Machine::invoke`).
    let intrinsic_frame = panic.stack.first().is_some_and(|frame| frame.file.is_empty());
    if (site.callee_intrinsic || intrinsic_frame) && panic.stack.len() == 1 {
        panic.stack.clear();
        panic.file = site.file.clone();
        panic.span = site.span;
    }
    panic.stack.push(Frame { function: site.function.clone(), file: site.file.clone(), span: site.span });
}

/// The callback of `RtCtx::call` (ADR 0036, "Callbacks"): calls the closure `closure` (borrowed) from a native through its
/// adapter (ADR 0044, Part B), with the argument words `args` (borrowed) and the room `ret` for the result. Returns the
/// adapter's code: `OK`, or `PANIC` with the closure's panic pending in the context (its stack is kept).
///
/// # Safety
/// `ctx` is the `RtCtx` of the running context (the first field of a `JitCtx`), and `closure` a live closure object of
/// this run, which the adapter in its instance word belongs to.
pub(crate) unsafe extern "C" fn kachel_jit_call_hook(
    ctx: *mut kachel_rt::RtCtx,
    closure: u64,
    _tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    // SAFETY: the instance word of a JIT closure is the address of its adapter (`kachel_jit_closure_new`).
    let adapter: extern "C" fn(*mut u8, u64, *const u64, *mut u64) -> u32 =
        unsafe { std::mem::transmute(kachel_rt::closure_instance(closure) as *const u8) };
    adapter(ctx as *mut u8, closure, args, ret)
}

/// `print` of an int: the number and a line break, as the interpreter writes it.
pub(crate) extern "C" fn kachel_jit_print_int(ctx: *mut u8, value: i64) {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    // The test-only fault switch (see `JitCtx::plus_one`) adds one to the printed number.
    let shown = if ctx.plus_one { value.wrapping_add(1) } else { value };
    kachel_ir::log::stdout_line(&mut *ctx.out, &shown.to_string());
}

/// `print` of a bool (0 or 1): `true` or `false` and a line break, as the interpreter writes it.
pub(crate) extern "C" fn kachel_jit_print_bool(ctx: *mut u8, value: i8) {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    kachel_ir::log::stdout_line(&mut *ctx.out, &(value != 0).to_string());
}

/// `%` of two floats, as the interpreter computes it (Rust's remainder, which has the sign of the dividend).
pub(crate) extern "C" fn kachel_jit_fmod(a: f64, b: f64) -> f64 {
    a % b
}

/// The order of two floats (ADR 0015): -1, 0 or 1 as `value_ops::float_order` gives it. The comparisons of floats other than
/// `==` and `!=` are tests of this value.
pub(crate) extern "C" fn kachel_jit_float_order(a: f64, b: f64) -> i8 {
    match value_ops::float_order(a, b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// `print` of a value of any type but int and bool: the text `show` gives it and a line break. `info` is the interned
/// type, which lives for the whole run, and `words` the value's words (`info.layout().words()` of them).
pub(crate) extern "C" fn kachel_jit_print_words(ctx: *mut u8, info: *const TypeInfo, words: *const u64) {
    // SAFETY: as in `kachel_jit_panic`; `info` is an interned `TypeInfo`, which the compiler embedded in the code.
    let ctx = unsafe { context(ctx) };
    let info = unsafe { &*info };
    // SAFETY: the code stored the value's words in a stack slot for this call.
    let words = unsafe { words_of(words, info.layout().words()) };
    kachel_ir::log::stdout_line(&mut *ctx.out, &value_ops::show(info.ty(), words));
}

/// The `n` words at `words`, which the compiled code stored in a stack slot for the call (none when `n` is 0).
///
/// # Safety
/// `words` must point to `n` readable words, or `n` must be 0.
unsafe fn words_of<'a>(words: *const u64, n: usize) -> &'a [u64] {
    if n == 0 {
        &[]
    } else {
        // SAFETY: `n` is not 0 here, so the contract above gives `n` readable words at `words`.
        unsafe { std::slice::from_raw_parts(words, n) }
    }
}

/// Makes the boxed object of site `site` from its `words`: the code moved their references into the object, so none is
/// retained here. Returns the object, owned by the caller.
pub(crate) extern "C" fn kachel_jit_boxed_new(ctx: *mut u8, site: u32, words: *const u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let parts = ctx.tables().boxes[site as usize].clone();
    let count: usize = parts.iter().map(|part| part.1.len()).sum();
    // SAFETY: the code stored the site's words in a stack slot for this call.
    let words = unsafe { words_of(words, count) };
    kachel_rt::boxed_new(parts, words)
}

/// `json.decode` of site `site` on the text `text` (a string word the code keeps; the helper only reads it): the
/// `Result` the call gives, as the interpreter builds it (`kachel_ir::decode_with`). Returns the result, owned by the
/// caller. A decode error is an `Err` value, not a panic.
pub(crate) extern "C" fn kachel_jit_json_decode(ctx: *mut u8, site: u32, text: u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site = &ctx.tables().json[site as usize];
    // SAFETY: the code passes a string word it holds for the duration of the call: a live string object.
    let text = unsafe { kachel_rt::str_get(text) };
    let result = kachel_ir::decode_with(&site.enums, &site.schema, text);
    result.into_words()[0]
}

/// Makes the closure object of site `site`: its environment is the `env` words (owned by the object: the code retained
/// them), its code word is `entry` and its instance word is `adapter` (ADR 0036, Part B). Returns the object, owned by
/// the caller.
pub(crate) extern "C" fn kachel_jit_closure_new(
    ctx: *mut u8,
    site: u32,
    env: *const u64,
    entry: *const u8,
    adapter: *const u8,
) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site = &ctx.tables().closures[site as usize];
    let count: usize = site.env.iter().map(|part| part.1.len()).sum();
    // SAFETY: the code stored the environment's words in a stack slot that lives for this call.
    let words = unsafe { words_of(env, count) };
    let object = kachel_rt::closure_with_instance(site.function, adapter as u64, site.env.clone(), words);
    // SAFETY: `object` is the closure object just made.
    unsafe { kachel_rt::closure_set_code(object, entry as u64) };
    object
}

/// Adds one reference to the object `p`, a string (a null word is not an object: nothing is done).
pub(crate) extern "C" fn kachel_jit_retain(p: u64) {
    if p != 0 {
        // SAFETY: a string word of compiled code is a live object of the runtime.
        unsafe { kachel_rt::retain(p) };
    }
}

/// Drops one reference to the object `p` (a null word is not an object: nothing is done).
pub(crate) extern "C" fn kachel_jit_release(p: u64) {
    if p != 0 {
        // SAFETY: the code gives up a reference it owns, which is a live object of the runtime.
        unsafe { kachel_rt::release(p) };
    }
}

/// The concatenation of two strings, both borrowed: a new string (`..`, ADR 0036).
pub(crate) extern "C" fn kachel_jit_concat(a: u64, b: u64) -> u64 {
    // SAFETY: both are live string objects of the runtime (see `kachel_jit_retain`).
    let joined = unsafe { format!("{}{}", kachel_rt::str_get(a), kachel_rt::str_get(b)) };
    kachel_rt::str_new(&joined)
}

/// `==` of two values of the type `info`, both borrowed (`value_ops::eq`): 1 when equal, else 0.
pub(crate) extern "C" fn kachel_jit_equal(info: *const TypeInfo, a: u64, b: u64) -> i8 {
    // SAFETY: `info` is an interned type of the run, and the words are the values of that type.
    let info = unsafe { &*info };
    i8::from(value_ops::eq(info.ty(), &[a], &[b]))
}

/// The order of two values of the type `info`, both borrowed (`value_ops::order`): -1, 0 or 1.
pub(crate) extern "C" fn kachel_jit_order(info: *const TypeInfo, a: u64, b: u64) -> i8 {
    // SAFETY: as in `kachel_jit_equal`.
    let info = unsafe { &*info };
    match value_ops::order(info.ty(), &[a], &[b]) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// Makes the variant object of site `site` from its `words`: the code moved their references into the object, so none is
/// retained here. Returns the object, owned by the caller.
pub(crate) extern "C" fn kachel_jit_variant_new(ctx: *mut u8, site: u32, words: *const u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let (tag, parts) = ctx.tables().variants[site as usize].clone();
    let count: usize = parts.iter().map(|part| part.1.len()).sum();
    // SAFETY: the code stored the site's words in a stack slot for this call.
    let words = unsafe { words_of(words, count) };
    kachel_rt::variant_new(parts, tag, words)
}

/// Makes the variant object of site `site` in the reuse token `token` (`kachel_rt::variant_new_at`): a token of 0 allocates
/// it, as `kachel_jit_variant_new` does. The code moved the payload's references into the object.
pub(crate) extern "C" fn kachel_jit_variant_new_at(ctx: *mut u8, site: u32, words: *const u64, token: u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let (tag, parts) = ctx.tables().variants[site as usize].clone();
    let count: usize = parts.iter().map(|part| part.1.len()).sum();
    // SAFETY: the code stored the site's words in a stack slot for this call.
    let words = unsafe { words_of(words, count) };
    // SAFETY: the token is 0 or the token of a reuse arm for a variant of this size, which the code owns and gives up.
    unsafe { kachel_rt::variant_new_at(parts, tag, words, token) }
}

/// Makes the boxed object of site `site` in the reuse token `token` (`kachel_rt::boxed_new_at`, see
/// `kachel_jit_variant_new_at`).
pub(crate) extern "C" fn kachel_jit_boxed_new_at(ctx: *mut u8, site: u32, words: *const u64, token: u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let parts = ctx.tables().boxes[site as usize].clone();
    let count: usize = parts.iter().map(|part| part.1.len()).sum();
    // SAFETY: the code stored the site's words in a stack slot for this call.
    let words = unsafe { words_of(words, count) };
    // SAFETY: the token is 0 or the token of a reuse arm for a boxed object of this size, which the code owns and gives up.
    unsafe { kachel_rt::boxed_new_at(parts, words, token) }
}

/// The scrutinee `p` of a reuse arm: its token when it is unique, else 0 after one reference is released (`drop_reuse`).
pub(crate) extern "C" fn kachel_jit_drop_reuse(p: u64) -> u64 {
    // SAFETY: a reuse arm owns the reference of its scrutinee (the code moved or duplicated it), a live variant or boxed
    // object of the runtime.
    unsafe { kachel_rt::drop_reuse(p) }
}

/// Frees the memory of a reuse token that no constructor took (`kachel_rt::free_token`).
pub(crate) extern "C" fn kachel_jit_free_token(token: u64) {
    // SAFETY: the code owns the token (a token of `kachel_jit_drop_reuse`, or 0), and nothing else refers to it.
    unsafe { kachel_rt::free_token(token) };
}

/// `==` of two values of the type `info` whose words are at `a` and `b` (both borrowed): 1 when equal, else 0.
pub(crate) extern "C" fn kachel_jit_equal_words(info: *const TypeInfo, a: *const u64, b: *const u64) -> i8 {
    // SAFETY: `info` is an interned type of the run; the words are stored in stack slots of the caller for this call.
    let info = unsafe { &*info };
    let n = info.layout().words();
    // SAFETY: `a` and `b` are the stack-slot words of this call, `n` words each.
    let (a, b) = unsafe { (words_of(a, n), words_of(b, n)) };
    i8::from(value_ops::eq(info.ty(), a, b))
}

/// The order of two values of the type `info` whose words are at `a` and `b` (both borrowed): -1, 0 or 1.
pub(crate) extern "C" fn kachel_jit_order_words(info: *const TypeInfo, a: *const u64, b: *const u64) -> i8 {
    // SAFETY: as in `kachel_jit_equal_words`.
    let info = unsafe { &*info };
    let n = info.layout().words();
    // SAFETY: as in `kachel_jit_equal_words`: `a` and `b` are the stack-slot words of this call, `n` words each.
    let (a, b) = unsafe { (words_of(a, n), words_of(b, n)) };
    match value_ops::order(info.ty(), a, b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// An array literal of the element type `elem`: `n` elements whose words are `words`, in order. The array takes over the
/// references the words hold. Returns the array object, owned by the caller.
pub(crate) extern "C" fn kachel_jit_array_new(elem: *const TypeInfo, n: i64, words: *const u64) -> u64 {
    // SAFETY: `elem` is an interned type of the run; the code stored the elements' words in a stack slot for this call.
    let elem = unsafe { &*elem };
    let count = n as usize * elem.layout().words();
    // SAFETY: the code stored `count` words at `words` in a stack slot for this call.
    let items = unsafe { words_of(words, count) }.to_vec();
    kachel_rt::array_new(elem.ty().clone(), elem.layout().ptrs().to_vec(), n as usize, items)
}

/// `xs = append(xs, item)` on an array that the caller gives up: the array grows in place when nothing else holds it, and
/// is copied first otherwise (ADR 0047). The item's references move into the array. Returns the array, owned by the caller.
pub(crate) extern "C" fn kachel_jit_push(elem: *const TypeInfo, array: u64, item: *const u64) -> u64 {
    // SAFETY: `elem` is an interned type of the run, and `array` a live array object whose one reference the caller gives.
    let elem = unsafe { &*elem };
    let item = unsafe { words_of(item, elem.layout().words()) };
    // An empty array of a generalised literal (`let nothing = []`) has the element type of its literal, and takes the
    // element type of this use, as the interpreter's retype does (ADR 0036, G4): it has no elements to change.
    // SAFETY: the caller's reference to `array` is live; the release below gives it up and `fresh` replaces it.
    let array = unsafe {
        if kachel_rt::array_len(array) == 0
            && kachel_rt::descriptor_of(array).masks()[0].as_slice() != elem.layout().ptrs()
        {
            let fresh = kachel_rt::array_new(elem.ty().clone(), elem.layout().ptrs().to_vec(), 0, Vec::new());
            kachel_rt::release(array);
            fresh
        } else {
            array
        }
    };
    // SAFETY: a unique array has no other holder, so pushing in place changes nothing else; otherwise `array_copy`
    // gives a fresh unique copy, and the release gives up the caller's reference to the shared array.
    unsafe {
        if kachel_rt::is_unique(array) {
            kachel_rt::array_push(array, item);
            array
        } else {
            let copy = kachel_rt::array_copy(array);
            kachel_rt::release(array);
            kachel_rt::array_push(copy, item);
            copy
        }
    }
}

/// The E0503 panic of an index outside its array, with the message of the interpreter. Returns the native's panic code
/// (`PANIC`), which the call site turns into the pending panic (`kachel_jit_native_panic`).
pub(crate) extern "C" fn kachel_jit_index_panic(ctx: *mut u8, index: i64, len: i64) -> i32 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    ctx.rt.raise("E0503", format!("index {index} out of bounds for length {len}")) as i32
}

/// `place = value` of a `Stmt::Update` (SPEC 6, ADR 0047): the root's words at `root` are replaced, in place when the
/// objects on the path are unshared and copied first when shared (`Owned::set_path`, the interpreter's own code). The
/// indexes of the path are read from `indexes` in order, and the value's words at `value` are given to the call. The
/// bounds are checked before anything moves. Returns 0, or 1 with the E0503 panic raised (the root is then unchanged).
pub(crate) extern "C" fn kachel_jit_update(
    ctx: *mut u8,
    site: u32,
    root: *mut u64,
    indexes: *const i64,
    value: *const u64,
) -> i32 {
    // SAFETY: as in `kachel_jit_panic`. The tables outlive the run, so the reference is taken apart from the context.
    let ctx = unsafe { context(ctx) };
    let tables: &Tables = ctx.tables();
    let site = &tables.updates[site as usize];
    // SAFETY: the code stored the root's words at `root` in a stack slot for this call, as many as the root's layout has.
    let root_words = unsafe { words_of(root, site.root.layout().words()) }.to_vec();
    // SAFETY: as above, for the value's words at `value` and the value's layout.
    let value_words = unsafe { words_of(value, site.value.layout().words()) }.to_vec();
    let count = site.steps.iter().filter(|step| matches!(step, UpdateStep::Index)).count();
    // SAFETY: the code stored one index per index step in a stack slot for this call.
    let indexes = unsafe { words_of(indexes as *const u64, count) };
    let mut next = 0;
    let steps: Vec<Step> = site
        .steps
        .iter()
        .map(|step| match step {
            UpdateStep::Field(label) => Step::Field(label.as_str()),
            UpdateStep::Index => {
                next += 1;
                Step::Index(indexes[next - 1] as i64)
            }
        })
        .collect();
    let root_owned = Owned::new(root_words, site.root);
    let value_owned = Owned::new(value_words, site.value);
    let (out, code) = match root_owned.check_path(&steps) {
        Ok(()) => (root_owned.set_path(&steps, value_owned).into_words(), 0),
        Err(out) => {
            drop(value_owned);
            ctx.rt.raise("E0503", format!("index {} out of bounds for length {}", out.index, out.len));
            (root_owned.into_words(), 1)
        }
    };
    // SAFETY: `root` has room for the words of the root's type, which `out` has.
    unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), root, out.len()) };
    code
}

/// The number of entries of the map `map` (borrowed).
pub(crate) extern "C" fn kachel_jit_map_len(map: u64) -> i64 {
    // SAFETY: `map` is a live map object of the run (the loop holds it).
    unsafe { kachel_rt::map_entries(map) }.len() as i64
}

/// Entry `n` of the map `map` (borrowed) as the words of its key and then its value, each retained once more: the caller
/// owns them. `key` and `value` are the interned types of the key and the value; `out` has room for both.
pub(crate) extern "C" fn kachel_jit_map_item(
    key: *const TypeInfo,
    value: *const TypeInfo,
    map: u64,
    n: i64,
    out: *mut u64,
) {
    // SAFETY: the types are interned for the run; `map` is live and `n` below its entry count (the loop checks it).
    let (key, value) = unsafe { (&*key, &*value) };
    let (k, v) = &unsafe { kachel_rt::map_entries(map) }[n as usize];
    let mut at = 0;
    for (words, info) in [(k, key), (v, value)] {
        let mask = info.layout().ptrs();
        for (i, word) in words.iter().enumerate() {
            if mask[i] {
                // SAFETY: a pointer word of a map entry is a live object that the entry holds.
                unsafe { kachel_rt::retain(*word) };
            }
            // SAFETY: `out` has room for the key's and the value's words.
            unsafe { *out.add(at) = *word };
            at += 1;
        }
    }
}

/// The session's state, which the signal helpers reach through the context (`JitCtx::state`). A run without a session
/// (`Compiled::run`) makes an empty one at the first use, for package state (ADR 0090) and for dynamic functions.
fn session_state<'s>(ctx: &mut JitCtx<'_>) -> &'s mut SessionState {
    if ctx.state.is_null() {
        ctx.state = ctx.detached.insert(Box::new(DetachedSession::new())).state();
    }
    // SAFETY: the state is the session's or that of `detached`, whose box keeps it in place. Both live as long as the
    // context.
    unsafe { &mut *ctx.state }
}

/// The host of the signal helpers (ADR 0049): runs the thunk of a signal through its adapter in the context, so the code
/// of a `derived` value runs as compiled code. A panic of the thunk gets the frame of `reader` (the function that holds
/// the node, as the interpreter's call from it adds one), at the span of the call.
pub(crate) struct CtxHost<'c, 'a> {
    pub ctx: &'c mut JitCtx<'a>,
    /// The signal site of the function that reads or makes the signal. None when no program function runs (a flush of the
    /// session), as the interpreter then has no caller to add.
    pub reader: Option<u32>,
}

impl CtxHost<'_, '_> {
    /// The panic of a call beyond the depth limit (E0506), as `Machine::overflow` gives it at `span`: the reader's frame.
    fn overflow(&self, span: Span) -> Panic {
        let reader = self.reader.expect("a call from the program has a caller");
        let site = &self.ctx.tables().signals[reader as usize];
        Panic {
            code: "E0506",
            message: format!("stack overflow (depth {MAX_DEPTH})"),
            file: site.file.clone(),
            span,
            stack: vec![Frame { function: site.function.clone(), file: site.file.clone(), span }],
        }
    }
}

impl Host<Owned, Panic> for CtxHost<'_, '_> {
    fn run_thunk(&mut self, thunk: &Owned, span: Span) -> Result<Owned, Panic> {
        self.call_closure(thunk, Vec::new(), span)
    }

    fn run_thunk_in(&mut self, owner: usize, thunk: &Owned, span: Span) -> Result<Owned, Panic> {
        let state = session_state(self.ctx);
        let saved = state.replace_owner(owner);
        let result = self.run_thunk(thunk, span);
        state.replace_owner(saved);
        result
    }
}

impl ServiceHost for CtxHost<'_, '_> {
    fn state(&self) -> &SessionState {
        assert!(!self.ctx.state.is_null(), "a service is read in a session");
        // SAFETY: as in `session_state`.
        unsafe { &*self.ctx.state }
    }

    fn state_mut(&mut self) -> &mut SessionState {
        session_state(self.ctx)
    }

    /// Calls the closure `f` with `args` through its adapter, as a closure of the caller's frame: a panic in it gets the
    /// frame of the reader, at `span` (as `Machine::call_closure` adds the caller's frame).
    fn call_closure(&mut self, f: &Owned, args: Vec<Owned>, span: Span) -> Result<Owned, Panic> {
        let Ty::Fn(_, ret) = f.info().ty() else { unreachable!("a closure value has a function type") };
        let ret = (**ret).clone();
        if self.ctx.depth >= MAX_DEPTH as i64 {
            return Err(self.overflow(span));
        }
        let closure = f.words()[0];
        let words: Vec<u64> = args.iter().flat_map(|arg| arg.words().iter().copied()).collect();
        self.ctx.depth += 1;
        let result = crate::call_adapter(self.ctx, closure, &words, crate::lower::word_count(&ret));
        self.ctx.depth -= 1;
        match result {
            Ok(words) => Ok(Owned::new(words, kachel_rt::type_info(&ret))),
            Err(mut panic) => {
                if let Some(site) = self.reader {
                    let site = &self.ctx.tables().signals[site as usize];
                    panic.stack.push(Frame { function: site.function.clone(), file: site.file.clone(), span });
                }
                Err(panic)
            }
        }
    }
}

/// Makes the pending panic of the signal site `site` with `code` and `message`, at the site's span, and raises the flag.
fn raise_at_site(ctx: &mut JitCtx<'_>, site: u32, code: &'static str, message: String) {
    let site = &ctx.tables().signals[site as usize];
    ctx.pending = Some(Panic {
        code,
        message,
        file: site.file.clone(),
        span: site.span,
        stack: vec![Frame { function: site.function.clone(), file: site.file.clone(), span: site.span }],
    });
    ctx.rt.panicking = 1;
}

/// `state x = value` (`ExprKind::NewState`): a new cell holding the value, whose words the code moved into the call. Logs
/// the declaration of the site. Returns the handle of the cell (a word of `Ty::Signal`).
pub(crate) extern "C" fn kachel_jit_new_state(ctx: *mut u8, site: u32, words: *const u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site = &ctx.tables().signals[site as usize];
    let info = site.info.expect("a state holds a value");
    // SAFETY: the code stored the value's words in a stack slot for this call.
    let owned = Owned::new(unsafe { words_of(words, info.layout().words()) }.to_vec(), info);
    let state = session_state(ctx);
    let id = nodes::new_state(&state.signals(), owned);
    state.log_made(id, site.declared.clone());
    id.to_word()
}

/// `derived x = thunk` (`ExprKind::NewDerived`): a memo of the closure object `closure` (owned by the call), computed now.
/// Its failure is kept as the memo's outcome, as the interpreter keeps it. Returns the handle of the memo.
pub(crate) extern "C" fn kachel_jit_new_derived(ctx: *mut u8, site: u32, closure: u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site_info = &ctx.tables().signals[site as usize];
    let thunk = Owned::new(vec![closure], site_info.info.expect("a derived value is a closure"));
    let declared = site_info.declared.clone();
    let span = site_info.span;
    let state = session_state(ctx);
    let signals = state.signals();
    let owner = state.owner();
    let mut host = CtxHost { ctx, reader: Some(site) };
    let id = nodes::new_derived(&signals, owner, &mut host, thunk, span);
    state.log_made(id, declared);
    id.to_word()
}

/// A tracked read of the signal `handle` (`Signal`): the value's words are stored at `out`, owned by the caller. A panic
/// of the signal (a failed `derived` value) is left pending, and the function returns it without a frame of its own (as
/// the interpreter does). Returns 1 when a panic is pending, else 0.
pub(crate) extern "C" fn kachel_jit_signal_read(ctx: *mut u8, site: u32, handle: u64, out: *mut u64) -> i32 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let state = session_state(ctx);
    let signals = state.signals();
    let mut host = CtxHost { ctx, reader: Some(site) };
    match nodes::read(&signals, &mut host, NodeId::from_word(handle)) {
        Ok(owned) => {
            let words = owned.into_words();
            // SAFETY: `out` has room for the words of the value, which the code reserved for this call.
            unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), out, words.len()) };
            0
        }
        Err(panic) => {
            ctx.pending = Some(panic);
            ctx.rt.panicking = 1;
            1
        }
    }
}

/// `state = value` (`Stmt::WriteState`): the cell `handle` gets the value, whose words the call moved. A write inside a
/// binding or a `derived` value is E0510, a panic of the site's function. Returns 1 when a panic is pending, else 0.
pub(crate) extern "C" fn kachel_jit_write_state(ctx: *mut u8, site: u32, handle: u64, value: *const u64) -> i32 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site_info = &ctx.tables().signals[site as usize];
    let info = site_info.info.expect("a write holds a value");
    // SAFETY: the code stored the value's words in a stack slot for this call.
    let owned = Owned::new(unsafe { words_of(value, info.layout().words()) }.to_vec(), info);
    let signals = session_state(ctx).signals();
    let name = site_info.name.clone();
    let span = site_info.span;
    match nodes::write_state(&signals, NodeId::from_word(handle), owned, &name, span) {
        Ok(()) => 0,
        Err((code, message)) => {
            raise_at_site(ctx, site, code, message);
            1
        }
    }
}

/// A binding (`ExprKind::Element`'s prop, or a region's selector or items): the closure object `closure` (moved into the
/// call) is computed now as a computation of the session's owner, at the site's span. Returns the handle of the binding.
pub(crate) extern "C" fn kachel_jit_binding(ctx: *mut u8, site: u32, closure: u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site_info = &ctx.tables().signals[site as usize];
    let thunk = Owned::new(vec![closure], site_info.info.expect("a binding is a closure"));
    let span = site_info.span;
    let state = session_state(ctx);
    let signals = state.signals();
    let owner = state.owner();
    let mut host = CtxHost { ctx, reader: Some(site) };
    let id = nodes::binding(&signals, &mut host, owner, thunk, span);
    state.log_made(id, None);
    id.to_word()
}

/// An element (`ExprKind::Element`) of site `site`: the words the code stored at `words` (the bindings of its props, then
/// its children, see `ElementSite`) are moved into the description. Returns its one word, an object of type `Element`.
pub(crate) extern "C" fn kachel_jit_element(ctx: *mut u8, site: u32, words: *const u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let table = &ctx.tables().elements[site as usize];
    // SAFETY: the code stored the words of the site for this call in a stack slot.
    let mut next = unsafe { words_of(words, table.words()) }.iter().copied();
    let props: Vec<(Arc<str>, Owned)> =
        table.labels.iter().map(|label| (label.clone(), owned_signal(NodeId::from_word(word(&mut next))))).collect();
    let children = build_children(&table.children, &mut next);
    let kind = table.kind.expect("an element has a kind");
    nodes::element_words(ElementValue { kind, props, children }).into_words()[0]
}

/// The children of a branch or item (`ExprKind::Children`) of site `site`: the words of the code, moved into an array of
/// `Element` values. Returns the one word of the array.
pub(crate) extern "C" fn kachel_jit_children(ctx: *mut u8, site: u32, words: *const u64) -> u64 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let table = &ctx.tables().elements[site as usize];
    // SAFETY: as in `kachel_jit_element`.
    let mut next = unsafe { words_of(words, table.words()) }.iter().copied();
    let children = build_children(&table.children, &mut next);
    nodes::children_words(children).into_words()[0]
}

/// A service call of site `site` (`std/time`, `std/proc`, `kachel/niri`, `kachel/shell`): the shared operation of
/// `kachel_ir::services` runs on the session's state, with the arguments the words at `args` (borrowed: the helper shares
/// them). The result's words are stored at `out`. Returns 1 when a panic is pending (it is at the site's frame, as the
/// interpreter's), else 0.
pub(crate) extern "C" fn kachel_jit_service(ctx: *mut u8, site: u32, args: *const u64, out: *mut u64) -> i32 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site = &ctx.tables().services[site as usize];
    let mut owned = Vec::with_capacity(site.args.len());
    let mut at = 0;
    for info in &site.args {
        let n = info.layout().words();
        // SAFETY: the code stored the arguments' words in a stack slot for this call.
        let words = unsafe { words_of(args.wrapping_add(at), n) };
        owned.push(kachel_rt::share_words(words, info));
        at += n;
    }
    let Some(program) = ctx.program else {
        // A service runs in a session only: `Compiled::compile` refuses it (E0017), so this is a program run without one.
        let message = "a service of the standard library needs a session (`kachel run`)".to_string();
        raise_at_site(ctx, site.reader, "E0017", message);
        return 1;
    };
    let caller = Caller { program, func: site.func };
    let (op, span, reader) = (site.op, site.span, site.reader);
    let result = {
        let mut host = CtxHost { ctx, reader: Some(reader) };
        match op {
            Native::Time(op) => services::time_op(&mut host, caller, op, owned, span),
            Native::Proc(op) => services::proc_op(&mut host, caller, op, owned, span),
            Native::Fs(op) => services::fs_op(&mut host, caller, op, owned, span),
            Native::Picture(op) => services::picture_op(&mut host, caller, op, owned, span),
            Native::Niri(op) => services::niri_native(&mut host, caller, op, owned, span),
            Native::Shell(op) => services::shell_op(&mut host, caller, op, owned, span),
            Native::Dbus(op) => services::dbus_op(&mut host, caller, op, owned, span),
            Native::Calls(op) => services::calls_op(&mut host, caller, op, owned, span),
            Native::Cover(op) => services::cover_op(&mut host, caller, op, owned, span),
            Native::Icons(op) => Ok(services::icons_op(op, &owned)),
            Native::Polkit(op) => services::polkit_op(&mut host, caller, op, owned, span),
            Native::Apps(op) => services::apps_op(&mut host, caller, op, owned, span),
            Native::Audio(op) => services::audio_op(&mut host, caller, op, owned, span),
            Native::Brightness(op) => services::brightness_op(&mut host, caller, op, owned, span),
            Native::Clipboard(op) => services::clipboard_op(&mut host, caller, op, owned, span),
            Native::Idle(op) => services::idle_op(&mut host, caller, op, owned, span),
            Native::Keyboard(op) => services::keyboard_op(&mut host, caller, op, owned, span),
            Native::System(op) => services::system_op(&mut host, caller, op, owned, span),
            Native::Nightlight(op) => services::nightlight_op(&mut host, caller, op, owned, span),
            Native::Lock(op) => services::lock_op(&mut host, caller, op, owned, span),
            Native::Http(op) => services::http_op(&mut host, caller, op, owned, span),
            other => unreachable!("the JIT calls a service through this helper, not {other:?}"),
        }
    };
    match result {
        Ok(value) => {
            let words = value.into_words();
            // SAFETY: `out` has room for the words of the result, which the code reserved for this call.
            unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), out, words.len()) };
            0
        }
        Err(panic) => {
            ctx.pending = Some(panic);
            ctx.rt.panicking = 1;
            1
        }
    }
}

/// Runs the dynamic function of call site `site` on the interpreter (ADR 0050, Amendment, points 2 and 3). The arguments are
/// borrowed words, which the interpreter shares; the result is written to `out` as the words it gives back. The output and
/// the session of the run are the interpreter's, and so are the depth (the frames of the run below the call) and a panic:
/// a panic is pending in the context with the interpreter's frames, and the caller adds its own.
pub(crate) extern "C" fn kachel_jit_interp_call(ctx: *mut u8, site: u32, args: *const u64, out: *mut u64) -> i32 {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let site = &ctx.tables().interps[site as usize];
    let mut owned = Vec::with_capacity(site.args.len());
    let mut at = 0;
    for info in &site.args {
        let n = info.layout().words();
        // SAFETY: the code stored the arguments' words in a stack slot for this call.
        let words = unsafe { words_of(args.wrapping_add(at), n) };
        owned.push(kachel_rt::share_words(words, info));
        at += n;
    }
    let globals_words = ctx.globals;
    let globals: Vec<Option<Owned>> = site
        .globals
        .iter()
        .map(|global| {
            global.map(|(base, info)| {
                // SAFETY: the globals array holds the words of every global of the run at these offsets (`GlobalLayout`).
                let words = unsafe { words_of(globals_words.add(base) as *const u64, info.layout().words()) };
                kachel_rt::share_words(words, info)
            })
        })
        .collect();
    let depth = ctx.depth as usize;
    let result = {
        let state = session_state(ctx);
        call_from_compiled(
            &site.program,
            &mut *ctx.out,
            state,
            globals,
            depth,
            site.function,
            site.subst.clone(),
            owned,
        )
    };
    match result {
        Ok(value) => {
            let words = value.into_words();
            // SAFETY: `out` has room for the words of the result, which the code reserved for this call.
            unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), out, words.len()) };
            0
        }
        Err(panic) => {
            ctx.pending = Some(panic);
            ctx.rt.panicking = 1;
            1
        }
    }
}

/// The next word of the words the code stored for a site.
fn word(next: &mut impl Iterator<Item = u64>) -> u64 {
    next.next().expect("the code stores the words of its site")
}

/// The children of a site, from its words in order (see `ChildSite`): an element is moved in, and each closure is owned by
/// the region it makes.
fn build_children(sites: &[ChildSite], next: &mut impl Iterator<Item = u64>) -> Vec<Owned> {
    let mut out = Vec::with_capacity(sites.len());
    for site in sites {
        let child = match site {
            ChildSite::One => Owned::new(vec![word(next)], kachel_rt::type_info(&Ty::Element)),
            ChildSite::Select { branches, span } => {
                let select = NodeId::from_word(word(next));
                let mut closures = Vec::with_capacity(branches.len());
                for info in branches {
                    closures.push(Owned::new(vec![word(next)], info));
                }
                nodes::region_words(Region::Select { select, branches: closures, span: *span })
            }
            ChildSite::Each { key, body, key_span, span } => {
                let items = NodeId::from_word(word(next));
                let key = Owned::new(vec![word(next)], key);
                let body = Owned::new(vec![word(next)], body);
                nodes::region_words(Region::Each { items, key, body, key_span: *key_span, span: *span })
            }
        };
        out.push(child);
    }
    out
}
