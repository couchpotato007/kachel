//! The state the compiled code shares with Rust, and the helpers it calls (ADR 0039).
//!
//! Compiled code receives a pointer to a `JitCtx` as its hidden first argument. It reads `panicking` at offset 0 after
//! every call and reads the global values through `globals`. A panic is recorded by `kachel_jit_panic`, and every caller
//! on the way out adds its frame by `kachel_jit_push_frame`, so the stack of a panic is built exactly as the
//! interpreter builds it (`kachel_ir::Panic`).

use kachel_diag::Span;
use kachel_ir::{Frame, Panic, SessionState};
use kachel_rt::{value_ops, Owned, RtCtx, Step, TypeInfo};

use std::io::Write;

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

/// The tables of one compiled program. The code refers to them by index.
#[derive(Default)]
pub(crate) struct Tables {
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
    /// the code runs without a session (`Compiled::run`).
    pub state: *mut SessionState,
}

impl<'a> JitCtx<'a> {
    /// A context with no panic pending and no call active.
    pub(crate) fn new(
        tables: *const Tables,
        globals: *mut i64,
        out: &'a mut dyn Write,
        plus_one: bool,
        state: *mut SessionState,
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
        stack: vec![Frame {
            function: site.function.clone(),
            file: site.file.clone(),
            span,
        }],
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
        panic.stack.push(Frame {
            function: site.function.clone(),
            file: site.file.clone(),
            span,
        });
        return;
    }
    let raised = ctx.rt.panic.take().expect("a native that returns PANIC has set its panic");
    ctx.pending = Some(Panic {
        code: raised.code,
        message: raised.message,
        file: site.file.clone(),
        span,
        stack: vec![Frame {
            function: site.function.clone(),
            file: site.file.clone(),
            span,
        }],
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
    panic.stack.push(Frame {
        function: site.function.clone(),
        file: site.file.clone(),
        span: site.span,
    });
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
    let _ = writeln!(ctx.out, "{shown}");
}

/// `print` of a bool (0 or 1): `true` or `false` and a line break, as the interpreter writes it.
pub(crate) extern "C" fn kachel_jit_print_bool(ctx: *mut u8, value: i8) {
    // SAFETY: as in `kachel_jit_panic`.
    let ctx = unsafe { context(ctx) };
    let _ = writeln!(ctx.out, "{}", value != 0);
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
    let _ = writeln!(ctx.out, "{}", value_ops::show(info.ty(), words));
}

/// The `n` words at `words`, which the compiled code stored in a stack slot for the call (none when `n` is 0).
///
/// # Safety
/// `words` must point to `n` readable words, or `n` must be 0.
unsafe fn words_of<'a>(words: *const u64, n: usize) -> &'a [u64] {
    if n == 0 {
        &[]
    } else {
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

/// Makes the closure object of site `site`: its environment is the `env` words (owned by the object: the code retained
/// them), its code word is `entry` and its instance word is `adapter` (ADR 0036, Part B). Returns the object, owned by
/// the caller.
pub(crate) extern "C" fn kachel_jit_closure_new(ctx: *mut u8, site: u32, env: *const u64, entry: *const u8, adapter: *const u8) -> u64 {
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

/// `==` of two values of the type `info` whose words are at `a` and `b` (both borrowed): 1 when equal, else 0.
pub(crate) extern "C" fn kachel_jit_equal_words(info: *const TypeInfo, a: *const u64, b: *const u64) -> i8 {
    // SAFETY: `info` is an interned type of the run; the words are stored in stack slots of the caller for this call.
    let info = unsafe { &*info };
    let n = info.layout().words();
    let (a, b) = unsafe { (words_of(a, n), words_of(b, n)) };
    i8::from(value_ops::eq(info.ty(), a, b))
}

/// The order of two values of the type `info` whose words are at `a` and `b` (both borrowed): -1, 0 or 1.
pub(crate) extern "C" fn kachel_jit_order_words(info: *const TypeInfo, a: *const u64, b: *const u64) -> i8 {
    // SAFETY: as in `kachel_jit_equal_words`.
    let info = unsafe { &*info };
    let n = info.layout().words();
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
    let array = unsafe {
        if kachel_rt::array_len(array) == 0 && kachel_rt::descriptor_of(array).masks()[0].as_slice() != elem.layout().ptrs() {
            let fresh = kachel_rt::array_new(elem.ty().clone(), elem.layout().ptrs().to_vec(), 0, Vec::new());
            kachel_rt::release(array);
            fresh
        } else {
            array
        }
    };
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
pub(crate) extern "C" fn kachel_jit_update(ctx: *mut u8, site: u32, root: *mut u64, indexes: *const i64, value: *const u64) -> i32 {
    // SAFETY: as in `kachel_jit_panic`. The tables outlive the run, so the reference is taken apart from the context.
    let ctx = unsafe { context(ctx) };
    let tables: &Tables = ctx.tables();
    let site = &tables.updates[site as usize];
    let root_words = unsafe { words_of(root, site.root.layout().words()) }.to_vec();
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
pub(crate) extern "C" fn kachel_jit_map_item(key: *const TypeInfo, value: *const TypeInfo, map: u64, n: i64, out: *mut u64) {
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
