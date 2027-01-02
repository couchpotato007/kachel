//! The Cranelift JIT of Kachel (ADR 0035, ADR 0039). It compiles the mono IR of `kachel_ir::MonoProgram` (ADR 0044) to
//! machine code and runs it. A program, or a construct, outside the supported subset is refused with `JitError::Unsupported` before
//! anything runs: compilation covers everything reached from the initializers and the entry, and only then does code run.
//!
//! Crate layout: `lower` turns IR into Cranelift IR (one function at a time, with the entry shims), `runtime` holds the
//! context and the helpers the code calls. Kachel functions use the `tail` calling convention and take the context as
//! their first argument; Rust calls them only through the SystemV shims generated for each entry point.

mod change;
mod keys;
mod lower;
pub mod pending;
pub use change::{change_session, plan_change, ChangePlan, Unmatched};
mod perf_map;
mod rc;
mod runtime;
mod unit;

use kachel_diag::Span;
use kachel_ir::services::ServiceHost;
use kachel_ir::signal::Host;
use kachel_ir::{Evaluator, FnId, MonoProgram, Owned, Panic, Parts, Program, SessionState, Ty, MONO_COMPONENT_BASE};
use keys::closure_word;
use lower::{CachedFn, Entry};
use runtime::{JitCtx, Tables};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use unit::CodeUnit;

/// Why the JIT did not run a program: a runtime panic of the program, or a construct it does not compile yet.
#[derive(Debug)]
pub enum JitError {
    Panic(Panic),
    /// The compile was cancelled before its end (see `pending::Pending::cancel`).
    Cancelled,
    /// `what` names the construct; `file` and `span` locate it.
    Unsupported {
        what: String,
        file: String,
        span: Span,
    },
}

/// Runs the entry `entry` (a function given to `monomorphize`, a test or `main`) after the initializers of the top-level
/// lets: the JIT counterpart of `kachel_ir::run`.
pub fn run_entry(mono: &MonoProgram, entry: FnId, out: &mut dyn Write) -> Result<(), JitError> {
    let compiled = Compiled::compile(mono)?;
    compiled.run(entry, out).map_err(JitError::Panic)
}

/// A compiled Kachel function as `dump_clif` returns it: its name as panic stack frames show it, and its Cranelift IR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClifFunction {
    pub name: String,
    /// The Cranelift IR text of the function, as Cranelift prints it before it is compiled.
    pub clif: String,
}

/// The Cranelift IR of the program, for `kachel dump` (ADR 0041). It compiles what `Compiled::compile` compiles (the
/// initializers and the functions they reach) and returns each compiled Kachel function, in the order the JIT compiles
/// them. The shims are not included. Nothing runs.
pub fn dump_clif(mono: &MonoProgram) -> Result<Vec<ClifFunction>, JitError> {
    let product = lower::compile(mono, &mut JitCache::default(), false, true)?;
    Ok(product.clif.into_iter().map(|(name, clif)| ClifFunction { name, clif }).collect())
}

/// One instance of the mono program as `kachel dump --stage=low` shows it (ADR 0054, point 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LowInstance {
    /// The source function of the instance, as the mono dump names it (`--function` filters by it).
    pub function: String,
    /// The name of the instance, with its type arguments.
    pub name: String,
    /// The slots of the parameters, in order.
    pub params: Vec<usize>,
    /// The parameters the function borrows (a subset of `params`): the caller keeps their references (ADR 0054, point 4).
    /// The other parameters are owned, uncounted ones included.
    pub borrowed: Vec<usize>,
    /// The slots the frame owns, released when the function leaves.
    pub drops: Vec<usize>,
    /// The body with the reference counts: `dup sN`, `move sN` or `borrow sN` at each read of a local, `reuse` at a record
    /// update whose base is reused when unshared, `tail` at a tail call, and `tail call` at a tail call that the lowering
    /// makes an ordinary call (it passes a borrowed parameter a value the frame releases).
    pub body: Vec<String>,
}

/// The instances of the mono program with their reference counts (`kachel dump --stage=low`, ADR 0054). Nothing is
/// compiled or run: the plan of each instance is computed from its body (`rc::RcPlan`).
pub fn dump_low(mono: &MonoProgram) -> Vec<LowInstance> {
    use kachel_ir::{Expr, ExprKind};
    let sigs = lower::borrow_table(mono);
    mono.instances
        .iter()
        .enumerate()
        .map(|(index, instance)| {
            let func = &instance.func;
            let borrowed_params = &sigs[index];
            let plan = rc::RcPlan::for_body_with(&func.body, func.slots, func.params, &func.captures, borrowed_params, &sigs, &lower::reuse_shape(mono));
            let is_borrowed_param = |slot: usize| slot < func.params && borrowed_params.get(slot) == Some(&true);
            let note = |e: &Expr| -> Option<String> {
                match &e.kind {
                    ExprKind::Local(slot) => Some(match plan.read(e) {
                        rc::Read::Dup => format!("dup s{slot}"),
                        rc::Read::Move => format!("move s{slot}"),
                        rc::Read::Borrow => format!("borrow s{slot}"),
                    }),
                    // A tail call of a Kachel function whose borrowed parameter gets a value the frame releases is an
                    // ordinary call (`lower::direct_call`); any other is a jump.
                    ExprKind::Call { callee, args, tail: true } => {
                        let fallback = match callee.kind {
                            ExprKind::Instance(callee) if !mono.instances[callee].func.file.is_empty() => {
                                args.iter().enumerate().any(|(i, arg)| {
                                    let borrowed = sigs[callee].get(i) == Some(&true);
                                    let kept = matches!(arg.kind, ExprKind::Local(slot) if is_borrowed_param(slot) && plan.read(arg) == rc::Read::Borrow);
                                    borrowed && !kept
                                })
                            }
                            _ => false,
                        };
                        Some(if fallback { "tail call" } else { "tail" }.to_string())
                    }
                    ExprKind::RecordUpdate { base, .. } => {
                        let owned_base = match base.kind {
                            ExprKind::Local(_) => plan.read(base) == rc::Read::Move,
                            _ => true,
                        };
                        let boxed = lower::is_boxed(&base.ty, &func.file, &e.span).unwrap_or(false);
                        (owned_base && boxed).then(|| "reuse".to_string())
                    }
                    // A reuse arm (ADR 0054, 67-D point 3) takes its scrutinee apart, and builds its constructor in it.
                    ExprKind::Match { scrutinee, arms } => match scrutinee.kind {
                        ExprKind::Local(slot) if plan.has_reuse_arm(arms) => Some(format!("drop_reuse s{slot}")),
                        _ => None,
                    },
                    ExprKind::Variant { .. } | ExprKind::Record(_) | ExprKind::Tuple(_) if plan.is_reuse_ctor(e) => Some("reuse".to_string()),
                    _ => None,
                }
            };
            LowInstance {
                function: func.name.clone(),
                name: instance.name.clone(),
                params: (0..func.params).collect(),
                borrowed: (0..func.params).filter(|slot| borrowed_params.get(*slot) == Some(&true)).collect(),
                drops: plan.owned_slots().to_vec(),
                body: kachel_ir::body_lines_with(&func.body, &note),
            }
        })
        .collect()
}

/// What a closure entry of a compilation is: a lambda or a function item of a mono instance (by its function and type
/// arguments), or a built-in used as a value with the type it is used at, as text.
#[derive(Clone, Debug, PartialEq)]
pub enum EntryKey {
    Instance { function: FnId, type_args: Vec<Ty>, lambda: bool },
    Builtin(String),
}

/// A closure entry of a compilation, for the change of a running shell (ADR 0110, #277): the words a closure object of it has
/// (the function word, the code and the adapter, which are addresses in the compiled code) and the parts of its environment.
#[derive(Clone, Debug)]
pub struct ClosureEntry {
    pub key: EntryKey,
    pub function_word: u64,
    pub code: usize,
    pub adapter: usize,
    pub env: Vec<kachel_rt::Part>,
}

impl ClosureEntry {
    /// Whether both entries are of the same code: the same built-in at the same type, or the same instance by its content
    /// (the function word), as a lambda or as a function item. The number of a function is not compared: it is of one
    /// program, and the cache keeps the entries of several.
    fn same_code(&self, other: &ClosureEntry) -> bool {
        match (&self.key, &other.key) {
            (EntryKey::Builtin(a), EntryKey::Builtin(b)) => a == b,
            (EntryKey::Instance { lambda: a, .. }, EntryKey::Instance { lambda: b, .. }) => {
                a == b && self.function_word == other.function_word
            }
            _ => false,
        }
    }
}

/// The closure entries of the cache that `mono` has, named by its functions and type arguments (#314). A cached entry may
/// come from the compilation of an earlier program, in which a function had another number: a reload that adds a function
/// or a package moves the numbers. The function word is made of the content, so it finds the instances of this program;
/// instances with the same content share an entry's code and each gets its own entry.
fn closures_of_program(
    cached: &[(Weak<CodeUnit>, ClosureEntry)],
    mono: &MonoProgram,
    keys: &[u64],
) -> Vec<ClosureEntry> {
    let mut instances: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, key) in keys.iter().enumerate() {
        instances.entry(closure_word(*key)).or_default().push(i);
    }
    let mut table = Vec::new();
    for (_, entry) in cached {
        let EntryKey::Instance { lambda, .. } = entry.key else {
            table.push(entry.clone());
            continue;
        };
        for instance in instances.get(&entry.function_word).into_iter().flatten().filter_map(|&i| mono.instances.get(i))
        {
            let key = EntryKey::Instance { function: instance.function, type_args: instance.type_args.clone(), lambda };
            table.push(ClosureEntry { key, ..entry.clone() });
        }
    }
    table
}

/// A compiled program: the initializers and every function reached from them and from the entries of the mono program.
pub struct Compiled {
    /// The closure entries of this compilation, if it asked for them (`compile_session_with_table`); empty otherwise.
    closure_table: Vec<ClosureEntry>,
    /// The component instances of the compilation: (function, type arguments, mono index), for the change (ADR 0110, #277).
    component_keys: Vec<(FnId, Vec<Ty>, usize)>,
    /// The unit of this compilation, which owns its machine code. The shims below point into it, and the units it calls
    /// are kept alive by it (`CodeUnit::_deps`).
    _unit: Arc<CodeUnit>,
    /// The units the cache has made, weakly (`JitCache::live_units`), shared with the cache: a closure finds the unit of
    /// its code here (`unit_defining`).
    units: Rc<RefCell<Vec<Weak<CodeUnit>>>>,
    /// The tables the code refers to. The cache shares them: the code of a cached instance refers to their indices.
    tables: Rc<RefCell<Tables>>,
    /// The instances the last compilation compiled, not the cached ones.
    compiled_instances: usize,
    /// The layout of the globals array (`lower::GlobalLayout`): its size in words, and the first word of each global.
    global_words: usize,
    global_base: Vec<usize>,
    /// The initializers that run, in order: (global index, the entry shim of the function that computes it).
    inits: Vec<(usize, *const u8)>,
    /// The entry point of each entry given to `compile`, by function.
    shims: HashMap<FnId, Entry>,
    /// The entry point of each component instance of the program, by instance (`MonoProgram::component_instances`).
    instance_shims: HashMap<usize, Entry>,
    /// The test-only fault switch of `KACHEL_JIT_FAULT=print_plus_one` (see `runtime::JitCtx::plus_one`), read at compile time.
    /// The other test-only values of `KACHEL_JIT_FAULT` are read where they act: `panic_compile` makes the compile of a
    /// running shell panic (E0026, `pending::compile_here`), and `unmatched_change` makes the change of a running shell refuse
    /// with W0025 (`kachel-cli`). `KACHEL_CHANGE_AT` picks the moment of that change (`kachel-cli`, `ChangeAt`).
    plus_one: bool,
    /// The words of the globals that hold reference-counted objects: the run releases them when it ends.
    counted_globals: Vec<usize>,
    /// The enums of the program, installed on the thread that runs the code (the runtime's layouts need them there).
    enums: Vec<kachel_ir::EnumDef>,
    /// The program function of each instance, by its closure word (`keys::closure_word`): a closure object of compiled code
    /// keeps that word, not the function (see `JitEvaluator::function_of`).
    functions: HashMap<u64, FnId>,
}

/// The program function of each instance of `mono`, by the closure word of its key (`keys`, by instance).
fn closure_functions(mono: &MonoProgram, keys: &[u64]) -> HashMap<u64, FnId> {
    mono.instances.iter().zip(keys).map(|(instance, key)| (closure_word(*key), instance.function)).collect()
}

/// The compiled code that outlives one compilation (ADR 0044, Part B): the code of each instance by its key, the tables
/// that code refers to, and the modules that own the code. A run keeps one cache across its compilations (hot reload,
/// M3-21, keeps it across reloads).
#[derive(Default)]
pub struct JitCache {
    pub(crate) tables: Rc<RefCell<Tables>>,
    pub(crate) code: HashMap<u64, CachedFn>,
    /// The first word of each global the code was compiled with: cached code reads the globals at these words.
    pub(crate) globals: Vec<usize>,
    /// The units the cache's compilations made (weak): a unit lives while the cache entries, a `Compiled` or a pin hold it.
    units: Rc<RefCell<Vec<Weak<CodeUnit>>>>,
    /// The closure entries of the code the cache keeps, with the unit that owns each (ADR 0110, #282, point 1).
    closures: Vec<(Weak<CodeUnit>, ClosureEntry)>,
}

impl JitCache {
    /// Whether no `Compiled` (or other holder) shares the `Rc`s of this cache. A cache that is shared must not move to
    /// another thread (see `pending::Pending::start`).
    pub fn is_unshared(&self) -> bool {
        Rc::strong_count(&self.tables) == 1 && Rc::strong_count(&self.units) == 1
    }

    /// The number of code units that are still alive: those of the cache, of the compiled programs and of the pinned
    /// closures (ADR 0053, points 6 and 7).
    pub fn live_units(&self) -> usize {
        self.units.borrow().iter().filter(|unit| unit.strong_count() > 0).count()
    }
}

/// The unit that owns the code at `address`, among the units of `units` that are alive.
fn unit_defining(units: &RefCell<Vec<Weak<CodeUnit>>>, address: usize) -> Option<Arc<CodeUnit>> {
    units.borrow().iter().filter_map(Weak::upgrade).find(|unit| unit.defines_closure(address))
}

impl Compiled {
    /// Compiles everything reached from the initializers and the entries of `mono`, for a run without a session: a service
    /// (time, processes, niri, shell) is refused with E0017. Nothing runs here.
    pub fn compile(mono: &MonoProgram) -> Result<Compiled, JitError> {
        Compiled::compile_in(mono, &mut JitCache::default(), false)
    }

    /// Compiles `mono` for a session (`JitEvaluator`, ADR 0049): the services are compiled too.
    pub fn compile_session(mono: &MonoProgram) -> Result<Compiled, JitError> {
        Compiled::compile_in(mono, &mut JitCache::default(), true)
    }

    /// Compiles `mono` for a session like `compile_session`, with `cache`: a reload of a session compiles only the instances
    /// the cache does not have (ADR 0053, point 5). The number of instances compiled is `compiled_instances`.
    pub fn compile_session_with(mono: &MonoProgram, cache: &mut JitCache) -> Result<Compiled, JitError> {
        Compiled::compile_in(mono, cache, true)
    }

    /// Compiles like `compile`, with `cache`: an instance whose key the cache has (ADR 0044, Part B) is not compiled
    /// again, and the instances compiled here are added to the cache.
    pub fn compile_with(mono: &MonoProgram, cache: &mut JitCache) -> Result<Compiled, JitError> {
        Compiled::compile_in(mono, cache, false)
    }

    /// Compiles `mono` for a session like `compile_session_with`, and keeps the closure entries of the compilation (see
    /// `closure_table`): only a running shell that changes to compiled code asks for them.
    pub fn compile_session_with_table(mono: &MonoProgram, cache: &mut JitCache) -> Result<Compiled, JitError> {
        Compiled::compile_in_with(mono, cache, true, true)
    }

    /// The closure entries of this compilation, if it was compiled with `compile_session_with_table`; empty otherwise.
    pub fn closure_table(&self) -> &[ClosureEntry] {
        &self.closure_table
    }

    fn compile_in(mono: &MonoProgram, cache: &mut JitCache, session: bool) -> Result<Compiled, JitError> {
        Compiled::compile_in_with(mono, cache, session, false)
    }

    fn compile_in_with(
        mono: &MonoProgram,
        cache: &mut JitCache,
        session: bool,
        table: bool,
    ) -> Result<Compiled, JitError> {
        let product = lower::compile(mono, cache, session, false)?;
        let fresh = product.closure_table;
        // An interpreter call site is in the unit, or in a unit it calls (ADR 0050).
        let interp = product.interp || product.deps.iter().any(|dep| dep.interp);
        let unit = Arc::new(CodeUnit::new(
            product.module,
            product.closures,
            product.globals.base.clone(),
            interp,
            product.deps,
        ));
        for (key, addr, signature, borrowed) in product.compiled {
            cache.code.insert(key, CachedFn { addr, signature, unit: Arc::clone(&unit), borrowed });
        }
        // The closure entries of the code the cache keeps (ADR 0110, #282, point 1): a compile whose code comes from the cache
        // still lists the closures of that code. An entry lives with its unit, and a new entry replaces the old one of its code. Code that
        // this program does not have is not in the cache any more, so its entries go too.
        let words: std::collections::HashSet<u64> = product.keys.iter().map(|key| closure_word(*key)).collect();
        let live: std::collections::HashSet<*const CodeUnit> =
            cache.code.values().map(|c| Arc::as_ptr(&c.unit)).collect();
        cache.closures.retain(|(owner, entry)| {
            owner.upgrade().is_some_and(|u| live.contains(&Arc::as_ptr(&u)))
                && (matches!(entry.key, EntryKey::Builtin(_)) || words.contains(&entry.function_word))
                && !fresh.iter().any(|f| f.same_code(entry))
        });
        let owner = Arc::downgrade(&unit);
        cache.closures.extend(fresh.into_iter().map(|entry| (owner.clone(), entry)));
        let closure_table = if table { closures_of_program(&cache.closures, mono, &product.keys) } else { Vec::new() };
        {
            let mut units = cache.units.borrow_mut();
            units.retain(|weak| weak.strong_count() > 0);
            units.push(Arc::downgrade(&unit));
        }
        let component_keys = mono
            .component_instances
            .iter()
            .filter_map(|&i| mono.instances.get(i).map(|m| (m.function, m.type_args.clone(), i)))
            .collect();
        Ok(Compiled {
            closure_table,
            component_keys,
            counted_globals: product.globals.counted,
            _unit: unit,
            units: Rc::clone(&cache.units),
            tables: Rc::clone(&cache.tables),
            compiled_instances: product.compiled_instances,
            global_words: product.globals.words,
            global_base: product.globals.base,
            inits: product.inits,
            shims: product.shims,
            instance_shims: product.instance_shims,
            plus_one: std::env::var("KACHEL_JIT_FAULT").is_ok_and(|fault| fault == "print_plus_one"),
            enums: mono.enums.clone(),
            functions: closure_functions(mono, &product.keys),
        })
    }

    /// The number of instances the compilation of this program compiled: its functions and lambdas, not the cached ones.
    pub fn compiled_instances(&self) -> usize {
        self.compiled_instances
    }

    /// Pins each closure object reachable from `words` (a value of the type `info`) to the unit of its code, unless it is
    /// pinned already (ADR 0053, point 7): the code stays alive while the closure does. The closures of a value that is
    /// carried to the next generation are pinned here, before the generation's runtime is dropped.
    pub(crate) fn pin_closures(&self, words: &[u64], info: &kachel_rt::TypeInfo) {
        // SAFETY: `words` are the words of a live value of `info` (the caller holds it), so the closures are live.
        unsafe {
            kachel_rt::for_each_closure(words, info, |closure| {
                if kachel_rt::closure_pinned(closure) {
                    return;
                }
                // SAFETY: `closure` is a live closure object reached from the value.
                let code = kachel_rt::closure_code(closure) as usize;
                let unit = unit_defining(&self.units, code).expect("a closure's code is in a unit of its compilations");
                kachel_rt::closure_pin(closure, Box::new(unit));
            });
        }
    }

    /// Whether the value `words` of the type `info` can be adopted by this program (ADR 0053, point 8): each closure it
    /// reaches has code that was compiled with this program's globals layout, and no interpreter call site.
    pub(crate) fn can_adopt(&self, words: &[u64], info: &kachel_rt::TypeInfo) -> bool {
        let mut adoptable = true;
        // SAFETY: `words` are the words of a live value of `info` (the caller holds it), so the closures are live.
        unsafe {
            kachel_rt::for_each_closure(words, info, |closure| {
                // SAFETY: `closure` is a live closure object reached from the value.
                let code = kachel_rt::closure_code(closure) as usize;
                adoptable &= match unit_defining(&self.units, code) {
                    Some(unit) => !unit.interp && unit.globals == self.global_base,
                    None => false,
                };
            });
        }
        adoptable
    }

    /// Runs the initializers, then the entry `entry` (one of the entries given to `compile`), writing the program output
    /// to `out`. Each run starts with fresh globals.
    pub fn run(&self, entry: FnId, out: &mut dyn Write) -> Result<(), Panic> {
        // Program code runs on its own stack, large enough for MAX_DEPTH frames (ADR 0035, point 7).
        on_program_stack(|| self.run_here(entry, out)).map_err(kachel_ir::shorten_overflow)
    }

    /// `run`, on the thread that calls it.
    fn run_here(&self, entry: FnId, out: &mut dyn Write) -> Result<(), Panic> {
        kachel_ir::install_enum_defs(&self.enums);
        let mut globals = vec![0i64; self.global_words];
        let globals_ptr = globals.as_mut_ptr();
        let mut ctx = JitCtx::new(self.tables.as_ptr(), globals_ptr, out, self.plus_one, std::ptr::null_mut(), None);
        let outcome = self
            .initialize(&mut ctx, globals_ptr)
            .and_then(|()| self.call_entry(&mut ctx, self.entry(entry), &[]).map(|_| ()));
        // The globals own their strings and function values, so the run releases them when it ends, however it ends.
        self.release_globals(globals_ptr);
        outcome
    }

    /// The entry point of `func`, one of the entries given to `compile`.
    fn entry(&self, func: FnId) -> &Entry {
        self.shims.get(&func).expect("the function was given to compile as an entry")
    }

    /// The entry point of component instance `instance` of the program (see `instance_shims`).
    fn instance_entry(&self, instance: usize) -> &Entry {
        self.instance_shims.get(&instance).expect("the instance is a component instance of the program")
    }

    /// Runs the initializers in order, each into its global (a global whose initializer did not run holds 0). The first
    /// panic ends them.
    fn initialize(&self, ctx: &mut JitCtx<'_>, globals: *mut i64) -> Result<(), Panic> {
        for (global, shim) in &self.inits {
            // The shim stores the value's words where the global lives (`GlobalLayout`), even when it panics: the words
            // of a panic are dummies, and a counted one is released when the globals are.
            // SAFETY: the global's words are inside the globals array, which outlives the run.
            let at = unsafe { globals.add(self.global_base[*global]) };
            call_shim(*shim, ctx, std::ptr::null(), at.cast());
            if ctx.rt.panicking != 0 {
                return Err(ctx.take_panic());
            }
        }
        Ok(())
    }

    /// Calls the entry `entry` with the words of its arguments (borrowed), and gives back the words of its value.
    fn call_entry(&self, ctx: &mut JitCtx<'_>, entry: &Entry, args: &[u64]) -> Result<Vec<u64>, Panic> {
        debug_assert_eq!(args.len(), entry.arg_words, "the arguments are the words of the entry's parameters");
        let mut out = vec![0u64; entry.ret_words];
        call_shim(entry.shim, ctx, args.as_ptr(), out.as_mut_ptr());
        if ctx.rt.panicking != 0 {
            return Err(ctx.take_panic());
        }
        Ok(out)
    }

    /// Releases the counted words of the globals: they own their strings and function values (a counted word holds the one
    /// reference the run or the session owns).
    fn release_globals(&self, globals: *mut i64) {
        for &word in &self.counted_globals {
            // SAFETY: as in `initialize`.
            let value = unsafe { *globals.add(word) } as u64;
            if value != 0 {
                // SAFETY: the word holds the reference that the run or the session owns.
                unsafe { kachel_rt::release(value) };
            }
        }
    }
}

/// The stack of a thread that runs program code (ADR 0035, point 7). The CLI runs a whole runtime on a thread of this size
/// for both backends (ADR 0049), so that a session of either backend has the frames of `MAX_DEPTH`. It is the stack of the
/// interpreter too (512 MiB): a dynamic function that the JIT runs on the interpreter (ADR 0050, Amendment) needs the
/// interpreter's frames under the compiled ones, which 64 MiB did not hold at 19000 frames. The stack is reserved, and the
/// OS commits what is used.
pub const PROGRAM_STACK: usize = 512 << 20;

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

/// The address of the context as the code and the helpers see it (the first field of `JitCtx` is the `RtCtx`).
fn ctx_ptr(ctx: &mut JitCtx<'_>) -> *mut u8 {
    ctx as *mut JitCtx<'_> as *mut u8
}

/// Calls the entry shim `shim` with the context, the words of the arguments (`args`, borrowed) and the room `out` for the
/// words of the value. The shim stores the value's words at `out`.
fn call_shim(shim: *const u8, ctx: &mut JitCtx<'_>, args: *const u64, out: *mut u64) {
    // SAFETY: `shim` is the address of a function the module compiled with this signature (see `lower::shim`); `args`
    // has the words of its parameters, and `out` has room for the words of its value.
    let function: extern "C" fn(*mut u8, *const u64, *mut u64) = unsafe { std::mem::transmute(shim) };
    function(ctx_ptr(ctx), args, out)
}

/// The words of the arguments, in order (borrowed: the callee retains the counted ones it takes).
fn words_of(args: &[Owned]) -> Vec<u64> {
    args.iter().flat_map(|arg| arg.words().iter().copied()).collect()
}

/// Calls the closure object `closure` through its adapter (ADR 0044, Part B) with the words of its arguments (borrowed),
/// and gives back the `ret_words` words of its value. A panic of the closure is pending in the context.
fn call_adapter(ctx: &mut JitCtx<'_>, closure: u64, args: &[u64], ret_words: usize) -> Result<Vec<u64>, Panic> {
    // SAFETY: the instance word of a closure object of compiled code is the address of its adapter (`kachel_jit_closure_new`),
    // which has this signature (`lower::adapter`).
    let adapter: extern "C" fn(*mut u8, u64, *const u64, *mut u64) -> u32 =
        // SAFETY: the instance word of the closure is the adapter's address, with the signature of `lower::adapter`.
        unsafe { std::mem::transmute(kachel_rt::closure_instance(closure) as *const u8) };
    let mut out = vec![0u64; ret_words];
    adapter(ctx_ptr(ctx), closure, args.as_ptr(), out.as_mut_ptr());
    if ctx.rt.panicking != 0 {
        return Err(ctx.take_panic());
    }
    Ok(out)
}

/// The JIT as the evaluator of a session (ADR 0049). It holds the compiled program and what its runs keep between calls:
/// the globals, the context that the code is given (one for the whole session), and the state of the session.
pub struct JitEvaluator<'a> {
    compiled: Compiled,
    /// The state of the session. Boxed: the context points to it, and the box keeps it in place when the evaluator moves.
    state: Box<SessionState>,
    /// After a change (`from_parts`): the mono index of each component instance the interpreter made, by its interned id
    /// (below `MONO_COMPONENT_BASE`). `None` for a session that was compiled from the start: it has no interned ids.
    instances: Option<std::collections::HashMap<usize, usize>>,
    /// The values of the top-level lets, as the words of the globals (`lower::GlobalLayout`).
    globals: Box<[i64]>,
    /// The context of the session. Boxed for the same reason as `state`.
    ctx: Box<JitCtx<'a>>,
}

impl<'a> JitEvaluator<'a> {
    /// The evaluator of a session with `state` that runs `compiled` (of `compile_session`) for `program`, with the program
    /// output going to `out`. The enums of the program are installed on this thread, where the session runs. Nothing runs
    /// here: the session sets the top-level lets (`Evaluator::run_initializers`).
    pub fn new(
        compiled: Compiled,
        program: &'a Program,
        out: &'a mut dyn Write,
        state: SessionState,
    ) -> JitEvaluator<'a> {
        kachel_ir::install_enum_defs(&compiled.enums);
        let mut state = Box::new(state);
        let mut globals = vec![0i64; compiled.global_words].into_boxed_slice();
        let ctx = Box::new(JitCtx::new(
            compiled.tables.as_ptr(),
            globals.as_mut_ptr(),
            out,
            compiled.plus_one,
            &mut *state,
            Some(program),
        ));
        JitEvaluator { compiled, state, globals, ctx, instances: None }
    }

    /// Runs `work` with the compiled program, the context and the globals. The code runs on the calling thread: the
    /// runtime keeps its live-object count and its enum layouts per thread (`kachel_rt`), so the objects a session makes
    /// must be freed on the thread that made them. That thread is the one that made the evaluator.
    fn with_code<T>(&mut self, work: impl FnOnce(&Compiled, &mut JitCtx<'a>, *mut i64) -> T) -> T {
        let JitEvaluator { compiled, globals, ctx, .. } = self;
        work(compiled, ctx, globals.as_mut_ptr())
    }
}

impl<'a> ServiceHost for JitEvaluator<'a> {
    fn state(&self) -> &SessionState {
        &self.state
    }

    fn state_mut(&mut self) -> &mut SessionState {
        &mut self.state
    }

    fn call_closure(&mut self, f: &Owned, args: Vec<Owned>, _span: Span) -> Result<Owned, Panic> {
        // The closure is called where the caller is not in the program (the UI, a binding), so a panic gets no frame of
        // the caller: the stack starts in the closure, as it does on the interpreter.
        let closure = f.words()[0];
        let ret = match f.info().ty() {
            Ty::Fn(_, ret) => (**ret).clone(),
            other => unreachable!("a closure value has a function type, not {other}"),
        };
        let words = words_of(&args);
        let ret_words = lower::word_count(&ret);
        let result = self.with_code(|_, ctx, _| call_adapter(ctx, closure, &words, ret_words))?;
        Ok(Owned::new(result, kachel_rt::type_info(&ret)))
    }
}

impl<'a> Evaluator<'a> for JitEvaluator<'a> {
    // Until the change in place (ADR 0110, #277) is built here, a compiled session is not changed.
    fn globals_view(&self) -> Option<&[Option<Owned>]> {
        None
    }

    fn into_parts(self: Box<Self>) -> Result<Parts<'a>, Box<dyn Evaluator<'a> + 'a>> {
        Err(self)
    }

    fn hold_code(&self, value: &Owned) {
        self.compiled.pin_closures(value.words(), value.info());
    }

    fn can_adopt(&self, value: &Owned) -> bool {
        self.compiled.can_adopt(value.words(), value.info())
    }

    fn run_initializers(&mut self) -> Result<(), Panic> {
        self.with_code(|compiled, ctx, globals| compiled.initialize(ctx, globals))
    }

    fn call_function(&mut self, func: FnId, args: Vec<Owned>) -> Result<Owned, Panic> {
        let entry = self.compiled.entry(func).clone();
        let words = words_of(&args);
        let result = self.with_code(|compiled, ctx, _| compiled.call_entry(ctx, &entry, &words))?;
        Ok(Owned::new(result, kachel_rt::type_info(&entry.ret)))
    }

    fn call_instance(&mut self, instance: usize, args: Vec<Owned>) -> Result<Owned, Panic> {
        // A compiled program names its instances by mono index plus `MONO_COMPONENT_BASE`; the interpreter's ids are below
        // the base and are translated by the map of the change (`instances`). Neither kind is ever a mono index alone.
        let mono = match instance.checked_sub(MONO_COMPONENT_BASE) {
            Some(mono) if self.compiled.component_keys.iter().any(|(_, _, m)| *m == mono) => Some(mono),
            Some(_) => None,
            None => self.instances.as_ref().and_then(|map| map.get(&instance).copied()),
        };
        let Some(instance) = mono else {
            let text = format!("component instance {instance} is not an instance of the compiled program");
            return Err(pending::internal_panic(text));
        };
        let entry = self.compiled.instance_entry(instance).clone();
        let words = words_of(&args);
        let result = self.with_code(|compiled, ctx, _| compiled.call_entry(ctx, &entry, &words))?;
        Ok(Owned::new(result, kachel_rt::type_info(&entry.ret)))
    }

    fn flush_output(&mut self) {
        let _ = self.ctx.out.flush();
    }

    fn function_of(&self, f: &Owned) -> Option<FnId> {
        if !matches!(f.info().ty(), Ty::Fn(..)) {
            return None;
        }
        // SAFETY: a function word is a live closure object that `f` keeps alive.
        let word = unsafe { kachel_rt::closure_func(f.words()[0]) };
        self.compiled.functions.get(&word).copied()
    }
}

impl Host<Owned, Panic> for JitEvaluator<'_> {
    fn run_thunk(&mut self, thunk: &Owned, span: Span) -> Result<Owned, Panic> {
        self.call_closure(thunk, Vec::new(), span)
    }

    fn run_thunk_in(&mut self, owner: usize, thunk: &Owned, span: Span) -> Result<Owned, Panic> {
        let saved = self.state.replace_owner(owner);
        let result = self.run_thunk(thunk, span);
        self.state.replace_owner(saved);
        result
    }
}

impl Drop for JitEvaluator<'_> {
    fn drop(&mut self) {
        // The globals own their counted words: the session releases them when it ends, as a run does.
        self.with_code(|compiled, _, globals| compiled.release_globals(globals));
    }
}

#[cfg(test)]
mod interp_call_tests;

#[cfg(test)]
mod change_tests;
#[cfg(test)]
mod session_tests;

#[cfg(test)]
mod source_tests;

#[cfg(test)]
mod alloc_tests;

#[cfg(test)]
mod distance_tests;

#[cfg(test)]
mod cross_tests;

#[cfg(test)]
mod tests {
    //! Programs built as IR, run on the JIT and on the interpreter: the output and the panic must agree.
    use super::*;
    use kachel_ir::{
        Arm, BinOp, Builtin, EnumDef, Expr, ExprKind, FnId, Function, MatchPat, MonoProgram, Native, Program, Stmt,
        StrPart, Ty,
    };
    use kachel_std::StrOp;

    fn span() -> Span {
        kachel_diag::span_of("", 0..0)
    }

    fn expr(ty: Ty, kind: ExprKind) -> Expr {
        Expr { ty: ty.into(), span: span(), kind }
    }

    fn int(n: i64) -> Expr {
        expr(Ty::Int, ExprKind::Int(n))
    }

    fn binary(op: BinOp, ty: Ty, lhs: Expr, rhs: Expr) -> Expr {
        expr(ty, ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) })
    }

    fn print(arg: Expr) -> Expr {
        let callee = expr(Ty::Unit, ExprKind::Builtin(Builtin::Print));
        expr(Ty::Unit, ExprKind::Call { callee: Box::new(callee), args: vec![arg], tail: false })
    }

    fn call(function: FnId, ty: Ty, args: Vec<Expr>) -> Expr {
        let callee = expr(Ty::Unit, ExprKind::Function(function));
        expr(ty, ExprKind::Call { callee: Box::new(callee), args, tail: false })
    }

    fn block(stmts: Vec<Stmt>, tail: Option<Expr>) -> Expr {
        expr(tail.as_ref().map_or(Ty::Unit, |t| t.ty.to_ty()), ExprKind::Block { stmts, tail: tail.map(Box::new) })
    }

    fn function(name: &str, params: usize, ret: Ty, body: Expr) -> Function {
        let mut body = body;
        body.ty = ret.clone().into();
        Function {
            name: name.into(),
            file: "t.kl".into(),
            // The test programs are integer-only: every parameter is an int.
            ty: Ty::Fn(vec![Ty::Int; params], Box::new(ret)),
            params,
            slots: params,
            captures: Vec::new(),
            capture_tys: Vec::new(),
            body,
        }
    }

    fn program(functions: Vec<Function>, main: FnId) -> Program {
        Program {
            shader_functions: Vec::new(),
            functions,
            global_count: 0,
            inits: Vec::new(),
            fonts: None,
            system_fonts: std::sync::Arc::default(),
            unknown_fonts: Vec::new(),
            main: Some(main),
            enums: Vec::new(),
            tests: Vec::new(),
            components: Vec::new(),
            sources: Vec::new(),
            compiled_files: Vec::new(),
            shaders: Default::default(),
            images: Default::default(),
            root_dir: Default::default(),
        }
    }

    /// The mono program of a test program, for its `main` (the entry of every test here).
    fn mono_of(program: &Program) -> MonoProgram {
        kachel_ir::monomorphize(program, &program.main.into_iter().collect::<Vec<FnId>>())
    }

    /// Runs `program` on both backends and checks that the output and the outcome agree; returns the outcome.
    fn agree(program: &Program) -> Result<String, Panic> {
        let mut jit_out = Vec::new();
        let jit = run_entry(&mono_of(program), program.main.expect("a test program has main"), &mut jit_out);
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

    /// The kind of a call of `time.format`, a standard library native the JIT does not compile yet (M2).
    fn time_native() -> ExprKind {
        ExprKind::Native { native: kachel_ir::Native::Time(kachel_std::TimeOp::Now), args: Vec::new(), tys: Vec::new() }
    }

    fn builtin_call(builtin: Builtin, ty: Ty, args: Vec<Expr>) -> Expr {
        let callee = expr(Ty::Unit, ExprKind::Builtin(builtin));
        expr(ty, ExprKind::Call { callee: Box::new(callee), args, tail: false })
    }

    fn negate(x: Expr) -> Expr {
        let ty = x.ty.clone();
        expr(ty.to_ty(), ExprKind::Neg(Box::new(x)))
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
                Stmt::Expr(print(binary(BinOp::Mul, Ty::Int, binary(BinOp::Sub, Ty::Int, int(7), int(10)), int(3)))),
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
        let add = binary(BinOp::Add, Ty::Int, int(i64::MAX), expr(Ty::Int, ExprKind::Local(0)));
        let main = block(vec![Stmt::Expr(print(call(1, Ty::Int, vec![int(1)])))], None);
        let functions = vec![function("main", 0, Ty::Unit, main), function("big", 1, Ty::Int, add)];
        let panic = agree(&program(functions, 0)).expect_err("the addition overflows");
        assert_eq!(panic.code, "E0501");
        let functions: Vec<&str> = panic.stack.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(functions, ["big", "main"]);
    }

    #[test]
    fn division_by_zero_is_e0502() {
        let main = block(vec![Stmt::Expr(print(binary(BinOp::Rem, Ty::Int, int(5), int(0))))], None);
        let panic = agree(&program(vec![function("main", 0, Ty::Unit, main)], 0)).expect_err("division by zero");
        assert_eq!(panic.code, "E0502");
        assert_eq!(panic.message, "division by zero");
    }

    #[test]
    fn dump_lists_the_compiled_functions_in_compile_order_with_their_clif() {
        // fn big(n) = i64::MAX + n; main prints big(1): main is compiled first, then the callee it reaches.
        let add = binary(BinOp::Add, Ty::Int, int(i64::MAX), expr(Ty::Int, ExprKind::Local(0)));
        let main = block(vec![Stmt::Expr(print(call(1, Ty::Int, vec![int(1)])))], None);
        let functions = vec![function("main", 0, Ty::Unit, main), function("big", 1, Ty::Int, add)];
        let dumped = dump_clif(&mono_of(&program(functions, 0))).expect("the program compiles");
        let names: Vec<&str> = dumped.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["main", "big"], "the Kachel names, in the order the JIT compiles them");
        for function in &dumped {
            assert!(function.clif.starts_with("function "), "{} has CLIF text: {}", function.name, function.clif);
        }
        assert!(dumped[1].clif.contains("sadd_overflow"), "the addition of `big` checks overflow: {}", dumped[1].clif);
    }

    #[test]
    fn compile_keeps_no_clif_text_unless_asked() {
        // The same program as the dump test: the CLIF text is built only for `dump_clif`, which asks for it.
        let add = binary(BinOp::Add, Ty::Int, int(i64::MAX), expr(Ty::Int, ExprKind::Local(0)));
        let main = block(vec![Stmt::Expr(print(call(1, Ty::Int, vec![int(1)])))], None);
        let functions = vec![function("main", 0, Ty::Unit, main), function("big", 1, Ty::Int, add)];
        let mono = mono_of(&program(functions, 0));
        let quiet = lower::compile(&mono, &mut JitCache::default(), false, false).expect("the program compiles");
        assert!(quiet.clif.is_empty(), "no CLIF text without a request: {:?}", quiet.clif);
        let asked = lower::compile(&mono, &mut JitCache::default(), false, true).expect("the program compiles");
        assert_eq!(asked.clif.len(), 2, "one text per compiled function when asked");
    }

    #[test]
    fn dump_refuses_an_unsupported_construct_like_run() {
        let native = expr(Ty::Unit, time_native());
        let main = block(vec![Stmt::Expr(native)], None);
        match dump_clif(&mono_of(&program(vec![function("main", 0, Ty::Unit, main)], 0))) {
            Err(JitError::Unsupported { what, .. }) => assert!(what.contains("outside a session"), "{what}"),
            other => panic!("expected an unsupported construct, got {other:?}"),
        }
    }

    #[test]
    fn an_unsupported_construct_is_refused_before_anything_runs() {
        // A service (`time.now`) is not compiled without a session, so the refusal comes before the first print.
        let native = expr(Ty::Unit, time_native());
        let main = block(vec![Stmt::Expr(print(int(1))), Stmt::Expr(native)], None);
        let program = program(vec![function("main", 0, Ty::Unit, main)], 0);
        let mut out = Vec::new();
        match run_entry(&mono_of(&program), 0, &mut out) {
            Err(JitError::Unsupported { what, .. }) => assert!(what.contains("outside a session"), "{what}"),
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
            let body = block(vec![Stmt::Expr(print(builtin_call(Builtin::Int, Ty::Int, vec![float(value)])))], None);
            let panic =
                agree(&program(vec![function("main", 0, Ty::Unit, body)], 0)).expect_err("the conversion panics");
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
        let second = interpolated(vec![StrPart::Expr(expr(Ty::Bool, ExprKind::Bool(true))), StrPart::Expr(text("q"))]);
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
            expr(ty, ExprKind::Native { native: Native::Str(op), args, tys: Vec::new() })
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
                tys: Vec::new(),
            },
        );
        let body = block(vec![Stmt::Expr(print(slice))], None);
        let panic = agree(&program(vec![function("main", 0, Ty::Unit, body)], 0)).expect_err("the slice panics");
        assert_eq!(panic.code, "E0503");
        assert_eq!(panic.stack.len(), 1);
    }

    /// A function of string parameters (`string_function`): its type, its parameter and local slots.
    fn string_function(name: &str, params: Vec<Ty>, slots: usize, ret: Ty, body: Expr) -> Function {
        let mut body = body;
        body.ty = ret.clone().into();
        Function {
            name: name.into(),
            file: "t.kl".into(),
            ty: Ty::Fn(params.clone(), Box::new(ret)),
            params: params.len(),
            slots,
            captures: Vec::new(),
            capture_tys: Vec::new(),
            body,
        }
    }

    fn local(slot: usize, ty: Ty) -> Expr {
        expr(ty, ExprKind::Local(slot))
    }

    fn tail_call(function: FnId, ty: Ty, args: Vec<Expr>) -> Expr {
        let callee = expr(Ty::Unit, ExprKind::Function(function));
        expr(ty, ExprKind::Call { callee: Box::new(callee), args, tail: true })
    }

    fn str_native(op: StrOp, ty: Ty, args: Vec<Expr>) -> Expr {
        expr(ty, ExprKind::Native { native: Native::Str(op), args, tys: Vec::new() })
    }

    /// A program of three functions: `main` (0), `greet(name) = "hi " .. name` (1) and
    /// `count(s, n) = if n == 0 then s else count(s .. "!", n - 1)`, whose recursive call is a tail call (2). `init`
    /// (3) is the initializer of the one global, `"global"`.
    fn string_program(main: Expr) -> Program {
        let greet = string_function("greet", vec![Ty::Str], 1, Ty::Str, concat(text("hi "), local(0, Ty::Str)));
        let count_body = expr(
            Ty::Str,
            ExprKind::If {
                cond: Box::new(binary(BinOp::Eq, Ty::Bool, local(1, Ty::Int), int(0))),
                then: Box::new(local(0, Ty::Str)),
                els: Box::new(tail_call(
                    2,
                    Ty::Str,
                    vec![concat(local(0, Ty::Str), text("!")), binary(BinOp::Sub, Ty::Int, local(1, Ty::Int), int(1))],
                )),
            },
        );
        let count = string_function("count", vec![Ty::Str, Ty::Int], 2, Ty::Str, count_body);
        let init = string_function("init", Vec::new(), 0, Ty::Str, text("global"));
        let main = string_function("main", Vec::new(), 1, Ty::Unit, main);
        Program {
            shader_functions: Vec::new(),
            functions: vec![main, greet, count, init],
            global_count: 1,
            inits: vec![(0, 3)],
            fonts: None,
            system_fonts: std::sync::Arc::default(),
            unknown_fonts: Vec::new(),
            main: Some(0),
            enums: Vec::new(),
            tests: Vec::new(),
            components: Vec::new(),
            sources: Vec::new(),
            compiled_files: Vec::new(),
            shaders: Default::default(),
            images: Default::default(),
            root_dir: Default::default(),
        }
    }

    /// The program of the normal run: a local string, a tail-call chain, an interpolation, a native and a global.
    fn normal_program() -> Program {
        // let s = greet("x"); print(s); print(count(s, 3)); print("[{s}] and [{s}]"); print(str.len(s)); print(global)
        let interpolated = expr(
            Ty::Str,
            ExprKind::Str(vec![
                StrPart::Text("[".into()),
                StrPart::Expr(local(0, Ty::Str)),
                StrPart::Text("] and [".into()),
                StrPart::Expr(local(0, Ty::Str)),
                StrPart::Text("]".into()),
            ]),
        );
        let global = expr(Ty::Str, ExprKind::Global(0));
        let main = block(
            vec![
                Stmt::Let { slot: 0, value: call(1, Ty::Str, vec![text("x")]) },
                Stmt::Expr(print(local(0, Ty::Str))),
                Stmt::Expr(print(call(2, Ty::Str, vec![local(0, Ty::Str), int(3)]))),
                Stmt::Expr(print(interpolated)),
                Stmt::Expr(print(str_native(StrOp::Len, Ty::Int, vec![local(0, Ty::Str)]))),
                Stmt::Expr(print(global)),
            ],
            None,
        );
        string_program(main)
    }

    /// The program that panics midway with a string local alive: `let s = greet("x"); print(str.slice(s, 1, 99))`.
    fn panicking_program() -> Program {
        let slice = str_native(StrOp::Slice, Ty::Str, vec![local(0, Ty::Str), int(1), int(99)]);
        let main = block(
            vec![Stmt::Let { slot: 0, value: call(1, Ty::Str, vec![text("x")]) }, Stmt::Expr(print(slice))],
            None,
        );
        string_program(main)
    }

    /// Runs `program` on the JIT as `run` does (in its own thread, with the globals of the run), and returns the output or
    /// the panic, the live objects of the run's thread once it has finished, and the change of the caller's live objects
    /// once the compiled program is dropped (its literals are released then).
    fn run_counting(program: &Program) -> (Result<String, Panic>, usize, i64) {
        let caller_start = kachel_rt::live_objects();
        let main = program.main.expect("the test program has main");
        let compiled = Compiled::compile(&mono_of(program)).expect("the test program compiles");
        let mut out = Vec::new();
        let (outcome, live_in_run) = on_program_stack(|| {
            let outcome = compiled.run_here(main, &mut out);
            (outcome, kachel_rt::live_objects())
        });
        drop(compiled);
        let delta = kachel_rt::live_objects() as i64 - caller_start as i64;
        (outcome.map(|()| String::from_utf8(out).expect("the output is text")), live_in_run, delta)
    }

    #[test]
    fn a_normal_run_with_strings_releases_every_string() {
        let program = normal_program();
        let expected = "hi x\nhi x!!!\n[hi x] and [hi x]\n4\nglobal\n";
        assert_eq!(agree(&program).as_deref(), Ok(expected));
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert_eq!(outcome.as_deref(), Ok(expected));
        assert_eq!(live_in_run, 0, "the run leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    #[test]
    fn a_panic_midway_releases_the_strings_of_the_frames() {
        let program = panicking_program();
        let panic = agree(&program).expect_err("the slice is out of range");
        assert_eq!(panic.code, "E0503");
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert!(outcome.is_err(), "the run panics");
        assert_eq!(live_in_run, 0, "the panic leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    fn assign(slot: usize, value: Expr) -> Stmt {
        Stmt::Assign { slot, value }
    }

    fn while_loop(cond: Expr, body: Expr) -> Expr {
        expr(Ty::Unit, ExprKind::While { cond: Box::new(cond), body: Box::new(body) })
    }

    fn if_then(cond: Expr, then: Expr) -> Expr {
        let els = expr(Ty::Unit, ExprKind::Unit);
        expr(Ty::Unit, ExprKind::If { cond: Box::new(cond), then: Box::new(then), els: Box::new(els) })
    }

    #[test]
    fn while_with_var_break_and_continue_agrees_with_the_interpreter() {
        // var i = 0; var sum = 0; while i < 10 { i = i + 1; if i % 2 == 0 { continue }; if i > 7 { break }; sum = sum + i }
        // print(sum), print(i)
        let i = || local(0, Ty::Int);
        let sum = || local(1, Ty::Int);
        let body = block(
            vec![
                assign(0, binary(BinOp::Add, Ty::Int, i(), int(1))),
                Stmt::Expr(if_then(
                    binary(BinOp::Eq, Ty::Bool, binary(BinOp::Rem, Ty::Int, i(), int(2)), int(0)),
                    block(vec![Stmt::Continue], None),
                )),
                Stmt::Expr(if_then(binary(BinOp::Gt, Ty::Bool, i(), int(7)), block(vec![Stmt::Break], None))),
                assign(1, binary(BinOp::Add, Ty::Int, sum(), i())),
            ],
            None,
        );
        let main = block(
            vec![
                Stmt::Let { slot: 0, value: int(0) },
                Stmt::Let { slot: 1, value: int(0) },
                Stmt::Expr(while_loop(binary(BinOp::Lt, Ty::Bool, i(), int(10)), body)),
                Stmt::Expr(print(sum())),
                Stmt::Expr(print(i())),
            ],
            None,
        );
        let main = Function { slots: 2, ..function("main", 0, Ty::Unit, main) };
        let out = agree(&program(vec![main], 0));
        assert_eq!(out.as_deref(), Ok("16\n9\n"));
    }

    #[test]
    fn a_float_loop_and_a_loop_that_reassigns_strings_agree_and_release_every_string() {
        // var f = 1.0; var steps = 0; while f < 100.0 { f = f * 3.0; steps = steps + 1 }; print(f), print(steps)
        // var s = "a"; var n = 0; while n < 4 { s = s .. "b"; n = n + 1 }; print(s)
        let body = block(
            vec![
                assign(0, binary(BinOp::Mul, Ty::Float, local(0, Ty::Float), float(3.0))),
                assign(1, binary(BinOp::Add, Ty::Int, local(1, Ty::Int), int(1))),
            ],
            None,
        );
        let text_loop = block(
            vec![
                assign(2, concat(local(2, Ty::Str), text("b"))),
                assign(3, binary(BinOp::Add, Ty::Int, local(3, Ty::Int), int(1))),
            ],
            None,
        );
        let main = block(
            vec![
                Stmt::Let { slot: 0, value: float(1.0) },
                Stmt::Let { slot: 1, value: int(0) },
                Stmt::Expr(while_loop(binary(BinOp::Lt, Ty::Bool, local(0, Ty::Float), float(100.0)), body)),
                Stmt::Expr(print(local(0, Ty::Float))),
                Stmt::Expr(print(local(1, Ty::Int))),
                Stmt::Let { slot: 2, value: text("a") },
                Stmt::Let { slot: 3, value: int(0) },
                Stmt::Expr(while_loop(binary(BinOp::Lt, Ty::Bool, local(3, Ty::Int), int(4)), text_loop)),
                Stmt::Expr(print(local(2, Ty::Str))),
            ],
            None,
        );
        let main = Function { slots: 4, ..function("main", 0, Ty::Unit, main) };
        let program = program(vec![main], 0);
        let expected = "243.0\n5\nabbbb\n";
        assert_eq!(agree(&program).as_deref(), Ok(expected));
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert_eq!(outcome.as_deref(), Ok(expected));
        assert_eq!(live_in_run, 0, "the loop leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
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
                tys: Vec::new(),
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

    /// A lambda of `params` int parameters (ADR 0044): its captured slots are `captures`, of the types `capture_tys`.
    fn lambda_function(
        params: usize,
        captures: Vec<usize>,
        capture_tys: Vec<Ty>,
        slots: usize,
        body: Expr,
    ) -> Function {
        let ret = body.ty.clone();
        Function {
            name: "<lambda>".into(),
            file: "t.kl".into(),
            ty: Ty::Fn(vec![Ty::Int; params], Box::new(ret.to_ty())),
            params,
            slots,
            captures,
            capture_tys,
            body,
        }
    }

    /// The closure value of lambda `func` (of type `ty`), capturing the slots `captures` of the creating frame.
    fn lambda_value(func: FnId, ty: Ty, captures: Vec<usize>) -> Expr {
        expr(ty, ExprKind::Lambda { func, captures })
    }

    /// A call of the function value `callee`.
    fn call_value(callee: Expr, ty: Ty, args: Vec<Expr>, tail: bool) -> Expr {
        expr(ty, ExprKind::Call { callee: Box::new(callee), args, tail })
    }

    #[test]
    fn a_lambda_captures_its_variables_by_value_and_is_called_through_its_value() {
        // var n = 1; let show_n = fn() n end; n = 2; print(show_n()); print(n)  -- prints 1 and 2 (ADR 0011)
        let show_n = lambda_function(0, vec![0], vec![Ty::Int], 1, local(0, Ty::Int));
        let fn_ty = Ty::Fn(Vec::new(), Box::new(Ty::Int));
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: int(1) },
                Stmt::Let { slot: 1, value: lambda_value(1, fn_ty.clone(), vec![0]) },
                assign(0, int(2)),
                Stmt::Expr(print(call_value(local(1, fn_ty), Ty::Int, Vec::new(), false))),
                Stmt::Expr(print(local(0, Ty::Int))),
            ],
            None,
        );
        let main = Function { slots: 2, ..function("main", 0, Ty::Unit, body) };
        let out = agree(&program(vec![main, show_n], 0));
        assert_eq!(out.as_deref(), Ok("1\n2\n"));
    }

    #[test]
    fn closure_tail_calls_do_not_grow_the_stack() {
        // fn count(n) let again = fn(k) count(k) end; if n == 0 then 0 else again(n - 1) end: 100 000 closure tail calls.
        let count_ty = Ty::Fn(vec![Ty::Int], Box::new(Ty::Int));
        let again_ty = count_ty.clone();
        let inner = lambda_function(1, Vec::new(), Vec::new(), 1, tail_call(1, Ty::Int, vec![local(0, Ty::Int)]));
        let body = block(
            vec![Stmt::Let { slot: 1, value: lambda_value(2, again_ty.clone(), Vec::new()) }],
            Some(expr(
                Ty::Int,
                ExprKind::If {
                    cond: Box::new(binary(BinOp::Eq, Ty::Bool, local(0, Ty::Int), int(0))),
                    then: Box::new(int(0)),
                    els: Box::new(call_value(
                        local(1, again_ty),
                        Ty::Int,
                        vec![binary(BinOp::Sub, Ty::Int, local(0, Ty::Int), int(1))],
                        true,
                    )),
                },
            )),
        );
        let count = Function { slots: 2, ..function("count", 1, Ty::Int, body) };
        let main = function("main", 0, Ty::Unit, print(call(1, Ty::Int, vec![int(100_000)])));
        let out = agree(&program(vec![main, count, inner], 0));
        assert_eq!(out.as_deref(), Ok("0\n"));
    }

    #[test]
    fn a_panic_in_a_lambda_has_the_lambda_as_its_frame() {
        // let half = fn(d) 10 / d end; print(half(2)); print(half(0)) -- E0502 in <lambda>, called from main
        let half =
            lambda_function(1, Vec::new(), Vec::new(), 1, binary(BinOp::Div, Ty::Int, int(10), local(0, Ty::Int)));
        let fn_ty = Ty::Fn(vec![Ty::Int], Box::new(Ty::Int));
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: lambda_value(1, fn_ty.clone(), Vec::new()) },
                Stmt::Expr(print(call_value(local(0, fn_ty.clone()), Ty::Int, vec![int(2)], false))),
                Stmt::Expr(print(call_value(local(0, fn_ty), Ty::Int, vec![int(0)], false))),
            ],
            None,
        );
        let main = Function { slots: 1, ..function("main", 0, Ty::Unit, body) };
        let panic = agree(&program(vec![main, half], 0)).expect_err("division by zero");
        assert_eq!(panic.code, "E0502");
        let frames: Vec<&str> = panic.stack.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(frames, ["<lambda>", "main"]);
    }

    #[test]
    fn a_top_level_function_used_as_a_value_is_called_through_it() {
        // fn add(a, b) a + b end; let f = add; print(f(2, 3))
        let fn_ty = Ty::Fn(vec![Ty::Int, Ty::Int], Box::new(Ty::Int));
        let add = function("add", 2, Ty::Int, binary(BinOp::Add, Ty::Int, local(0, Ty::Int), local(1, Ty::Int)));
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: expr(fn_ty.clone(), ExprKind::Function(1)) },
                Stmt::Expr(print(call_value(local(0, fn_ty), Ty::Int, vec![int(2), int(3)], false))),
            ],
            None,
        );
        let main = Function { slots: 1, ..function("main", 0, Ty::Unit, body) };
        let out = agree(&program(vec![main, add], 0));
        assert_eq!(out.as_deref(), Ok("5\n"));
    }

    #[test]
    fn a_built_in_used_as_a_value_is_called_through_it() {
        // let f = min; print(f(4, 2)); print(apply(max, 3)) with apply(h, a) = h(a, 10)
        let int2_ty = Ty::Fn(vec![Ty::Int, Ty::Int], Box::new(Ty::Int));
        // fn apply(h, a) h(a, 10) end, with h of type fn(int, int) -> int (a tail call through the value)
        let apply_body = call_value(local(0, int2_ty.clone()), Ty::Int, vec![local(1, Ty::Int), int(10)], true);
        let apply = Function {
            name: "apply".into(),
            file: "t.kl".into(),
            ty: Ty::Fn(vec![int2_ty.clone(), Ty::Int], Box::new(Ty::Int)),
            params: 2,
            slots: 2,
            captures: Vec::new(),
            capture_tys: Vec::new(),
            body: apply_body,
        };
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: expr(int2_ty.clone(), ExprKind::Builtin(Builtin::Min)) },
                Stmt::Expr(print(call_value(local(0, int2_ty.clone()), Ty::Int, vec![int(4), int(2)], false))),
                Stmt::Expr(print(call(1, Ty::Int, vec![expr(int2_ty, ExprKind::Builtin(Builtin::Max)), int(3)]))),
            ],
            None,
        );
        let main = Function { slots: 1, ..function("main", 0, Ty::Unit, body) };
        let out = agree(&program(vec![main, apply], 0));
        assert_eq!(out.as_deref(), Ok("2\n10\n"));
    }

    #[test]
    fn a_closure_called_from_rust_runs_through_the_runtimes_callback() {
        // An initializer makes `fn(a: int, b: int): int a / b end`; Rust calls it as a native does (`RtCtx::call`).
        let fn_ty = Ty::Fn(vec![Ty::Int, Ty::Int], Box::new(Ty::Int));
        let divide = lambda_function(
            2,
            Vec::new(),
            Vec::new(),
            2,
            binary(BinOp::Div, Ty::Int, local(0, Ty::Int), local(1, Ty::Int)),
        );
        let init = function("divide", 0, fn_ty.clone(), lambda_value(1, fn_ty, Vec::new()));
        let program = Program {
            shader_functions: Vec::new(),
            functions: vec![init, divide],
            global_count: 1,
            inits: vec![(0, 0)],
            fonts: None,
            system_fonts: std::sync::Arc::default(),
            unknown_fonts: Vec::new(),
            main: None,
            enums: Vec::new(),
            tests: Vec::new(),
            components: Vec::new(),
            sources: Vec::new(),
            compiled_files: Vec::new(),
            shaders: Default::default(),
            images: Default::default(),
            root_dir: Default::default(),
        };
        let mono = kachel_ir::monomorphize(&program, &[]);
        let compiled = Compiled::compile(&mono).expect("the program compiles");
        let shim = compiled.inits[0].1;
        let mut globals = vec![0i64; compiled.global_words];
        let mut out = Vec::new();
        let mut ctx =
            JitCtx::new(compiled.tables.as_ptr(), globals.as_mut_ptr(), &mut out, false, std::ptr::null_mut(), None);
        let mut value = [0u64; 4];
        call_shim(shim, &mut ctx, std::ptr::null(), value.as_mut_ptr());
        let closure = value[0];
        let int = kachel_rt::type_info(&Ty::Int);
        let sig = [int, int, int];
        let mut ret = [0u64];
        // SAFETY: the context is the run's, `closure` a live closure object of it, and the words match `sig`.
        let code = unsafe { kachel_rt::call_closure(&mut ctx.rt, closure, &sig, &[7, 2], &mut ret) };
        assert_eq!(code, kachel_rt::OK);
        assert_eq!(ret[0], 3, "7 / 2");
        // SAFETY: as above.
        let code = unsafe { kachel_rt::call_closure(&mut ctx.rt, closure, &sig, &[1, 0], &mut ret) };
        assert_eq!(code, kachel_rt::PANIC, "division by zero in the closure");
        let panic = ctx.take_panic();
        assert_eq!(panic.code, "E0502");
        let frames: Vec<&str> = panic.stack.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(frames, ["<lambda>"], "the panic keeps the closure's frame");
    }

    /// A lambda of parameters of the types `params`, with the captured slots `captures` (of `capture_tys`).
    fn typed_lambda(params: Vec<Ty>, captures: Vec<usize>, capture_tys: Vec<Ty>, slots: usize, body: Expr) -> Function {
        let ret = body.ty.clone();
        Function {
            name: "<lambda>".into(),
            file: "t.kl".into(),
            ty: Ty::Fn(params.clone(), Box::new(ret.to_ty())),
            params: params.len(),
            slots,
            captures,
            capture_tys,
            body,
        }
    }

    /// A program whose `main` makes closures that capture strings and calls them, in a loop, then prints a string it
    /// captured. Its output is `a!` three times, `ba`, and `a`.
    fn closures_program() -> Program {
        let str_fn = Ty::Fn(Vec::new(), Box::new(Ty::Str));
        let greet_ty = Ty::Fn(vec![Ty::Str], Box::new(Ty::Str));
        // fn() s .. "!" end (captures slot 0 of the frame that makes it)
        let bang = typed_lambda(Vec::new(), vec![0], vec![Ty::Str], 1, concat(local(0, Ty::Str), text("!")));
        // fn(k) k .. s end (captures slot 1, its own; slot 0 is k)
        let greet =
            typed_lambda(vec![Ty::Str], vec![1], vec![Ty::Str], 2, concat(local(0, Ty::Str), local(1, Ty::Str)));
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: text("a") },
                Stmt::Let { slot: 1, value: lambda_value(2, greet_ty.clone(), vec![0]) },
                Stmt::Let { slot: 2, value: int(0) },
                Stmt::Expr(while_loop(
                    binary(BinOp::Lt, Ty::Bool, local(2, Ty::Int), int(3)),
                    block(
                        vec![
                            Stmt::Let { slot: 3, value: lambda_value(1, str_fn.clone(), vec![0]) },
                            Stmt::Expr(print(call_value(local(3, str_fn.clone()), Ty::Str, Vec::new(), false))),
                            assign(2, binary(BinOp::Add, Ty::Int, local(2, Ty::Int), int(1))),
                        ],
                        None,
                    ),
                )),
                Stmt::Expr(print(call_value(local(1, greet_ty), Ty::Str, vec![text("b")], false))),
                Stmt::Expr(print(local(0, Ty::Str))),
            ],
            None,
        );
        let main = Function { slots: 4, ..function("main", 0, Ty::Unit, body) };
        program(vec![main, bang, greet], 0)
    }

    #[test]
    fn closures_give_back_their_environments_on_a_normal_run() {
        let program = closures_program();
        let expected = "a!\na!\na!\nba\na\n";
        assert_eq!(agree(&program).as_deref(), Ok(expected));
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert_eq!(outcome.as_deref(), Ok(expected));
        assert_eq!(live_in_run, 0, "the run leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    #[test]
    fn a_closure_that_panics_gives_back_the_objects_of_the_frames() {
        // let s = "x"; let n = 0; let f = fn() 10 / n end (captures n); let g = fn() s .. "!" end; print(f())
        let int_fn = Ty::Fn(Vec::new(), Box::new(Ty::Int));
        let str_fn = Ty::Fn(Vec::new(), Box::new(Ty::Str));
        let divide = typed_lambda(
            Vec::new(),
            vec![0],
            vec![Ty::Int],
            1,
            binary(BinOp::Div, Ty::Int, int(10), local(0, Ty::Int)),
        );
        let bang = typed_lambda(Vec::new(), vec![0], vec![Ty::Str], 1, concat(local(0, Ty::Str), text("!")));
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: text("x") },
                Stmt::Let { slot: 1, value: int(0) },
                Stmt::Let { slot: 2, value: lambda_value(1, int_fn.clone(), vec![1]) },
                Stmt::Let { slot: 3, value: lambda_value(2, str_fn.clone(), vec![0]) },
                Stmt::Expr(print(call_value(local(3, str_fn), Ty::Str, Vec::new(), false))),
                Stmt::Expr(print(call_value(local(2, int_fn), Ty::Int, Vec::new(), false))),
            ],
            None,
        );
        let main = Function { slots: 4, ..function("main", 0, Ty::Unit, body) };
        let program = program(vec![main, divide, bang], 0);
        let panic = agree(&program).expect_err("the division by zero panics");
        assert_eq!(panic.code, "E0502");
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert!(outcome.is_err(), "the run panics");
        assert_eq!(live_in_run, 0, "the panic leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    #[test]
    fn a_closure_held_by_a_global_is_released_when_the_run_ends() {
        // let g = init(): the initializer makes a closure over its own string; main calls the global.
        let str_fn = Ty::Fn(Vec::new(), Box::new(Ty::Str));
        let capture = typed_lambda(Vec::new(), vec![0], vec![Ty::Str], 1, local(0, Ty::Str));
        let init_body =
            block(vec![Stmt::Let { slot: 0, value: text("held") }], Some(lambda_value(1, str_fn.clone(), vec![0])));
        let init = Function { slots: 1, ..function("init", 0, str_fn.clone(), init_body) };
        let main_body = print(call_value(expr(str_fn, ExprKind::Global(0)), Ty::Str, Vec::new(), false));
        let main = function("main", 0, Ty::Unit, main_body);
        let mut program = program(vec![main, capture, init], 0);
        program.global_count = 1;
        program.inits = vec![(0, 2)];
        let expected = "held\n";
        assert_eq!(agree(&program).as_deref(), Ok(expected));
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert_eq!(outcome.as_deref(), Ok(expected));
        assert_eq!(live_in_run, 0, "the run leaves objects alive");
        assert_eq!(delta, 0, "the global's closure is released");
    }

    /// A program of four functions: `main` (the entry) calls `mid` and `other`, `mid` calls `helper`. `helper_k` is the
    /// constant `helper` adds, and `main_plus` the one `main` adds to `mid(3)`. Its output is `(3 + helper_k) * 2 + main_plus`
    /// and then `other(1) = 0`.
    fn cache_program(helper_k: i64, main_plus: i64) -> Program {
        let main_body = block(
            vec![
                Stmt::Expr(print(binary(BinOp::Add, Ty::Int, call(2, Ty::Int, vec![int(3)]), int(main_plus)))),
                Stmt::Expr(print(call(3, Ty::Int, vec![int(1)]))),
            ],
            None,
        );
        let main = function("main", 0, Ty::Unit, main_body);
        let helper = function("helper", 1, Ty::Int, binary(BinOp::Add, Ty::Int, local(0, Ty::Int), int(helper_k)));
        let mid =
            function("mid", 1, Ty::Int, binary(BinOp::Mul, Ty::Int, call(1, Ty::Int, vec![local(0, Ty::Int)]), int(2)));
        let other = function("other", 1, Ty::Int, binary(BinOp::Sub, Ty::Int, local(0, Ty::Int), int(1)));
        program(vec![main, helper, mid, other], 0)
    }

    /// Compiles `program` with `cache`, runs its entry, and returns the output and the instances the compilation compiled.
    fn compile_and_run(program: &Program, cache: &mut JitCache) -> (String, usize) {
        let mono = kachel_ir::monomorphize(program, &[0]);
        let compiled = Compiled::compile_with(&mono, cache).expect("the program compiles");
        let mut out = Vec::new();
        compiled.run(0, &mut out).expect("the program runs");
        (String::from_utf8(out).expect("the output is text"), compiled.compiled_instances())
    }

    #[test]
    fn an_unchanged_program_compiles_no_instance_again() {
        let program = cache_program(1, 0);
        let mut cache = JitCache::default();
        let (out, first) = compile_and_run(&program, &mut cache);
        assert_eq!(out, "8\n0\n");
        assert_eq!(first, 4, "the first compilation compiles all four instances");
        let (out, second) = compile_and_run(&program, &mut cache);
        assert_eq!(out, "8\n0\n");
        assert_eq!(second, 0, "the cache has every instance of the unchanged program");
    }

    #[test]
    fn changing_a_function_recompiles_it_and_its_transitive_callers_only() {
        let mut cache = JitCache::default();
        compile_and_run(&cache_program(1, 0), &mut cache);
        // `helper` changes: `mid` calls it and `main` calls `mid`; `other` is unrelated and stays cached.
        let (out, compiled) = compile_and_run(&cache_program(5, 0), &mut cache);
        assert_eq!(out, "16\n0\n", "(3 + 5) * 2");
        assert_eq!(compiled, 3, "helper, mid and main");
    }

    #[test]
    fn a_changed_entry_calls_the_cached_callees_by_their_address() {
        let mut cache = JitCache::default();
        compile_and_run(&cache_program(1, 0), &mut cache);
        // Only `main` changes: `mid` and `other` are called from its new code through their cached addresses.
        let (out, compiled) = compile_and_run(&cache_program(1, 100), &mut cache);
        assert_eq!(out, "108\n0\n", "(3 + 1) * 2 + 100, then other(1)");
        assert_eq!(compiled, 1, "only main");
    }

    /// Compiles `program` with `cache`, runs its entry `main`, and returns the output and the instances compiled.
    fn compile_and_run_main(program: &Program, cache: &mut JitCache) -> (String, usize) {
        let main = program.main.expect("the program has main");
        let mono = kachel_ir::monomorphize(program, &[main]);
        let compiled = Compiled::compile_with(&mono, cache).expect("the program compiles");
        let mut out = Vec::new();
        compiled.run(main, &mut out).expect("the program runs");
        (String::from_utf8(out).expect("the output is text"), compiled.compiled_instances())
    }

    /// `main` prints `maker()(4)`: `maker` returns the lambda `lam` (`x + 1`), so the output is `5`. With `renumbered`,
    /// `fresh` is a new function placed first in the program, and an initializer calls it: every function id and every
    /// instance index moves, and the initializer and `fresh` are the only new instances.
    fn closure_program(renumbered: bool) -> Program {
        let shift = usize::from(renumbered);
        let fn_ty = Ty::Fn(vec![Ty::Int], Box::new(Ty::Int));
        let mut functions = Vec::new();
        if renumbered {
            functions.push(function("fresh", 0, Ty::Int, int(7)));
        }
        let maker_call = call(1 + shift, fn_ty.clone(), Vec::new());
        let applied = expr(Ty::Int, ExprKind::Call { callee: Box::new(maker_call), args: vec![int(4)], tail: false });
        functions.push(function("main", 0, Ty::Unit, block(vec![Stmt::Expr(print(applied))], None)));
        let lambda = expr(fn_ty.clone(), ExprKind::Lambda { func: 2 + shift, captures: Vec::new() });
        functions.push(function("maker", 0, fn_ty, lambda));
        functions.push(function("lam", 1, Ty::Int, binary(BinOp::Add, Ty::Int, local(0, Ty::Int), int(1))));
        let mut program = program(functions, shift);
        if renumbered {
            let init = program.functions.len();
            program.functions.push(function("init", 0, Ty::Int, call(0, Ty::Int, Vec::new())));
            program.global_count = 1;
            program.inits = vec![(0, init)];
        }
        program
    }

    /// The key of the instance of the function named `name` in the mono program of `program` (`main` is the entry).
    fn key_of(program: &Program, name: &str) -> u64 {
        let main = program.main.expect("the program has main");
        let mono = kachel_ir::monomorphize(program, &[main]);
        let index = mono.instances.iter().position(|i| i.func.name == name).expect("the instance exists");
        crate::keys::instance_keys(&mono)[index]
    }

    #[test]
    fn a_new_initializer_renumbers_the_instances_and_only_the_new_ones_are_compiled() {
        let mut cache = JitCache::default();
        let (out, first) = compile_and_run_main(&closure_program(false), &mut cache);
        assert_eq!(out, "5\n");
        assert_eq!(first, 3, "main, maker and lam");
        let (out, second) = compile_and_run_main(&closure_program(true), &mut cache);
        assert_eq!(out, "5\n");
        assert_eq!(second, 2, "the initializer and fresh: main, maker and lam keep their code");
    }

    #[test]
    fn a_closure_names_its_instance_by_the_key_and_keeps_the_name_when_instances_renumber() {
        let mut cache = JitCache::default();
        compile_and_run_main(&closure_program(false), &mut cache);
        let lam_key = crate::keys::closure_word(key_of(&closure_program(false), "lam"));
        let words: Vec<u64> = cache.tables.borrow().closures.iter().map(|site| site.function).collect();
        assert_eq!(words, vec![lam_key], "the closure of lam names it by its key");
        // The renumbered program reuses the code of `maker`, which makes the closure: the word is the key of `lam` there too.
        compile_and_run_main(&closure_program(true), &mut cache);
        let words_after: Vec<u64> = cache.tables.borrow().closures.iter().map(|site| site.function).collect();
        assert_eq!(words_after, vec![crate::keys::closure_word(key_of(&closure_program(true), "lam"))]);
        assert_eq!(words_after, words, "the same instance has the same word in both programs");
    }

    /// The type of a record of five words (boxed, ADR 0036): `{a: int, b: string, c: float, d: bool, e: string}`.
    fn big_ty() -> Ty {
        Ty::Record(
            vec![
                ("a".into(), Ty::Int),
                ("b".into(), Ty::Str),
                ("c".into(), Ty::Float),
                ("d".into(), Ty::Bool),
                ("e".into(), Ty::Str),
            ],
            None,
        )
    }

    /// `{a = n, b = b, c = 1.5, d = true, e = "e"}` (a value of `big_ty`).
    fn big_of(n: i64, b: &str) -> Expr {
        record_of(vec![
            ("a", int(n)),
            ("b", text(b)),
            ("c", float(1.5)),
            ("d", expr(Ty::Bool, ExprKind::Bool(true))),
            ("e", text("e")),
        ])
    }

    fn tuple_of(items: Vec<Expr>) -> Expr {
        let tys = items.iter().map(|item| item.ty.to_ty()).collect();
        expr(Ty::Tuple(tys), ExprKind::Tuple(items))
    }

    fn record_of(fields: Vec<(&str, Expr)>) -> Expr {
        let mut tys: Vec<(String, Ty)> =
            fields.iter().map(|(label, item)| (label.to_string(), item.ty.to_ty())).collect();
        tys.sort_by(|a, b| a.0.cmp(&b.0));
        let fields = fields.into_iter().map(|(label, item)| (label.into(), item)).collect();
        expr(Ty::Record(tys, None), ExprKind::Record(fields))
    }

    fn field_of(base: Expr, label: &str, ty: Ty) -> Expr {
        expr(ty, ExprKind::Field { base: Box::new(base), label: label.into() })
    }

    fn item_of(base: Expr, index: usize, ty: Ty) -> Expr {
        expr(ty, ExprKind::TupleItem { base: Box::new(base), index })
    }

    fn update_of(base: Expr, fields: Vec<(&str, Expr)>) -> Expr {
        let ty = base.ty.clone();
        let fields = fields.into_iter().map(|(label, item)| (label.into(), item)).collect();
        expr(ty.to_ty(), ExprKind::RecordUpdate { base: Box::new(base), fields })
    }

    /// Tuples and records of every size, nested, updated, passed to a function, captured by a closure and shown. Its
    /// output is checked against the interpreter (`agree`) and its objects against the leak counts.
    fn records_and_tuples_program() -> Program {
        let pair_ty = Ty::Tuple(vec![Ty::Int, Ty::Str]);
        let rec2_ty = Ty::Record(vec![("x".into(), Ty::Str), ("y".into(), Ty::Int)], None);
        let nested_ty = Ty::Tuple(vec![pair_ty.clone(), big_ty()]);
        // fn wrap(p, b) (p, b) end (1): a two-word tuple and a boxed record in, a nested tuple out.
        let wrap = string_function(
            "wrap",
            vec![pair_ty.clone(), big_ty()],
            2,
            nested_ty.clone(),
            tuple_of(vec![local(0, pair_ty.clone()), local(1, big_ty())]),
        );
        // fn() b.b .. "!" end (2), capturing the record of slot 0 by value.
        let bang = typed_lambda(
            Vec::new(),
            vec![0],
            vec![big_ty()],
            1,
            concat(field_of(local(0, big_ty()), "b", Ty::Str), text("!")),
        );
        let str_fn = Ty::Fn(Vec::new(), Box::new(Ty::Str));
        let main_body = block(
            vec![
                Stmt::Let { slot: 0, value: big_of(1, "bb") },
                Stmt::Let { slot: 1, value: tuple_of(vec![int(2), text("pp")]) },
                Stmt::Let { slot: 2, value: record_of(vec![("y", int(3)), ("x", text("xx"))]) },
                Stmt::Let { slot: 3, value: tuple_of(vec![local(1, pair_ty.clone()), local(0, big_ty())]) },
                Stmt::Let {
                    slot: 4,
                    value: update_of(local(0, big_ty()), vec![("b", text("new")), ("c", float(2.0))]),
                },
                Stmt::Let { slot: 5, value: update_of(local(2, rec2_ty.clone()), vec![("x", text("zz"))]) },
                Stmt::Expr(print(local(0, big_ty()))),
                Stmt::Expr(print(local(4, big_ty()))),
                Stmt::Expr(print(local(3, nested_ty.clone()))),
                Stmt::Expr(print(local(1, pair_ty.clone()))),
                Stmt::Expr(print(local(5, rec2_ty.clone()))),
                Stmt::Expr(print(field_of(local(2, rec2_ty.clone()), "x", Ty::Str))),
                Stmt::Expr(print(item_of(item_of(local(3, nested_ty.clone()), 0, pair_ty.clone()), 1, Ty::Str))),
                Stmt::Expr(print(field_of(item_of(local(3, nested_ty.clone()), 1, big_ty()), "b", Ty::Str))),
                Stmt::Let { slot: 6, value: lambda_value(2, str_fn.clone(), vec![0]) },
                Stmt::Expr(print(call_value(local(6, str_fn), Ty::Str, Vec::new(), false))),
                Stmt::Expr(print(call(1, nested_ty, vec![local(1, pair_ty), local(0, big_ty())]))),
                Stmt::Expr(print(record_of(Vec::new()))),
            ],
            None,
        );
        let main = Function { slots: 7, ..function("main", 0, Ty::Unit, main_body) };
        program(vec![main, wrap, bang], 0)
    }

    #[test]
    fn tuples_and_records_agree_with_the_interpreter_and_release_their_objects() {
        let program = records_and_tuples_program();
        let expected = agree(&program).expect("the interpreter runs the program");
        assert!(expected.starts_with("{a = 1, b = \"bb\""), "the first line shows the record: {expected}");
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert_eq!(outcome.as_deref(), Ok(expected.as_str()));
        assert_eq!(live_in_run, 0, "the run leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    #[test]
    fn a_panic_midway_releases_the_boxed_and_unboxed_values_of_the_frame() {
        // let r = {a = 2, b = "abc", ...}; let t = (1, "x", 2.0, true, "y"); print(str.slice(r.b, 1, 99))
        let tuple = tuple_of(vec![int(1), text("x"), float(2.0), expr(Ty::Bool, ExprKind::Bool(true)), text("y")]);
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: big_of(2, "abc") },
                Stmt::Let { slot: 1, value: tuple },
                Stmt::Expr(print(str_native(
                    StrOp::Slice,
                    Ty::Str,
                    vec![field_of(local(0, big_ty()), "b", Ty::Str), int(1), int(99)],
                ))),
            ],
            None,
        );
        let main = Function { slots: 2, ..function("main", 0, Ty::Unit, body) };
        let program = program(vec![main], 0);
        let panic = agree(&program).expect_err("the slice is out of range");
        assert_eq!(panic.code, "E0503");
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert!(outcome.is_err(), "the run panics");
        assert_eq!(live_in_run, 0, "the panic leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    #[test]
    fn a_closure_taking_a_boxed_tuple_and_a_pair_is_called_from_rust_with_their_words() {
        // An initializer makes `fn(p: five-word tuple, q: (int, string)): string q.1 .. p.4 end`; Rust calls it with the
        // words of its arguments, as a native does (`RtCtx::call`), and owns what it made.
        let boxed_ty = Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Float, Ty::Bool, Ty::Str]);
        let pair_ty = Ty::Tuple(vec![Ty::Int, Ty::Str]);
        let fn_ty = Ty::Fn(vec![boxed_ty.clone(), pair_ty.clone()], Box::new(Ty::Str));
        let body =
            concat(item_of(local(1, pair_ty.clone()), 1, Ty::Str), item_of(local(0, boxed_ty.clone()), 4, Ty::Str));
        let lambda = typed_lambda(vec![boxed_ty.clone(), pair_ty.clone()], Vec::new(), Vec::new(), 2, body);
        let init = function("make", 0, fn_ty.clone(), lambda_value(1, fn_ty, Vec::new()));
        let program = Program {
            shader_functions: Vec::new(),
            functions: vec![init, lambda],
            global_count: 1,
            inits: vec![(0, 0)],
            fonts: None,
            system_fonts: std::sync::Arc::default(),
            unknown_fonts: Vec::new(),
            main: None,
            enums: Vec::new(),
            tests: Vec::new(),
            components: Vec::new(),
            sources: Vec::new(),
            compiled_files: Vec::new(),
            shaders: Default::default(),
            images: Default::default(),
            root_dir: Default::default(),
        };
        let caller_start = kachel_rt::live_objects();
        let mono = kachel_ir::monomorphize(&program, &[]);
        let compiled = Compiled::compile(&mono).expect("the program compiles");
        let shim = compiled.inits[0].1;
        let mut globals = vec![0i64; compiled.global_words];
        let mut out = Vec::new();
        let mut ctx =
            JitCtx::new(compiled.tables.as_ptr(), globals.as_mut_ptr(), &mut out, false, std::ptr::null_mut(), None);
        let mut value = [0u64; 4];
        call_shim(shim, &mut ctx, std::ptr::null(), value.as_mut_ptr());
        let closure = value[0];
        let parts = vec![
            (Ty::Int, vec![false]),
            (Ty::Str, vec![true]),
            (Ty::Float, vec![false]),
            (Ty::Bool, vec![false]),
            (Ty::Str, vec![true]),
        ];
        // The boxed tuple takes its references: the strings are moved into it.
        let boxed =
            kachel_rt::boxed_new(parts, &[1, kachel_rt::str_new("p"), 1.5f64.to_bits(), 1, kachel_rt::str_new("e")]);
        let q = kachel_rt::str_new("q");
        let boxed_info = kachel_rt::type_info(&boxed_ty);
        let pair_info = kachel_rt::type_info(&pair_ty);
        let str_info = kachel_rt::type_info(&Ty::Str);
        let sig = [boxed_info, pair_info, str_info];
        let mut ret = [0u64];
        // SAFETY: the context is the run's, `closure` a live closure object of it, and the words match `sig`: one word
        // for the boxed tuple, two for the pair.
        let code = unsafe { kachel_rt::call_closure(&mut ctx.rt, closure, &sig, &[boxed, 7, q], &mut ret) };
        assert_eq!(code, kachel_rt::OK);
        // SAFETY: the result is a live string of the runtime, owned by the caller; the arguments were lent to the closure
        // and are released here.
        unsafe {
            assert_eq!(kachel_rt::str_get(ret[0]), "qe");
            kachel_rt::release(ret[0]);
            kachel_rt::release(boxed);
            kachel_rt::release(q);
            kachel_rt::release(value[0]);
        }
        drop(ctx);
        drop(compiled);
        assert_eq!(kachel_rt::live_objects(), caller_start, "the call leaves objects alive");
    }

    /// `enum Node` (id 0): `Leaf`, `Pair(string, int)` and `Box(big record)`. A payload variant makes every value a pointer
    /// (ADR 0036), fieldless `Leaf` included.
    fn node_enum() -> EnumDef {
        EnumDef {
            name: "Node".into(),
            id: 0,
            prelude: false,
            package: String::new(),
            params: Vec::new(),
            variants: vec![
                ("Leaf".into(), Vec::new()),
                ("Pair".into(), vec![Ty::Str, Ty::Int]),
                ("Box".into(), vec![big_ty()]),
            ],
        }
    }

    /// `enum Option[a]` (the prelude's, id 1): `None` and `Some(a)`, with the parameter variable 7.
    fn option_enum() -> EnumDef {
        EnumDef {
            name: "Option".into(),
            id: 1,
            prelude: true,
            package: String::new(),
            params: vec![7],
            variants: vec![("None".into(), Vec::new()), ("Some".into(), vec![Ty::Var(7)])],
        }
    }

    fn node_ty() -> Ty {
        Ty::Enum { id: 0, name: "Node".into(), args: Vec::new() }
    }

    fn option_of(item: Ty) -> Ty {
        Ty::Enum { id: 1, name: "Option".into(), args: vec![item] }
    }

    fn variant_of(ty: Ty, enum_id: usize, tag: usize, args: Vec<Expr>) -> Expr {
        expr(ty, ExprKind::Variant { enum_id, tag, args })
    }

    fn variant_pat(enum_id: usize, tag: usize, args: Vec<MatchPat>) -> MatchPat {
        MatchPat::Variant { enum_id, tag, args }
    }

    fn arm(pat: MatchPat, guard: Option<Expr>, body: Expr) -> Arm {
        Arm { pat, guard, body }
    }

    fn matched(ty: Ty, scrutinee: Expr, arms: Vec<Arm>) -> Expr {
        expr(ty, ExprKind::Match { scrutinee: Box::new(scrutinee), arms })
    }

    /// `fn describe(n: Node): string`: the arms in order. A `Leaf`; a `Pair` whose number is above 1 (a guard, and bindings
    /// the guard reads); any other `Pair` (its guard failed, so the bindings above must not matter); a `Box` by its field
    /// `b` (a record pattern).
    fn describe_function() -> Function {
        let body = matched(
            Ty::Str,
            local(0, node_ty()),
            vec![
                arm(variant_pat(0, 0, Vec::new()), None, text("leaf")),
                arm(
                    variant_pat(0, 1, vec![MatchPat::Bind(1), MatchPat::Bind(2)]),
                    Some(binary(BinOp::Gt, Ty::Bool, local(2, Ty::Int), int(1))),
                    concat(text("pair "), local(1, Ty::Str)),
                ),
                arm(variant_pat(0, 1, vec![MatchPat::Wild, MatchPat::Wild]), None, text("other pair")),
                arm(
                    variant_pat(0, 2, vec![MatchPat::Record(vec![("b".into(), MatchPat::Bind(3))])]),
                    None,
                    local(3, Ty::Str),
                ),
            ],
        );
        let mut function = function("describe", 1, Ty::Str, body);
        function.ty = Ty::Fn(vec![node_ty()], Box::new(Ty::Str));
        function.slots = 4;
        function
    }

    /// `fn boom(n: Node): string`: a `Box` whose `b` is sliced past its end (E0503), in an arm; anything else is "ok".
    fn boom_function() -> Function {
        let slice = str_native(StrOp::Slice, Ty::Str, vec![local(1, Ty::Str), int(1), int(99)]);
        let body = matched(
            Ty::Str,
            local(0, node_ty()),
            vec![
                arm(variant_pat(0, 2, vec![MatchPat::Record(vec![("b".into(), MatchPat::Bind(1))])]), None, slice),
                arm(MatchPat::Wild, None, text("ok")),
            ],
        );
        let mut function = function("boom", 1, Ty::Str, body);
        function.ty = Ty::Fn(vec![node_ty()], Box::new(Ty::Str));
        function.slots = 2;
        function
    }

    /// `fn plus_one(o: Option[int]): Option[int] = Some(try o + 1)`: `None` comes back unchanged (`try` returns it).
    fn plus_one_function() -> Function {
        let option = option_of(Ty::Int);
        let carried = expr(Ty::Int, ExprKind::Try { operand: Box::new(local(0, option.clone())), ok_tag: 1 });
        let body = variant_of(option.clone(), 1, 1, vec![binary(BinOp::Add, Ty::Int, carried, int(1))]);
        let mut function = function("plus_one", 1, option.clone(), body);
        function.ty = Ty::Fn(vec![option.clone()], Box::new(option));
        function.slots = 1;
        function
    }

    fn pair_of(text_item: &str, number: i64) -> Expr {
        variant_of(node_ty(), 0, 1, vec![text(text_item), int(number)])
    }

    /// Enums with payloads on the JIT: construction, guards and bindings, a record pattern, a nested tuple pattern, and
    /// the structural `==` and `<` of enums (ADR 0015). The output is checked against the interpreter.
    fn nodes_program() -> Program {
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: pair_of("x", 1) },
                Stmt::Let { slot: 1, value: pair_of("y", 2) },
                Stmt::Let { slot: 2, value: variant_of(node_ty(), 0, 2, vec![big_of(1, "bb")]) },
                Stmt::Let { slot: 3, value: variant_of(node_ty(), 0, 0, Vec::new()) },
                Stmt::Expr(print(call(1, Ty::Str, vec![local(0, node_ty())]))),
                Stmt::Expr(print(call(1, Ty::Str, vec![local(1, node_ty())]))),
                Stmt::Expr(print(call(1, Ty::Str, vec![local(2, node_ty())]))),
                Stmt::Expr(print(call(1, Ty::Str, vec![local(3, node_ty())]))),
                Stmt::Expr(print(binary(BinOp::Eq, Ty::Bool, local(0, node_ty()), pair_of("x", 1)))),
                Stmt::Expr(print(binary(BinOp::Lt, Ty::Bool, local(0, node_ty()), local(1, node_ty())))),
                Stmt::Expr(print(binary(BinOp::Lt, Ty::Bool, local(3, node_ty()), local(0, node_ty())))),
                Stmt::Expr(print(matched(
                    Ty::Str,
                    tuple_of(vec![local(3, node_ty()), local(1, node_ty())]),
                    vec![
                        arm(
                            MatchPat::Tuple(vec![
                                variant_pat(0, 0, Vec::new()),
                                variant_pat(0, 1, vec![MatchPat::Bind(4), MatchPat::Wild]),
                            ]),
                            None,
                            local(4, Ty::Str),
                        ),
                        arm(MatchPat::Wild, None, text("no")),
                    ],
                ))),
            ],
            None,
        );
        let main = Function { slots: 5, ..function("main", 0, Ty::Unit, body) };
        Program { enums: vec![node_enum(), option_enum()], ..program(vec![main, describe_function()], 0) }
    }

    #[test]
    fn enum_values_and_matches_agree_with_the_interpreter_and_release_their_objects() {
        let program = nodes_program();
        let expected = agree(&program).expect("the interpreter runs the program");
        assert_eq!(expected, "other pair\npair y\nbb\nleaf\ntrue\ntrue\ntrue\ny\n", "the arms are taken in order");
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert_eq!(outcome.as_deref(), Ok(expected.as_str()));
        assert_eq!(live_in_run, 0, "the run leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    #[test]
    fn a_try_that_returns_none_and_one_that_carries_its_payload_agree_with_the_interpreter() {
        let option = option_of(Ty::Int);
        let body = block(
            vec![
                Stmt::Expr(print(call(1, option.clone(), vec![variant_of(option.clone(), 1, 1, vec![int(3)])]))),
                Stmt::Expr(print(call(1, option.clone(), vec![variant_of(option.clone(), 1, 0, Vec::new())]))),
            ],
            None,
        );
        let main = Function { slots: 0, ..function("main", 0, Ty::Unit, body) };
        let program =
            Program { enums: vec![node_enum(), option_enum()], ..program(vec![main, plus_one_function()], 0) };
        let expected = agree(&program).expect("the interpreter runs the program");
        assert_eq!(expected, "Some(4)\nNone\n");
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert_eq!(outcome.as_deref(), Ok(expected.as_str()));
        assert_eq!(live_in_run, 0, "the run leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    #[test]
    fn a_panic_in_a_match_arm_releases_the_objects_of_the_frames() {
        // print(boom(Pair)) prints "ok"; print(boom(Box with \"abc\")) slices past the end inside the arm.
        let big = variant_of(node_ty(), 0, 2, vec![big_of(2, "abc")]);
        let body = block(
            vec![
                Stmt::Let { slot: 0, value: big },
                Stmt::Expr(print(call(1, Ty::Str, vec![pair_of("x", 1)]))),
                Stmt::Expr(print(call(1, Ty::Str, vec![local(0, node_ty())]))),
            ],
            None,
        );
        let main = Function { slots: 1, ..function("main", 0, Ty::Unit, body) };
        let program = Program { enums: vec![node_enum(), option_enum()], ..program(vec![main, boom_function()], 0) };
        let panic = agree(&program).expect_err("the slice is out of range");
        assert_eq!(panic.code, "E0503");
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert!(outcome.is_err(), "the run panics");
        assert_eq!(live_in_run, 0, "the panic leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    #[test]
    fn min_and_max_of_enums_and_tuples_agree_with_the_interpreter() {
        // `min` and `max` take the structural order of ADR 0015: the variant's declaration order, then its payload.
        let pair = |text_item: &str, number: i64| pair_of(text_item, number);
        let tuples = |a: i64, b: &str| tuple_of(vec![int(a), text(b)]);
        let body = block(
            vec![
                Stmt::Expr(print(builtin_call(Builtin::Min, node_ty(), vec![pair("y", 2), pair("x", 1)]))),
                Stmt::Expr(print(builtin_call(
                    Builtin::Max,
                    node_ty(),
                    vec![pair("y", 2), variant_of(node_ty(), 0, 0, Vec::new())],
                ))),
                Stmt::Expr(print(builtin_call(
                    Builtin::Min,
                    Ty::Tuple(vec![Ty::Int, Ty::Str]),
                    vec![tuples(2, "a"), tuples(1, "z")],
                ))),
                Stmt::Expr(print(builtin_call(
                    Builtin::Max,
                    Ty::Tuple(vec![Ty::Int, Ty::Str]),
                    vec![tuples(2, "a"), tuples(2, "b")],
                ))),
            ],
            None,
        );
        let main = Function { slots: 0, ..function("main", 0, Ty::Unit, body) };
        let program = Program { enums: vec![node_enum(), option_enum()], ..program(vec![main], 0) };
        let expected = agree(&program).expect("the interpreter runs the program");
        assert_eq!(expected.lines().count(), 4, "one line per print: {expected}");
        let (outcome, live_in_run, delta) = run_counting(&program);
        assert_eq!(outcome.as_deref(), Ok(expected.as_str()));
        assert_eq!(live_in_run, 0, "the run leaves objects alive");
        assert_eq!(delta, 0, "the compiled program leaves objects alive");
    }

    /// The program of the initializer `divide`, which makes the lambda `fn(a, b) a OP b` (function 1); the initializer is
    /// function 0 and sets the one global.
    fn op_program(op: BinOp) -> Program {
        let fn_ty = Ty::Fn(vec![Ty::Int, Ty::Int], Box::new(Ty::Int));
        let lam =
            lambda_function(2, Vec::new(), Vec::new(), 2, binary(op, Ty::Int, local(0, Ty::Int), local(1, Ty::Int)));
        let init = function("divide", 0, fn_ty.clone(), lambda_value(1, fn_ty, Vec::new()));
        Program {
            shader_functions: Vec::new(),
            functions: vec![init, lam],
            global_count: 1,
            inits: vec![(0, 0)],
            fonts: None,
            system_fonts: std::sync::Arc::default(),
            unknown_fonts: Vec::new(),
            main: None,
            enums: Vec::new(),
            tests: Vec::new(),
            components: Vec::new(),
            sources: Vec::new(),
            compiled_files: Vec::new(),
            shaders: Default::default(),
            images: Default::default(),
            root_dir: Default::default(),
        }
    }

    #[test]
    fn a_pinned_closure_keeps_the_unit_of_its_code_alive_until_it_is_released() {
        // ADR 0053, points 6 and 7: the closure is made by A's code. B changes the lambda, so A's entries leave the cache;
        // the closure still runs A's code, and A's unit is freed only when the closure is released.
        let fn_ty = Ty::Fn(vec![Ty::Int, Ty::Int], Box::new(Ty::Int));
        let mut cache = JitCache::default();
        let mono_a = kachel_ir::monomorphize(&op_program(BinOp::Div), &[]);
        let a = Compiled::compile_with(&mono_a, &mut cache).expect("A compiles");
        let mut globals = vec![0i64; a.global_words];
        let mut out = Vec::new();
        let mut ctx = JitCtx::new(a.tables.as_ptr(), globals.as_mut_ptr(), &mut out, false, std::ptr::null_mut(), None);
        let mut value = [0u64; 1];
        call_shim(a.inits[0].1, &mut ctx, std::ptr::null(), value.as_mut_ptr());
        let closure = value[0];
        a.pin_closures(&value, kachel_rt::type_info(&fn_ty));
        assert_eq!(cache.live_units(), 1, "A's unit");

        let mono_b = kachel_ir::monomorphize(&op_program(BinOp::Mul), &[]);
        let _b = Compiled::compile_with(&mono_b, &mut cache).expect("B compiles");
        assert_eq!(cache.live_units(), 2, "A's unit, kept by the pinned closure, and B's");

        drop(a);
        assert_eq!(cache.live_units(), 2, "the pinned closure keeps A's unit after A is dropped");
        let sig = [kachel_rt::type_info(&Ty::Int), kachel_rt::type_info(&Ty::Int), kachel_rt::type_info(&Ty::Int)];
        let mut ret = [0u64];
        // SAFETY: the context is the run's, `closure` is a live closure object of it (we hold its reference), and the
        // words match `sig`.
        let code = unsafe { kachel_rt::call_closure(&mut ctx.rt, closure, &sig, &[7, 2], &mut ret) };
        assert_eq!(code, kachel_rt::OK);
        assert_eq!(ret[0], 3, "the old code runs: 7 / 2");

        // SAFETY: the reference the initializer gave us is released once.
        unsafe { kachel_rt::release(closure) };
        assert_eq!(cache.live_units(), 1, "the released closure frees A's unit; B's stays");
    }
}
