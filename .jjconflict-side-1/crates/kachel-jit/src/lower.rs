//! Lowering of the typed IR to Cranelift IR (ADR 0039).
//!
//! Every reached function is compiled once with the `tail` calling convention: its first parameter is the context
//! pointer, then the words of each non-unit parameter; the words of its result are its return values. A call of a
//! Kachel function is followed by a check of the panic flag: when it is set, the caller adds its frame and returns. A
//! panic site records the panic and returns. Both paths are cold blocks.
//!
//! The functions are the instances of a `MonoProgram` (ADR 0044): a `FnId` in this module is an instance index, and the
//! Cranelift name of an instance is `kachel_{index}_{name}`. A body has no type variables, so its types are read as they
//! are.
//!
//! A value is its words, in the layout of ADR 0036 (`leaves`): one Cranelift value per word. A tuple or record with at
//! most `UNBOXED_WORDS` words is unboxed, its items' words inline; a larger one is one pointer to a boxed object (ADR
//! 0045).
//!
//! The value of an expression is `Out`: its words, unit (no value), or diverged (the control flow left the function, by
//! `return` or a panic path, so the code after it is not emitted).

mod collections;

use crate::keys::{closure_word, instance_keys};
use crate::perf_map;
use crate::rc::{self, RcPlan, Read};
use crate::runtime::{self, ChildSite, ClosureSite, ElementSite, FrameSite, JitCtx, PanicSite, SignalSite, Tables};
use crate::unit::CodeUnit;
use crate::{ClosureEntry, EntryKey, JitCache, JitError};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    types, AbiParam, Block, BlockArg, FuncRef, InstBuilder, MemFlagsData, SigRef, Signature, StackSlot, StackSlotData,
    StackSlotKind, TrapCode, UserFuncName, Value,
};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{ArenaMemoryProvider, JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use kachel_diag::Span;
use kachel_ir::{
    builtin_signature, native_type_args, runs_on_words, Arm, BinOp, Builtin, Child, DecodeEnums, ElementKind, Expr,
    ExprKind, FnId, Function, JsonSchema, Literal, MatchPat, MonoProgram, Native, PathStep, RefusalKind, Stmt, StrPart,
    Ty,
};
use kachel_rt::subst;
use kachel_rt::REF_COUNT_OFFSET;
use kachel_rt::{
    NativeFn, Part, TypeInfo, BOXED_BODY, CLOSURE_CODE, CLOSURE_ENV, CLOSURE_FUNC, UNBOXED_WORDS, VARIANT_BODY,
    VARIANT_TAG,
};
use std::collections::HashMap;
use std::mem::offset_of;
use std::rc::Rc;
use std::sync::Arc;

/// The test-only switch that refuses a polymorphic recursion in the JIT, as the first version of ADR 0050 did (E0017). Set
/// in the `env` file of the two fixtures that name the refusal; `compile` reads it, and nothing else does.
pub const REFUSE_POLYMORPHIC_RECURSION: &str = "KACHEL_JIT_REFUSE_POLYMORPHIC_RECURSION";

/// The switch of the aarch64 cross check (ADR 0059, point 3): when it is set, every compilation that succeeded on the host
/// is also lowered for aarch64 (`cross_check`), and a failure is reported on stderr. Nothing is linked or run for it.
pub const CROSS_CHECK: &str = "KACHEL_JIT_CROSS_CHECK";

/// An entry point the code can be called at from Rust (ADR 0049): its shim, the number of words of its arguments and of
/// its result, and its result type (the type of the value a call gives back).
#[derive(Clone)]
pub(crate) struct Entry {
    pub shim: *const u8,
    pub arg_words: usize,
    pub ret_words: usize,
    pub ret: Ty,
}

/// What lowering produces: the module that owns the code, the tables of the panic sites, and the addresses of the shims.
pub(crate) struct Product {
    pub module: JITModule,
    /// The key of each instance of the program.
    pub keys: Vec<u64>,
    /// The code of the functions this compilation made, by instance key: the address, the signature, and the borrow flags
    /// of its parameters (ADR 0044, Part B; ADR 0054, point 4).
    pub compiled: Vec<(u64, usize, Signature, Vec<bool>)>,
    /// The addresses of the closure entries and adapters the module defines.
    pub closures: Vec<usize>,
    /// The closure entries of this compilation, when the compile asked for them (`table`, see `closure_table`).
    pub closure_table: Vec<ClosureEntry>,
    /// The units of the cached code this module calls (ADR 0053, point 6).
    pub deps: Vec<Arc<CodeUnit>>,
    /// Whether the module calls the interpreter (an interpreter call site, ADR 0050), its own or a dependency's.
    pub interp: bool,
    /// The initializers that run, in order: (global index, the shim of the function that computes it).
    pub inits: Vec<(usize, *const u8)>,
    /// The entry point of each given entry, by the function of the program (the initializers are not in it).
    pub shims: HashMap<FnId, Entry>,
    /// The entry point of each component instance of the mono program (`MonoProgram::component_instances`), by instance.
    pub instance_shims: HashMap<usize, Entry>,
    /// The Kachel name and the Cranelift IR text of each compiled function, in the order they were compiled (shims excluded).
    pub clif: Vec<(String, String)>,
    /// The functions and lambdas compiled here (not the cached ones).
    pub compiled_instances: usize,
    /// Where each global lives in the globals array (see `GlobalLayout`).
    pub globals: GlobalLayout,
}

/// The place of each top-level let in the globals array: a global takes one word per word of its value (ADR 0045).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GlobalLayout {
    /// The first word of each global, by global index.
    pub base: Vec<usize>,
    /// The number of words of the whole array.
    pub words: usize,
    /// The words that hold reference-counted objects: the run releases them when it ends.
    pub counted: Vec<usize>,
}

/// One word of a value's layout: its machine type, and whether it is a reference-counted object (ADR 0043).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Leaf {
    pub t: types::Type,
    pub counted: bool,
}

/// A declared Kachel function: its Cranelift id and the Kachel types of its parameters and result.
#[derive(Clone)]
struct Declared {
    id: FuncId,
    params: Vec<Ty>,
    ret: Ty,
}

/// The code of an instance that an earlier compilation made and the cache keeps (ADR 0044, Part B): its address in the
/// module that owns it, and its signature (the context, then the machine parameters, as `Unit::signature` makes it).
#[derive(Clone)]
pub(crate) struct CachedFn {
    pub addr: usize,
    pub signature: Signature,
    /// Per parameter: whether the code borrows it (ADR 0054, point 4). A caller passes a borrowed argument without a
    /// reference and releases it itself. The flags follow from the instance's body and its callees, as its key does.
    pub borrowed: Vec<bool>,
    /// The unit that owns the code (ADR 0053, point 6): the code is alive while the cache or a pin holds the unit.
    pub unit: Arc<CodeUnit>,
}

/// A function to call: declared in this module, or cached (called by its absolute address).
#[derive(Clone)]
enum Callee {
    Local(FuncId),
    Cached(CachedFn),
}

/// A function this compilation made, with what the cache needs of it.
struct CompiledFn {
    fid: FnId,
    id: FuncId,
    signature: Signature,
    borrowed: Vec<bool>,
}

/// The code of a function value (ADR 0044, Part B): the closure entry, which takes the closure object after the context
/// (`ctx, closure, params...`), and the adapter, which the run's callback calls with the words of the arguments.
#[derive(Clone, Copy)]
struct ClosureCode {
    entry: FuncId,
    adapter: FuncId,
}

/// What a function value is. A lambda is its own closure entry; a function item used as a value enters through a
/// wrapper that drops the closure and calls the item; a built-in used as a value at a type gets a wrapper per type.
#[derive(Clone, PartialEq, Eq, Hash)]
enum ClosureKey {
    Lambda(usize),
    Item(usize),
    /// The built-in and the type it is used at, as text (a `Ty` is not hashed).
    Builtin(String),
}

/// A closure entry that is declared and still to compile.
enum ClosureJob {
    Lambda(usize),
    Item(usize),
    Builtin(Builtin, Ty),
}

/// The address space a unit reserves for its code (ADR 0035, point 13). The functions of a unit reach each other with 32
/// bits, so they must lie within 2 GiB; mappings of their own can be further apart. A reservation takes no memory, only the
/// pages that are filled do.
const CODE_RESERVE: usize = 1 << 30;

/// The whole compilation: the module, and the functions declared and still to compile.
struct Unit<'p, M: Module = JITModule> {
    mono: &'p MonoProgram,
    module: M,
    ptr: types::Type,
    tables: Tables,
    funcs: HashMap<FnId, Declared>,
    pending: Vec<FnId>,
    /// The closure entries declared and not compiled yet, with their Cranelift ids.
    pending_closures: Vec<(FuncId, ClosureJob)>,
    /// The closure code of each function value that the program makes (one per key).
    closures: HashMap<ClosureKey, ClosureCode>,
    /// The environment parts of each lambda instance, as its first creation site made them (for the closure table).
    lambda_env: HashMap<usize, Vec<Part>>,
    /// The Kachel name and the CLIF text of each compiled function, in compile order (see `Product::clif`).
    clif: Vec<(String, String)>,
    /// Whether `clif` gets the text: only a compilation that asks for it (`dump_clif`) builds it.
    want_clif: bool,
    /// The size in bytes of the machine code of each defined function, by its id (for the perf map, `perf_map`).
    code_sizes: HashMap<FuncId, usize>,
    panic_fn: FuncId,
    push_frame_fn: FuncId,
    print_int_fn: FuncId,
    print_bool_fn: FuncId,
    /// The helpers declared on their first use, by name (see `Unit::helper`).
    helpers: HashMap<&'static str, FuncId>,
    /// The instance keys of the program (`keys::instance_keys`), and the code of the instances the cache has.
    keys: Vec<u64>,
    cached: HashMap<u64, CachedFn>,
    /// The functions this compilation made, and the number of instances it compiled (functions and lambdas).
    compiled: Vec<CompiledFn>,
    compiled_count: usize,
    /// The closure entries and adapters this module defines (`Product::closures`).
    closure_ids: Vec<FuncId>,
    /// The units of the cached code the module calls, and whether it calls the interpreter (`Product::deps`, `interp`).
    deps: Vec<Arc<CodeUnit>>,
    interp: bool,
    /// The first word of each global in the globals array (`GlobalLayout::base`).
    global_base: Vec<usize>,
    /// Whether the code runs in a session (`Compiled::compile_session`): a service call is compiled only then (E0017).
    session: bool,
    /// The borrow signature of each instance of the program (`borrow_table`), by instance index (ADR 0054, point 4).
    sigs: Rc<Vec<Vec<bool>>>,
}

/// Compiles the initializers of `mono` and the functions reached from them and from its entries. An instance whose key
/// `cache` has is not compiled again: its code is called by its absolute address (ADR 0044, Part B). The instances
/// compiled here are added to the cache. `want_clif` asks for the CLIF text of each function (`Product::clif`).
pub(crate) fn compile(
    mono: &MonoProgram,
    cache: &mut JitCache,
    session: bool,
    want_clif: bool,
) -> Result<Product, JitError> {
    // The layouts of the enums are read from the installed declarations (`leaves`), so they are installed first.
    kachel_ir::install_enum_defs(&mono.enums);
    if let Some(refused) = &mono.refused {
        let what = match refused.kind {
            RefusalKind::PolymorphicRecursion => {
                format!("the polymorphic recursion of `{}` (its types grow at each call)", refused.function)
            }
            RefusalKind::PolymorphicLocal => {
                "a polymorphic local that a lambda captures (its copies per use are not captured yet)".to_string()
            }
            RefusalKind::DynamicUse => format!(
                "a dynamic function (a polymorphic recursion, ADR 0050) used as a value, a component or a root: `{}`",
                refused.function
            ),
        };
        return Err(unsupported(what, &refused.file, &refused.span));
    }
    // A dynamic function runs on the interpreter (ADR 0050, Amendment). A test refuses the polymorphic recursion instead, as
    // the E0017 of the first version did: the two fixtures that name that refusal set the switch in their `env` file.
    if std::env::var_os(REFUSE_POLYMORPHIC_RECURSION).is_some() {
        if let Some(call) = &mono.polymorphic_recursion {
            let what = format!("the polymorphic recursion of `{}` (its types grow at each call)", call.function);
            return Err(unsupported(what, &call.file, &call.span));
        }
    }
    // The cache keeps the code of the instances the new program has (ADR 0053, point 5): the others are dropped before the
    // compilation. Their units stay alive while a pin or a unit that calls them holds them.
    let keys = instance_keys(mono);
    let wanted: std::collections::HashSet<u64> = keys.iter().copied().collect();
    cache.code.retain(|key, _| wanted.contains(key));
    let globals = global_layout(mono)?;
    // The code of an instance reads the globals at their words, so cached code is only valid while the globals it was
    // compiled with keep their words. A global that is new (past the old ones) is read by no cached code.
    let kept = cache.globals.iter().zip(&globals.base).all(|(old, new)| old == new);
    if !kept {
        cache.code.clear();
    }
    cache.globals = globals.base.clone();
    // The inits are the initializers that run (sources are left out, ADR 0027), and the entries are the given roots.
    let roots = roots_of(mono);

    // The tables are taken out of the cache while this compilation runs, and put back whatever happens: the code in
    // the cache refers to their indices and owns their literals.
    let tables = std::mem::take(&mut *cache.tables.borrow_mut());
    let mut unit = Unit::new(mono, keys.clone(), cache.code.clone(), tables, session);
    unit.global_base = globals.base.clone();
    unit.want_clif = want_clif;
    let outcome = unit.lower_roots(&roots);
    *cache.tables.borrow_mut() = std::mem::take(&mut unit.tables);
    let (inits, shims, instance_shims, compiled) = outcome?;
    let closures = unit.closure_ids.iter().map(|id| unit.module.get_finalized_function(*id) as usize).collect();
    let closure_table = closure_table(&unit, mono, &keys);
    if std::env::var_os(CROSS_CHECK).is_some() {
        if let Err(e) = cross_check(mono, &roots, &globals, session) {
            // A compile that is cancelled during the check (a reload, or the end of the program) is no failure of the check.
            if crate::pending::cancelled() {
                return Err(JitError::Cancelled);
            }
            kachel_ir::logged_eprintln!("warning[W0012]: the aarch64 cross check failed: {e}");
        }
    }
    Ok(Product {
        module: unit.module,
        keys,
        compiled,
        closures,
        closure_table,
        deps: unit.deps,
        interp: unit.interp,
        inits,
        shims,
        instance_shims,
        clif: unit.clif,
        compiled_instances: unit.compiled_count,
        globals,
    })
}

/// The entry points the code of `mono` is compiled from: the initializers, the given entries, and the component instances.
pub(crate) fn roots_of(mono: &MonoProgram) -> Vec<FnId> {
    mono.inits
        .iter()
        .map(|(_, f)| *f)
        .chain(mono.entries.iter().map(|(_, f)| *f))
        .chain(mono.component_instances.iter().copied())
        .collect()
}

/// Lowers `roots` of `mono` for aarch64 (ADR 0059, point 3) with the flags of the host compilation, into an object module
/// that nothing links or runs. The tables of the cache are not used: the lowering starts from fresh tables and no cached
/// code. A failure of the lowering is returned as text.
pub(crate) fn cross_check(
    mono: &MonoProgram,
    roots: &[FnId],
    globals: &GlobalLayout,
    session: bool,
) -> Result<(), String> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").map_err(|e| format!("{e:?}"))?;
    // The frame pointers are preserved as on the host (ADR 0039, point 4).
    flags.set("preserve_frame_pointers", "true").map_err(|e| format!("{e:?}"))?;
    let isa = cranelift_codegen::isa::lookup_by_name("aarch64-unknown-linux-gnu")
        .map_err(|e| format!("{e:?}"))?
        .finish(settings::Flags::new(flags))
        .map_err(|e| format!("{e:?}"))?;
    let builder = ObjectBuilder::new(isa, "kachel", default_libcall_names()).map_err(|e| format!("{e:?}"))?;
    let mut unit = Unit::with_module(
        ObjectModule::new(builder),
        mono,
        instance_keys(mono),
        HashMap::new(),
        Tables::default(),
        session,
    );
    unit.global_base = globals.base.clone();
    unit.define_roots(roots).map_err(|e| format!("{e:?}"))?;
    unit.module.finish().emit().map_err(|e| format!("{e:?}"))?;
    Ok(())
}

/// The layout of the globals: each global takes the words of its initializer's value. A source (no initializer) takes
/// one word that nothing reads. A global with no initializer that is not a source is an embedded let that nothing reads
/// (see `monomorphize`): it takes no word.
pub(crate) fn global_layout(mono: &MonoProgram) -> Result<GlobalLayout, JitError> {
    let mut init: Vec<Option<FnId>> = vec![None; mono.global_count];
    for (global, fid) in &mono.inits {
        init[*global] = Some(*fid);
    }
    let mut layout = GlobalLayout::default();
    for (global, slot) in init.into_iter().enumerate() {
        layout.base.push(layout.words);
        let Some(fid) = slot else {
            if mono.source_of(global).is_some() {
                layout.words += 1;
            }
            continue;
        };
        let function = &mono.instances[fid].func;
        let leaves = leaves(&function.body.ty, &function.file, &function.body.span)?;
        for (i, leaf) in leaves.iter().enumerate() {
            if leaf.counted {
                layout.counted.push(layout.words + i);
            }
        }
        layout.words += leaves.len();
    }
    Ok(layout)
}

impl<'p> Unit<'p, JITModule> {
    /// Declares and compiles the roots, builds their shims, and finalizes the module. Returns the inits and the shims
    /// (their addresses), and the code of the instances this compilation made, by key.
    #[allow(clippy::type_complexity)]
    fn lower_roots(
        &mut self,
        roots: &[FnId],
    ) -> Result<
        (Vec<(usize, *const u8)>, HashMap<FnId, Entry>, HashMap<usize, Entry>, Vec<(u64, usize, Signature, Vec<bool>)>),
        JitError,
    > {
        let shim_ids = self.define_roots(roots)?;
        self.module.finalize_definitions().unwrap_or_else(|e| panic!("the JIT cannot link its functions: {e}"));
        if perf_map::enabled() {
            self.write_perf_map();
        }
        let mono = self.mono;
        let inits = mono.inits.iter().map(|(g, f)| (*g, self.module.get_finalized_function(shim_ids[f]))).collect();
        let mut shims = HashMap::new();
        for (f, i) in &mono.entries {
            let shim = self.module.get_finalized_function(shim_ids[i]);
            shims.insert(*f, self.entry_of(*i, shim)?);
        }
        let mut instance_shims = HashMap::new();
        for &i in &mono.component_instances {
            let shim = self.module.get_finalized_function(shim_ids[&i]);
            instance_shims.insert(i, self.entry_of(i, shim)?);
        }
        let compiled = self
            .compiled
            .iter()
            .map(|c| {
                (
                    self.keys[c.fid],
                    self.module.get_finalized_function(c.id) as usize,
                    c.signature.clone(),
                    c.borrowed.clone(),
                )
            })
            .collect();
        Ok((inits, shims, instance_shims, compiled))
    }

    fn new(
        mono: &'p MonoProgram,
        keys: Vec<u64>,
        cached: HashMap<u64, CachedFn>,
        tables: Tables,
        session: bool,
    ) -> Unit<'p, JITModule> {
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").expect("`opt_level` is a setting of Cranelift");
        // Cranelift checks the code it is given: this finds our mistakes, so tests and debug builds keep it. It is a sixth
        // of the compile time, which a release build leaves out (ADR 0035, point 11).
        flags
            .set("enable_verifier", if cfg!(debug_assertions) { "true" } else { "false" })
            .expect("a setting of Cranelift");
        // Cranelift's x86_64 tail calls rely on frame pointers (ADR 0039, point 4).
        flags.set("preserve_frame_pointers", "true").expect("`preserve_frame_pointers` is a setting of Cranelift");
        let isa = cranelift_native::builder()
            .expect("the host architecture is supported by Cranelift")
            .finish(settings::Flags::new(flags))
            .expect("the host ISA is built with the default flags");
        let mut builder = JITBuilder::with_isa(isa, default_libcall_names());
        // Without a reservation a program still runs wherever the kernel puts its mappings near each other.
        if let Ok(arena) = ArenaMemoryProvider::new_with_size(CODE_RESERVE) {
            builder.memory_provider(Box::new(arena));
        }
        builder.symbol("kachel_jit_new_state", runtime::kachel_jit_new_state as *const u8);
        builder.symbol("kachel_jit_new_derived", runtime::kachel_jit_new_derived as *const u8);
        builder.symbol("kachel_jit_signal_read", runtime::kachel_jit_signal_read as *const u8);
        builder.symbol("kachel_jit_service", runtime::kachel_jit_service as *const u8);
        builder.symbol("kachel_jit_interp_call", runtime::kachel_jit_interp_call as *const u8);
        builder.symbol("kachel_jit_write_state", runtime::kachel_jit_write_state as *const u8);
        builder.symbol("kachel_jit_binding", runtime::kachel_jit_binding as *const u8);
        builder.symbol("kachel_jit_element", runtime::kachel_jit_element as *const u8);
        builder.symbol("kachel_jit_children", runtime::kachel_jit_children as *const u8);
        builder.symbol("kachel_jit_panic", runtime::kachel_jit_panic as *const u8);
        builder.symbol("kachel_jit_panic_text", runtime::kachel_jit_panic_text as *const u8);
        builder.symbol("kachel_jit_push_frame", runtime::kachel_jit_push_frame as *const u8);
        builder.symbol("kachel_jit_print_int", runtime::kachel_jit_print_int as *const u8);
        builder.symbol("kachel_jit_print_bool", runtime::kachel_jit_print_bool as *const u8);
        builder.symbol("kachel_jit_print_words", runtime::kachel_jit_print_words as *const u8);
        builder.symbol("kachel_jit_fmod", runtime::kachel_jit_fmod as *const u8);
        builder.symbol("kachel_jit_float_order", runtime::kachel_jit_float_order as *const u8);
        builder.symbol("kachel_jit_native_panic", runtime::kachel_jit_native_panic as *const u8);
        builder.symbol("kachel_jit_retain", runtime::kachel_jit_retain as *const u8);
        builder.symbol("kachel_jit_release", runtime::kachel_jit_release as *const u8);
        builder.symbol("kachel_jit_concat", runtime::kachel_jit_concat as *const u8);
        builder.symbol("kachel_jit_equal", runtime::kachel_jit_equal as *const u8);
        builder.symbol("kachel_jit_order", runtime::kachel_jit_order as *const u8);
        builder.symbol("kachel_jit_closure_new", runtime::kachel_jit_closure_new as *const u8);
        builder.symbol("kachel_jit_boxed_new", runtime::kachel_jit_boxed_new as *const u8);
        builder.symbol("kachel_jit_json_decode", runtime::kachel_jit_json_decode as *const u8);
        builder.symbol("kachel_jit_variant_new", runtime::kachel_jit_variant_new as *const u8);
        builder.symbol("kachel_jit_variant_new_at", runtime::kachel_jit_variant_new_at as *const u8);
        builder.symbol("kachel_jit_boxed_new_at", runtime::kachel_jit_boxed_new_at as *const u8);
        builder.symbol("kachel_jit_drop_reuse", runtime::kachel_jit_drop_reuse as *const u8);
        builder.symbol("kachel_jit_free_token", runtime::kachel_jit_free_token as *const u8);
        builder.symbol("kachel_jit_equal_words", runtime::kachel_jit_equal_words as *const u8);
        builder.symbol("kachel_jit_order_words", runtime::kachel_jit_order_words as *const u8);
        builder.symbol("kachel_jit_array_new", runtime::kachel_jit_array_new as *const u8);
        builder.symbol("kachel_jit_push", runtime::kachel_jit_push as *const u8);
        builder.symbol("kachel_jit_index_panic", runtime::kachel_jit_index_panic as *const u8);
        builder.symbol("kachel_jit_update", runtime::kachel_jit_update as *const u8);
        builder.symbol("kachel_jit_map_len", runtime::kachel_jit_map_len as *const u8);
        builder.symbol("kachel_jit_map_item", runtime::kachel_jit_map_item as *const u8);
        Unit::with_module(JITModule::new(builder), mono, keys, cached, tables, session)
    }

    /// Appends the defined Kachel functions of this module to the perf map (`perf_map`), after the module is finalized.
    /// A function whose size was not recorded gets size 0. A write error is reported on stderr and ignored: the perf
    /// map is a diagnostic, and the program must run without it.
    fn write_perf_map(&self) {
        let functions: Vec<(usize, usize, String)> = self
            .module
            .declarations()
            .get_functions()
            .filter(|(_, decl)| decl.linkage == Linkage::Local)
            .filter_map(|(id, decl)| {
                let name = decl.name.clone()?;
                let start = self.module.get_finalized_function(id) as usize;
                Some((start, self.code_sizes.get(&id).copied().unwrap_or(0), name))
            })
            .collect();
        if let Err(e) = perf_map::append(&functions).and_then(|()| perf_map::dump_code(&functions)) {
            kachel_ir::logged_eprintln!("warning[W0013]: cannot write the perf map: {e}");
        }
    }
}

impl<'p, M: Module> Unit<'p, M> {
    /// Declares and compiles the roots and builds their shims, and returns the Cranelift ids of the shims by root. Nothing
    /// is finalized here: a module that has addresses (`lower_roots`) finalizes it after this.
    fn define_roots(&mut self, roots: &[FnId]) -> Result<HashMap<FnId, FuncId>, JitError> {
        for &root in roots {
            self.declare_root(root)?;
        }
        self.compile_pending()?;
        let mut shim_ids: HashMap<FnId, FuncId> = HashMap::new();
        for &root in roots {
            if let std::collections::hash_map::Entry::Vacant(slot) = shim_ids.entry(root) {
                slot.insert(self.shim(root)?);
            }
        }
        Ok(shim_ids)
    }

    /// The entry of instance `instance` whose shim is `shim`: the words of its parameters and of its value.
    fn entry_of(&self, instance: usize, shim: *const u8) -> Result<Entry, JitError> {
        let function = &self.mono.instances[instance].func;
        let (file, span) = (&function.file, &function.body.span);
        let (params, _) = fn_type(&function.ty, file, span)?;
        let arg_words =
            params.iter().map(|param| leaves(param, file, span).map(|l| l.len())).sum::<Result<usize, JitError>>()?;
        let ret = function.body.ty.to_ty();
        let ret_words = leaves(&ret, file, span)?.len();
        Ok(Entry { shim, arg_words, ret_words, ret })
    }

    /// The unit over `module`, with the imports the code calls (the helpers of the runtime and the panic and frame
    /// functions). A JIT unit is built over a `JITModule`; a cross check over another module (`cross_check`).
    fn with_module(
        mut module: M,
        mono: &'p MonoProgram,
        keys: Vec<u64>,
        cached: HashMap<u64, CachedFn>,
        tables: Tables,
        session: bool,
    ) -> Unit<'p, M> {
        let ptr = module.target_config().pointer_type();
        let panic_fn = declare_import(&mut module, "kachel_jit_panic", &[ptr, types::I32]);
        let push_frame_fn = declare_import(&mut module, "kachel_jit_push_frame", &[ptr, types::I32]);
        let print_int_fn = declare_import(&mut module, "kachel_jit_print_int", &[ptr, types::I64]);
        let print_bool_fn = declare_import(&mut module, "kachel_jit_print_bool", &[ptr, types::I8]);
        Unit {
            mono,
            module,
            ptr,
            tables,
            keys,
            cached,
            compiled: Vec::new(),
            compiled_count: 0,
            closure_ids: Vec::new(),
            deps: Vec::new(),
            interp: false,
            funcs: HashMap::new(),
            pending: Vec::new(),
            pending_closures: Vec::new(),
            closures: HashMap::new(),
            lambda_env: HashMap::new(),
            clif: Vec::new(),
            want_clif: false,
            code_sizes: HashMap::new(),
            panic_fn,
            push_frame_fn,
            print_int_fn,
            print_bool_fn,
            helpers: HashMap::new(),
            global_base: Vec::new(),
            session,
            sigs: Rc::new(borrow_table(mono)),
        }
    }

    /// The globals as the interpreter reads them when it runs a dynamic function (`InterpSite::globals`): the first word and
    /// the type of each global that has an initializer and is not a source. A global whose type has a function, a signal or
    /// an element is refused: such a value is not shared with the interpreter (`crosses_to_interp`).
    fn interp_globals(&self, file: &str, span: &Span) -> Result<Vec<Option<(usize, &'static TypeInfo)>>, JitError> {
        let mono = self.mono;
        let mut init: Vec<Option<FnId>> = vec![None; mono.global_count];
        for (global, fid) in &mono.inits {
            init[*global] = Some(*fid);
        }
        let mut out = Vec::with_capacity(mono.global_count);
        for (global, fid) in init.iter().enumerate() {
            out.push(match (fid, mono.source_of(global)) {
                (Some(fid), None) => {
                    let ty = &mono.instances[*fid].func.body.ty;
                    if crosses_to_interp(ty) {
                        return Err(unsupported(
                            "a top-level value of a function, signal or element type, read by a dynamic function (not shared with the interpreter yet)"
                                .to_string(),
                            file,
                            span,
                        ));
                    }
                    Some((self.global_base[global], kachel_rt::type_info(ty)))
                }
                _ => None,
            });
        }
        Ok(out)
    }

    /// The import of the helper `name`, declared on its first use. A helper that a program does not use is not numbered
    /// in its CLIF, so the numbers of the other functions do not move.
    fn helper(&mut self, name: &'static str, params: &[types::Type], ret: Option<types::Type>) -> FuncId {
        if let Some(id) = self.helpers.get(name) {
            return *id;
        }
        let id = declare_import_returning(&mut self.module, name, params, ret);
        self.helpers.insert(name, id);
        id
    }

    /// Declares an entry point: an initializer, or a given entry (whose parameters are its function type's).
    fn declare_root(&mut self, fid: FnId) -> Result<(), JitError> {
        if self.funcs.contains_key(&fid) {
            return Ok(());
        }
        let function = &self.mono.instances[fid].func;
        let (params, _) = fn_type(&function.ty, &function.file, &function.body.span)?;
        let ret = function.body.ty.clone();
        self.callee(fid, &params, &ret, &function.file, &function.body.span)?;
        Ok(())
    }

    /// The Cranelift id of function `fid`, declared on its first call. The call site gives the types of the arguments.
    fn callee(&mut self, fid: FnId, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<Callee, JitError> {
        if let Some(declared) = self.funcs.get(&fid) {
            return Ok(Callee::Local(declared.id));
        }
        if let Some(code) = self.cached.get(&self.keys[fid]) {
            // The borrow flags of cached code follow from its key, so they are the flags this compilation computes.
            debug_assert!(code.borrowed == self.sigs[fid], "cached code of {fid} has other borrow flags than its body");
            self.deps.push(Arc::clone(&code.unit));
            return Ok(Callee::Cached(code.clone()));
        }
        Ok(Callee::Local(self.declare(fid, params, ret, file, span)?))
    }

    fn declare(&mut self, fid: FnId, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<FuncId, JitError> {
        // Monomorphization closes every instance; an open variable left here is a broken program, and it is refused, never
        // compiled as `unit` (70-D).
        if params.iter().any(kachel_rt::subst::has_var) || kachel_rt::subst::has_var(ret) {
            return Err(unsupported(
                format!("an unresolved type in {}", self.mono.instances[fid].func.name),
                file,
                span,
            ));
        }
        let signature = self.signature(params, ret, file, span)?;
        let name = format!("kachel_{fid}_{}", self.mono.instances[fid].func.name);
        let id = self
            .module
            .declare_function(&name, Linkage::Local, &signature)
            .unwrap_or_else(|e| panic!("the JIT cannot declare {name}: {e}"));
        self.funcs.insert(fid, Declared { id, params: params.to_vec(), ret: ret.clone() });
        self.pending.push(fid);
        Ok(id)
    }

    fn signature(&self, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<Signature, JitError> {
        let mut signature = Signature::new(CallConv::Tail);
        signature.params.push(AbiParam::new(self.ptr));
        push_params(&mut signature, params, file, span)?;
        push_results(&mut signature, ret, file, span)?;
        Ok(signature)
    }

    /// The signature of a closure entry: the context, the closure object, then the machine parameters (ADR 0044, Part B).
    fn closure_signature(&self, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<Signature, JitError> {
        let mut signature = Signature::new(CallConv::Tail);
        signature.params.push(AbiParam::new(self.ptr));
        signature.params.push(AbiParam::new(self.ptr));
        push_params(&mut signature, params, file, span)?;
        push_results(&mut signature, ret, file, span)?;
        Ok(signature)
    }

    /// Compiles the declared functions and closure entries until none is left: compiling one may declare more.
    fn compile_pending(&mut self) -> Result<(), JitError> {
        loop {
            // A cancelled compile (a reload during its compile, ADR 0110) stops between two functions.
            if crate::pending::cancelled() {
                return Err(JitError::Cancelled);
            }
            if let Some(fid) = self.pending.pop() {
                self.compile_function(fid)?;
            } else if let Some((id, job)) = self.pending_closures.pop() {
                self.compile_closure(id, job)?;
            } else {
                return Ok(());
            }
        }
    }

    fn compile_function(&mut self, fid: FnId) -> Result<(), JitError> {
        let mono = self.mono;
        let function = &mono.instances[fid].func;
        let declared = self.funcs[&fid].clone();
        let signature = self.signature(&declared.params, &declared.ret, &function.file, &function.body.span)?;
        let borrowed = self.sigs[fid].clone();
        self.compiled.push(CompiledFn {
            fid,
            id: declared.id,
            signature: signature.clone(),
            borrowed: borrowed.clone(),
        });
        self.compiled_count += 1;
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        cl.func.name = UserFuncName::user(0, declared.id.as_u32());
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let sigs = Rc::clone(&self.sigs);
            let plan = RcPlan::for_body_with(
                &function.body,
                function.slots,
                function.params,
                &function.captures,
                &borrowed,
                &sigs,
                &reuse_shape(mono),
            );
            let builder = FunctionBuilder::new(&mut cl.func, &mut builder_ctx);
            let mut compiler = FnCompiler::new(
                self,
                builder,
                &function.name,
                &function.file,
                &declared.ret,
                &function.body.span,
                Some(mono.instances[fid].function),
            )?;
            compiler.bind_params(&declared.params, 1, &borrowed)?;
            compiler.finish_body(&function.body, plan)?;
        }
        // The CLIF text is taken before the context is compiled, which optimizes it in place.
        if self.want_clif {
            self.clif.push((function.name.clone(), cl.func.to_string()));
        }
        self.module
            .define_function(declared.id, &mut cl)
            .unwrap_or_else(|e| panic!("the JIT cannot compile {}: {e:?}", function.name));
        self.record_size(declared.id, &cl);
        self.module.clear_context(&mut cl);
        Ok(())
    }

    /// Compiles a closure entry declared by `closure_code`: the body of a lambda, or a wrapper.
    fn compile_closure(&mut self, id: FuncId, job: ClosureJob) -> Result<(), JitError> {
        match job {
            ClosureJob::Lambda(instance) => self.compile_lambda(id, instance),
            ClosureJob::Item(instance) => self.compile_item_wrapper(id, instance),
            ClosureJob::Builtin(builtin, ty) => self.compile_builtin_wrapper(id, builtin, &ty),
        }
    }

    /// Defines the function `id` from the context `cl`, which a builder has filled, and clears the context.
    fn define(&mut self, id: FuncId, mut cl: cranelift_codegen::Context, name: &str) {
        self.module.define_function(id, &mut cl).unwrap_or_else(|e| panic!("the JIT cannot compile {name}: {e:?}"));
        self.record_size(id, &cl);
        self.module.clear_context(&mut cl);
    }

    /// Records the machine code size of the function `id` that `cl` was defined as (before the context is cleared).
    fn record_size(&mut self, id: FuncId, cl: &cranelift_codegen::Context) {
        if let Some(code) = cl.compiled_code() {
            self.code_sizes.insert(id, code.code_info().total_size as usize);
        }
    }

    /// The body of lambda instance `instance`, as its closure entry (ADR 0011: the captured values are copied into the
    /// slots the body reads, retained, when the entry starts).
    fn compile_lambda(&mut self, id: FuncId, instance: usize) -> Result<(), JitError> {
        self.compiled_count += 1;
        let mono = self.mono;
        let function = &mono.instances[instance].func;
        let (params, ret) = fn_type(&function.ty, &function.file, &function.body.span)?;
        let signature = self.closure_signature(&params, &ret, &function.file, &function.body.span)?;
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        cl.func.name = UserFuncName::user(0, id.as_u32());
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            // A closure entry owns its parameters (its signature is all owned: `borrow_table`).
            let borrowed = self.sigs[instance].clone();
            let sigs = Rc::clone(&self.sigs);
            let plan = RcPlan::for_body_with(
                &function.body,
                function.slots,
                function.params,
                &function.captures,
                &borrowed,
                &sigs,
                &reuse_shape(mono),
            );
            let builder = FunctionBuilder::new(&mut cl.func, &mut builder_ctx);
            let mut compiler = FnCompiler::new(
                self,
                builder,
                &function.name,
                &function.file,
                &ret,
                &function.body.span,
                Some(mono.instances[instance].function),
            )?;
            compiler.bind_closure();
            compiler.bind_params(&params, 2, &borrowed)?;
            compiler.bind_captures(function)?;
            compiler.finish_body(&function.body, plan)?;
        }
        if self.want_clif {
            self.clif.push((function.name.clone(), cl.func.to_string()));
        }
        self.define(id, cl, &function.name);
        Ok(())
    }

    /// The closure entry of a function item used as a value: it releases the closure (which has no environment) and
    /// tail-calls the item, so a chain of calls through function values does not grow the stack.
    fn compile_item_wrapper(&mut self, id: FuncId, instance: usize) -> Result<(), JitError> {
        let mono = self.mono;
        let function = &mono.instances[instance].func;
        let (params, ret) = fn_type(&function.ty, &function.file, &function.body.span)?;
        let borrowed = self.sigs[instance].clone();
        let intrinsic = function.file.is_empty();
        // An item that borrows a parameter is called through its owned variant, so that the wrapper keeps the tail call
        // (ADR 0054, 67-D point 1). An intrinsic has no frame and keeps the ordinary call below.
        let direct = if !intrinsic && borrowed.iter().any(|b| *b) {
            Callee::Local(self.owned_variant(instance, &params, &ret, &function.file, &function.body.span)?)
        } else {
            self.callee(instance, &params, &ret, &function.file, &function.body.span)?
        };
        let signature = self.closure_signature(&params, &ret, &function.file, &function.body.span)?;
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let mut compiler = FnCompiler::new(
                self,
                FunctionBuilder::new(&mut cl.func, &mut builder_ctx),
                &function.name,
                &function.file,
                &ret,
                &function.body.span,
                Some(mono.instances[instance].function),
            )?;
            let values = compiler.incoming.clone();
            compiler.release_string(values[1]);
            let mut args = vec![values[0]];
            args.extend_from_slice(&values[2..]);
            // The closure entry owns its arguments. An intrinsic may borrow some of them: then the wrapper makes an ordinary
            // call and releases those arguments after it, as the entry's caller expects (ADR 0054, point 4).
            if intrinsic {
                // An intrinsic has no frame of its own and is called as an ordinary call (ADR 0042, point 2).
                let inst = compiler.invoke(&direct, &args);
                let results = compiler.b.inst_results(inst).to_vec();
                compiler.release_borrowed(&params, &values[2..], &borrowed)?;
                compiler.b.ins().return_(&results);
            } else {
                compiler.return_invoke(&direct, &args);
            }
            compiler.finish(Out::Diverged);
        }
        self.define(id, cl, &function.name);
        Ok(())
    }

    /// The owned variant of instance `instance` (ADR 0054, 67-D point 1): the same body with every parameter owned, so
    /// that a closure entry can tail-call it with the arguments it owns. Only an instance used as a value that borrows a
    /// parameter gets one. Its own recursive calls go to the variant (`direct_call`), and its signature is the instance's,
    /// since the conventions do not change the Cranelift signature. The variant is not cached: it is compiled once per unit,
    /// with its wrapper.
    fn owned_variant(
        &mut self,
        instance: usize,
        params: &[Ty],
        ret: &Ty,
        file: &str,
        span: &Span,
    ) -> Result<FuncId, JitError> {
        let mono = self.mono;
        let function = &mono.instances[instance].func;
        let mut view: Vec<Vec<bool>> = (*self.sigs).clone();
        view[instance] = vec![false; view[instance].len()];
        let view = Rc::new(view);
        let signature = self.signature(params, ret, file, span)?;
        let name = format!("kachel_owned_{instance}_{}", function.name);
        let id = self
            .module
            .declare_function(&name, Linkage::Local, &signature)
            .unwrap_or_else(|e| panic!("the JIT cannot declare {name}: {e}"));
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        cl.func.name = UserFuncName::user(0, id.as_u32());
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let owned = vec![false; params.len()];
            let plan = RcPlan::for_body_with(
                &function.body,
                function.slots,
                function.params,
                &function.captures,
                &owned,
                &view,
                &reuse_shape(mono),
            );
            let builder = FunctionBuilder::new(&mut cl.func, &mut builder_ctx);
            let mut compiler = FnCompiler::new(
                self,
                builder,
                &function.name,
                &function.file,
                ret,
                &function.body.span,
                Some(mono.instances[instance].function),
            )?;
            compiler.variant = Some((instance, id));
            compiler.sig_view = Some(view);
            compiler.bind_params(params, 1, &owned)?;
            compiler.finish_body(&function.body, plan)?;
        }
        if self.want_clif {
            self.clif.push((function.name.clone(), cl.func.to_string()));
        }
        self.define(id, cl, &name);
        Ok(id)
    }

    /// The closure entry of a built-in used as a value at the function type `ty`: it releases the closure and calls the
    /// native of the built-in with the words of its arguments (the arguments are owned by the wrapper, so the native's
    /// call releases them, as `native_values` does for any argument).
    fn compile_builtin_wrapper(&mut self, id: FuncId, builtin: Builtin, ty: &Ty) -> Result<(), JitError> {
        let span = kachel_diag::span_of("", 0..0);
        let (params, ret) = fn_type(ty, "", &span)?;
        let name = format!("<{}>", builtin.name());
        let signature = self.closure_signature(&params, &ret, "", &span)?;
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let mut compiler = FnCompiler::new(
                self,
                FunctionBuilder::new(&mut cl.func, &mut builder_ctx),
                &name,
                "",
                &ret,
                &span,
                None,
            )?;
            let values = compiler.incoming.clone();
            compiler.release_string(values[1]);
            let out = if is_intrinsic_builtin(builtin) {
                compiler.intrinsic_wrapper(builtin, &params, &values[2..], &span)
            } else {
                let native = kachel_rt::natives::builtin_fn(builtin).expect("a built-in used as a value has a native");
                let (sig_params, sig_ret) =
                    builtin_signature(builtin).expect("a built-in used as a value has a signature");
                let mut args: Vec<Vec<Value>> = Vec::new();
                let mut arg_tys = Vec::new();
                let mut next = 2;
                for param in &params {
                    let count = leaves(param, "", &span)?.len();
                    if count == 0 {
                        continue;
                    }
                    args.push(values[next..next + count].to_vec());
                    arg_tys.push(param.clone());
                    next += count;
                }
                let type_args = native_type_args(&sig_params, &sig_ret, &arg_tys, &ret);
                let owned = vec![true; args.len()];
                compiler.native_values(&span, &ret, native, type_args, &args, &arg_tys, &owned)?
            };
            compiler.finish(out);
        }
        self.define(id, cl, &name);
        Ok(())
    }

    /// The closure code of `key`, declared on its first use: the entry (declared with `name`, compiled later from `job`)
    /// and the adapter, which is compiled now. A key has one code for the whole compilation.
    #[allow(clippy::too_many_arguments)]
    fn closure_code(
        &mut self,
        key: ClosureKey,
        job: ClosureJob,
        name: &str,
        params: &[Ty],
        ret: &Ty,
        file: &str,
        span: &Span,
    ) -> Result<ClosureCode, JitError> {
        if let Some(code) = self.closures.get(&key) {
            return Ok(*code);
        }
        let signature = self.closure_signature(params, ret, file, span)?;
        let entry = self
            .module
            .declare_function(name, Linkage::Local, &signature)
            .unwrap_or_else(|e| panic!("the JIT cannot declare {name}: {e}"));
        let adapter = self.adapter(entry, params, file, span, name)?;
        self.closure_ids.extend([entry, adapter]);
        let code = ClosureCode { entry, adapter };
        self.closures.insert(key, code);
        self.pending_closures.push((entry, job));
        Ok(code)
    }

    /// The adapter of a closure entry (ADR 0044, Part B): a SystemV function `(ctx, closure, args, ret) -> u32` that
    /// the run's callback calls with the words of the arguments (borrowed, as `RtCtx::call` gives them). It retains the
    /// closure and the counted words of the arguments, which the entry consumes, stores the words of the result, and
    /// returns 1 when the entry left a panic pending (the callback's convention), 0 otherwise.
    #[allow(clippy::too_many_arguments)]
    fn adapter(
        &mut self,
        entry: FuncId,
        params: &[Ty],
        file: &str,
        span: &Span,
        name: &str,
    ) -> Result<FuncId, JitError> {
        let ptr = self.ptr;
        let mut signature = self.module.make_signature();
        for _ in 0..4 {
            signature.params.push(AbiParam::new(ptr));
        }
        signature.returns.push(AbiParam::new(types::I32));
        let adapter_name = format!("{name}_adapter");
        let id = self
            .module
            .declare_function(&adapter_name, Linkage::Local, &signature)
            .unwrap_or_else(|e| panic!("the JIT cannot declare {adapter_name}: {e}"));
        let retain = self.helper("kachel_jit_retain", &[types::I64], None);
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut cl.func, &mut builder_ctx);
            let block = b.create_block();
            b.append_block_params_for_function_params(block);
            b.switch_to_block(block);
            let inc = b.block_params(block).to_vec();
            let (ctx, closure, args, ret_ptr) = (inc[0], inc[1], inc[2], inc[3]);
            let retain_ref = self.module.declare_func_in_func(retain, b.func);
            let flags = MemFlagsData::trusted();
            b.ins().call(retain_ref, &[closure]);
            let mut entry_args = vec![ctx, closure];
            let mut word: usize = 0;
            for param in params {
                for leaf in leaves(param, file, span)? {
                    let raw = b.ins().load(types::I64, flags, args, (8 * word) as i32);
                    word += 1;
                    if leaf.counted {
                        b.ins().call(retain_ref, &[raw]);
                    }
                    entry_args.push(from_word(&mut b, raw, leaf.t));
                }
            }
            let callee = self.module.declare_func_in_func(entry, b.func);
            let inst = b.ins().call(callee, &entry_args);
            let results = b.inst_results(inst).to_vec();
            for (i, result) in results.iter().enumerate() {
                let word = to_word(&mut b, *result);
                b.ins().store(flags, word, ret_ptr, (8 * i) as i32);
            }
            let flag = b.ins().load(types::I8, flags, ctx, 0);
            let code = b.ins().uextend(types::I32, flag);
            b.ins().return_(&[code]);
            b.seal_all_blocks();
            let config = self.module.target_config();
            b.finalize(config);
        }
        self.define(id, cl, &adapter_name);
        Ok(id)
    }

    /// The closure code of lambda instance `instance`.
    fn lambda_code(&mut self, instance: usize) -> Result<ClosureCode, JitError> {
        let mono = self.mono;
        let function = &mono.instances[instance].func;
        let (params, ret) = fn_type(&function.ty, &function.file, &function.body.span)?;
        let name = format!("kachel_{instance}_{}", function.name);
        self.closure_code(
            ClosureKey::Lambda(instance),
            ClosureJob::Lambda(instance),
            &name,
            &params,
            &ret,
            &function.file,
            &function.body.span,
        )
    }

    /// The closure code of function item `instance` used as a value.
    fn item_code(&mut self, instance: usize) -> Result<ClosureCode, JitError> {
        let mono = self.mono;
        let function = &mono.instances[instance].func;
        let (params, ret) = fn_type(&function.ty, &function.file, &function.body.span)?;
        let name = format!("kachel_value_{instance}_{}", function.name);
        self.closure_code(
            ClosureKey::Item(instance),
            ClosureJob::Item(instance),
            &name,
            &params,
            &ret,
            &function.file,
            &function.body.span,
        )
    }

    /// The closure code of built-in `builtin` used as a value of type `ty`.
    fn builtin_code(&mut self, builtin: Builtin, ty: &Ty, span: &Span) -> Result<ClosureCode, JitError> {
        let (params, ret) = fn_type(ty, "", span)?;
        let key = ClosureKey::Builtin(format!("{builtin:?} {ty}"));
        let name = format!("kachel_builtin_{}_{}", self.closures.len(), builtin.name());
        self.closure_code(key, ClosureJob::Builtin(builtin, ty.clone()), &name, &params, &ret, "", span)
    }

    /// The shim of entry `fid`: a function with the SystemV calling convention `(ctx, args, out)` that calls `fid` with the
    /// context and the words of its arguments at `args` (borrowed: the shim retains the counted ones, as the entry takes
    /// them), and stores the words of its value at `out` (the caller's room, `Entry::ret_words`). Rust calls only shims,
    /// because it cannot call `tail` functions.
    fn shim(&mut self, fid: FnId) -> Result<FuncId, JitError> {
        let mono = self.mono;
        let function = &mono.instances[fid].func;
        let ret = function.body.ty.clone();
        let (params, _) = fn_type(&function.ty, &function.file, &function.body.span)?;
        let callee = self.callee(fid, &params, &ret, &function.file, &function.body.span)?;
        let borrowed = self.sigs[fid].clone();
        let mut signature = self.module.make_signature();
        for _ in 0..3 {
            signature.params.push(AbiParam::new(self.ptr));
        }
        let name = format!("kachel_shim_{fid}");
        let id = self
            .module
            .declare_function(&name, Linkage::Local, &signature)
            .unwrap_or_else(|e| panic!("the JIT cannot declare {name}: {e}"));
        let retain = self.helper("kachel_jit_retain", &[types::I64], None);
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut cl.func, &mut builder_ctx);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            let inputs = b.block_params(entry).to_vec();
            let (ctx, args, out) = (inputs[0], inputs[1], inputs[2]);
            // The entry takes the counted arguments it owns as its own references, so the shim retains them (as the closure
            // adapter does): the caller keeps the references it gave. A borrowed argument is not retained: the entry does not
            // release it, and the caller keeps it for the whole call (ADR 0054, point 4).
            let retain_ref = self.module.declare_func_in_func(retain, b.func);
            let flags = MemFlagsData::trusted();
            let mut call_args = vec![ctx];
            let mut word: usize = 0;
            for (p, param) in params.iter().enumerate() {
                let is_borrowed = borrowed.get(p) == Some(&true);
                for leaf in leaves(param, &function.file, &function.body.span)? {
                    let raw = b.ins().load(types::I64, flags, args, (8 * word) as i32);
                    word += 1;
                    if leaf.counted && !is_borrowed {
                        b.ins().call(retain_ref, &[raw]);
                    }
                    call_args.push(from_word(&mut b, raw, leaf.t));
                }
            }
            let inst = match &callee {
                Callee::Local(id) => {
                    let func_ref = self.module.declare_func_in_func(*id, b.func);
                    b.ins().call(func_ref, &call_args)
                }
                Callee::Cached(code) => {
                    let sig = b.import_signature(code.signature.clone());
                    let addr = b.ins().iconst(self.ptr, code.addr as i64);
                    b.ins().call_indirect(sig, addr, &call_args)
                }
            };
            let results = b.inst_results(inst).to_vec();
            for (i, result) in results.iter().enumerate() {
                let word = to_word(&mut b, *result);
                b.ins().store(MemFlagsData::trusted(), word, out, (8 * i) as i32);
            }
            b.ins().return_(&[]);
            b.seal_all_blocks();
            let config = self.module.target_config();
            b.finalize(config);
        }
        self.module.define_function(id, &mut cl).unwrap_or_else(|e| panic!("the JIT cannot compile {name}: {e}"));
        self.record_size(id, &cl);
        self.module.clear_context(&mut cl);
        Ok(id)
    }
}

/// The borrow signature of each instance of `mono`, by instance index (`rc::borrow_signatures`, ADR 0054, point 4). A
/// closure entry owns its parameters, since its callers are closures.
pub(crate) fn borrow_table(mono: &MonoProgram) -> Vec<Vec<bool>> {
    let counted: Vec<Vec<bool>> = mono.instances.iter().map(|instance| param_counted(&instance.func)).collect();
    let funcs: Vec<rc::FuncInfo> = mono
        .instances
        .iter()
        .zip(counted)
        .map(|(instance, counted)| {
            let func = &instance.func;
            rc::FuncInfo {
                body: &func.body,
                slots: func.slots,
                params: func.params,
                captures: &func.captures,
                counted,
                closure: is_closure_function(func),
            }
        })
        .collect();
    rc::borrow_signatures(&funcs, &reuse_shape(mono))
}

/// Whether `func` is a closure entry: a lambda, or a synthetic closure of an element or a region. Only closure values call
/// them (ADR 0011, ADR 0036), so they own their arguments.
fn is_closure_function(func: &Function) -> bool {
    func.name == "<lambda>" || func.name == "<closure>"
}

/// Per parameter of `func`: whether its value has a counted word.
fn param_counted(func: &Function) -> Vec<bool> {
    let params = fn_type(&func.ty, &func.file, &func.body.span).map(|(params, _)| params).unwrap_or_default();
    (0..func.params)
        .map(|i| {
            params
                .get(i)
                .and_then(|ty| leaves(ty, &func.file, &func.body.span).ok())
                .is_some_and(|ls| ls.iter().any(|leaf| leaf.counted))
        })
        .collect()
}

/// The reuse shape of the plans (ADR 0054, 67-D point 3): whether a reuse arm's constructor fits the scrutinee's object.
pub(crate) fn reuse_shape(mono: &MonoProgram) -> impl Fn(&Arm, &Ty, &Expr) -> bool + '_ {
    move |arm, scrutinee, ctor| reuse_fits(mono, arm, scrutinee, ctor)
}

/// Whether `arm` (on a scrutinee of type `scrutinee`) builds `ctor` in the scrutinee's object: both are objects of the
/// same kind and the same number of words. The arm's pattern tells which variant the scrutinee is (its tag was tested).
fn reuse_fits(mono: &MonoProgram, arm: &Arm, scrutinee: &Ty, ctor: &Expr) -> bool {
    let from = match &arm.pat {
        MatchPat::Variant { enum_id, tag, .. } => match unaliased(scrutinee) {
            Ty::Enum { args, .. } => variant_object(mono, *enum_id, args, *tag),
            _ => None,
        },
        MatchPat::Tuple(_) | MatchPat::Record(_) => boxed_object(scrutinee),
        _ => None,
    };
    let to = match &ctor.kind {
        ExprKind::Variant { enum_id, tag, .. } => match unaliased(&ctor.ty) {
            Ty::Enum { args, .. } => variant_object(mono, *enum_id, args, *tag),
            _ => None,
        },
        ExprKind::Record(_) | ExprKind::Tuple(_) => boxed_object(&ctor.ty),
        _ => None,
    };
    from.is_some() && from == to
}

/// The object of variant `tag` of enum `index` at the type arguments `args`: a variant object (`true`) with its header and
/// its payload's words, as `kachel_rt::variant_new` lays it out. `None` for an enum whose values are not objects.
fn variant_object(mono: &MonoProgram, index: usize, args: &[Ty], tag: usize) -> Option<(bool, usize)> {
    let def = &mono.enums[index];
    if !def.variants.iter().any(|(_, payload)| !payload.is_empty()) {
        return None;
    }
    let s: subst::Subst = def.params.iter().copied().zip(args.iter().cloned()).collect();
    let words: usize = def.variants[tag].1.iter().map(|t| word_count(&subst::close(t, &s))).sum();
    Some((true, VARIANT_BODY + words))
}

/// The object of a boxed tuple or record of type `ty`: a boxed object (`false`) with its header and its items' words. `None`
/// when the value is not boxed (its words are inline).
fn boxed_object(ty: &Ty) -> Option<(bool, usize)> {
    let span = kachel_diag::span_of("", 0..0);
    if !is_boxed(ty, "", &span).ok()? {
        return None;
    }
    let words: usize = item_types(ty).iter().map(word_count).sum();
    Some((false, BOXED_BODY + words))
}

/// The number of machine words of a value of type `ty` (`leaves`), for a type that compiled code has: the compiler refused
/// the others before anything ran.
pub(crate) fn word_count(ty: &Ty) -> usize {
    let span = kachel_diag::span_of("", 0..0);
    leaves(ty, "", &span).map(|leaves| leaves.len()).unwrap_or_else(|_| panic!("the JIT has no layout for {ty}"))
}

/// The machine words of a value of type `ty`, in the layout of ADR 0036 (`kachel_rt::Layout`): an int, float, bool,
/// color and the like one word; a string or a function value one counted pointer; a tuple or record its items' words
/// in order, or one counted pointer to a boxed object when the items take more than `UNBOXED_WORDS` words; unit none.
pub(crate) fn leaves(ty: &Ty, file: &str, span: &Span) -> Result<Vec<Leaf>, JitError> {
    match unaliased(ty) {
        Ty::Tuple(_) | Ty::Record(_, None) => {
            let mut inline = Vec::new();
            for item in item_types(ty) {
                inline.extend(leaves(&item, file, span)?);
            }
            if inline.len() > UNBOXED_WORDS {
                Ok(vec![Leaf { t: types::I64, counted: true }])
            } else {
                Ok(inline)
            }
        }
        // An enum is one word: a tag when no variant has a payload, else a pointer to the variant object (ADR 0036). The
        // layout of the installed program says which (`compile` installs the enums).
        Ty::Enum { .. } => {
            let counted = kachel_rt::type_info(unaliased(ty)).layout().ptrs()[0];
            Ok(vec![Leaf { t: types::I64, counted }])
        }
        // A range is its first and its last integer (ADR 0036): two words.
        Ty::Range => Ok(vec![Leaf { t: types::I64, counted: false }; 2]),
        // A vector is one `float` word per component, never counted (ADR 0084).
        Ty::Vec(n) => Ok(vec![Leaf { t: types::F64, counted: false }; usize::from(*n)]),
        other => match machine_repr(other) {
            Some(Some(t)) => Ok(vec![Leaf { t, counted: counted(other) }]),
            Some(None) => Ok(Vec::new()),
            None => Err(unsupported(format!("a value of type {other}"), file, span)),
        },
    }
}

/// The item types of a tuple or record, in layout order (a record's fields are sorted by label).
fn item_types(ty: &Ty) -> Vec<Ty> {
    match unaliased(ty) {
        Ty::Tuple(items) => items.clone(),
        Ty::Record(fields, _) => fields.iter().map(|(_, t)| t.clone()).collect(),
        _ => Vec::new(),
    }
}

/// Whether a tuple or record is one boxed pointer: its items take more than `UNBOXED_WORDS` words together.
pub(crate) fn is_boxed(ty: &Ty, file: &str, span: &Span) -> Result<bool, JitError> {
    match unaliased(ty) {
        Ty::Tuple(_) | Ty::Record(_, None) => {
            let mut words = 0;
            for item in item_types(ty) {
                words += leaves(&item, file, span)?.len();
            }
            Ok(words > UNBOXED_WORDS)
        }
        _ => Ok(false),
    }
}

/// The index of field `label` of a record type.
fn field_index(ty: &Ty, label: &str) -> usize {
    match unaliased(ty) {
        Ty::Record(fields, _) => {
            fields.iter().position(|(name, _)| name == label).expect("sema checks that a field exists in its record")
        }
        _ => unreachable!("sema checks that a field is taken of a record"),
    }
}

/// Pushes the machine types of the words of `params` onto `signature`.
fn push_params(signature: &mut Signature, params: &[Ty], file: &str, span: &Span) -> Result<(), JitError> {
    for param in params {
        for leaf in leaves(param, file, span)? {
            signature.params.push(AbiParam::new(leaf.t));
        }
    }
    Ok(())
}

/// Pushes the machine types of the words of the result `ret` onto `signature`.
fn push_results(signature: &mut Signature, ret: &Ty, file: &str, span: &Span) -> Result<(), JitError> {
    for leaf in leaves(ret, file, span)? {
        signature.returns.push(AbiParam::new(leaf.t));
    }
    Ok(())
}

/// The value of a word of machine type `t`: a float is its bits, a bool its low byte.
fn from_word(b: &mut FunctionBuilder<'_>, raw: Value, t: types::Type) -> Value {
    match t {
        t if t == types::I8 => b.ins().ireduce(types::I8, raw),
        t if t == types::F64 => b.ins().bitcast(types::F64, MemFlagsData::new(), raw),
        _ => raw,
    }
}

/// The word of a machine value: a float as its bits, a bool widened to 0 or 1.
fn to_word(b: &mut FunctionBuilder<'_>, value: Value) -> Value {
    match b.func.dfg.value_type(value) {
        t if t == types::F64 => b.ins().bitcast(types::I64, MemFlagsData::new(), value),
        t if t == types::I8 => b.ins().uextend(types::I64, value),
        _ => value,
    }
}

fn declare_import<M: Module>(module: &mut M, name: &str, params: &[types::Type]) -> FuncId {
    declare_import_returning(module, name, params, None)
}

/// `declare_import` for a helper that returns a value of machine type `ret`.
fn declare_import_returning<M: Module>(
    module: &mut M,
    name: &str,
    params: &[types::Type],
    ret: Option<types::Type>,
) -> FuncId {
    let mut signature = module.make_signature();
    for &param in params {
        signature.params.push(AbiParam::new(param));
    }
    if let Some(ret) = ret {
        signature.returns.push(AbiParam::new(ret));
    }
    module
        .declare_function(name, Linkage::Import, &signature)
        .unwrap_or_else(|e| panic!("the JIT cannot declare the helper {name}: {e}"))
}

/// The value of an expression: its words (none for a value without words, such as unit).
#[derive(Clone)]
enum Out {
    Value(Vec<Value>),
    Unit,
    Diverged,
}

/// The value of an expression of type `ty` whose words are `values`: unit when the type is unit.
fn out_of(ty: &Ty, values: Vec<Value>) -> Out {
    if matches!(unaliased(ty), Ty::Unit) {
        Out::Unit
    } else {
        Out::Value(values)
    }
}

/// The slot of the closure object of a closure entry: the entry owns it, and it is not a slot of the program.
const CLOSURE_SLOT: usize = usize::MAX;

/// A tail call that leaves a function: its block takes the arguments, releases the owned slots and makes the call
/// (`finish_exits`).
enum Tail {
    /// A call of a Kachel function (`return_call`), or of a cached one (`return_call_indirect`).
    Direct(Block, Callee),
    /// A call through a function value (`return_call_indirect`): the block's first two parameters are the context and the
    /// closure object, and the code word is read from the closure. The last field is the call site's frame, which a
    /// closure of a built-in needs: such a closure is not a tail call (the caller's frame stays, as in the interpreter).
    Closure(Block, SigRef, u32),
}

/// The function word of a closure of a built-in (`builtin_value`): no function of the program has this key.
const BUILTIN_FUNCTION: u64 = u64::MAX;

/// The closure entries of a compilation (ADR 0110, #277): the code and the adapter of each closure code the compilation
/// declared, with the words and the environment parts that a closure object of it has. A running shell matches the closure
/// objects of the interpreter against them.
fn closure_table(unit: &Unit<'_, JITModule>, mono: &MonoProgram, keys: &[u64]) -> Vec<ClosureEntry> {
    unit.closures
        .iter()
        .map(|(key, code)| {
            let entry = unit.module.get_finalized_function(code.entry) as usize;
            let adapter = unit.module.get_finalized_function(code.adapter) as usize;
            match key {
                ClosureKey::Lambda(i) | ClosureKey::Item(i) => {
                    let lambda = matches!(key, ClosureKey::Lambda(_));
                    let inst = &mono.instances[*i];
                    ClosureEntry {
                        key: EntryKey::Instance { function: inst.function, type_args: inst.type_args.clone(), lambda },
                        function_word: closure_word(keys[*i]),
                        code: entry,
                        adapter,
                        env: if lambda { unit.lambda_env.get(i).cloned().unwrap_or_default() } else { Vec::new() },
                    }
                }
                ClosureKey::Builtin(text) => ClosureEntry {
                    key: EntryKey::Builtin(text.clone()),
                    function_word: BUILTIN_FUNCTION,
                    code: entry,
                    adapter,
                    env: Vec::new(),
                },
            }
        })
        .collect()
}

/// A value that the expressions being compiled hold until they are consumed (`FnCompiler::pending`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    /// A counted word the code owns: released by `kachel_jit_release`.
    Counted(Value),
    /// The memory of an object that a reuse arm took apart (ADR 0054, 67-D point 3): freed by `kachel_jit_free_token` when
    /// the arm leaves other than by its constructor.
    Token(Value),
}

/// A loop being compiled: the block `continue` goes to, the block `break` goes to, and the number of pending values that
/// belong to the code outside the loop (a `break` or `continue` releases the pending values above it only).
#[derive(Clone, Copy)]
struct Loop {
    cont: Block,
    exit: Block,
    mark: usize,
}

/// Compiles the body of one function.
struct FnCompiler<'c, 'p, 'f, M: Module> {
    unit: &'c mut Unit<'p, M>,
    b: FunctionBuilder<'f>,
    /// The name and the file of the function: its frames and the locations of its panics.
    name: String,
    file: String,
    /// The span the function's types are checked at.
    span: Span,
    /// The function of the program this code is an instance of (its frame for the services); None for a built-in wrapper.
    func: Option<FnId>,
    /// The block parameters of the entry: the context, then the closure object (closure entries), then the parameters.
    incoming: Vec<Value>,
    /// The context pointer: the first parameter of the function.
    ctx: Value,
    /// The machine types of the words of the result (none for unit).
    ret: Vec<types::Type>,
    /// The variables of the words of the slots: keyed by the slot, the word's index in its value, and its type.
    vars: HashMap<(usize, usize, types::Type), Variable>,
    /// The block that returns from the function: it takes the result words and releases the owned slots first (plain
    /// reference counting, ADR 0035 stage 1). Every return, and every panic path, jumps to it.
    exit: Block,
    /// The counted words of the slots (the parameters and the `let`s of strings and objects), released when the
    /// function leaves: (slot, word, type).
    owned: Vec<(usize, usize, types::Type)>,
    /// The counted words of the expressions being compiled that are not consumed yet (arguments evaluated so far, the
    /// left operand of an operator). A panic or a return releases them where it leaves. A reuse token (ADR 0054, 67-D
    /// point 3) is freed in the same way when its constructor is not reached.
    pending: Vec<Pending>,
    /// The reuse tokens of the reuse arms being compiled, by the address of the constructor each one builds in place.
    tokens: HashMap<usize, Value>,
    /// The tail calls that leave the function (`finish_exits`).
    tails: Vec<Tail>,
    /// The loops being compiled, innermost last (`Loop`).
    loops: Vec<Loop>,
    /// The reads of the body that move their value (ADR 0054, point 2). A read the plan does not know duplicates it.
    plan: RcPlan,
    /// Per slot: whether the slot is a borrowed parameter (`bind_params`). The frame does not own such a value.
    borrowed_params: Vec<bool>,
    /// For the owned variant of an instance (`owned_variant`): the instance and the variant's Cranelift id. Its own calls
    /// go to the variant, which owns its parameters.
    variant: Option<(FnId, FuncId)>,
    /// The borrow signatures this body follows, when they differ from the unit's (the variant's own signature is owned).
    sig_view: Option<Rc<Vec<Vec<bool>>>>,
}

impl<'c, 'p, 'f, M: Module> FnCompiler<'c, 'p, 'f, M> {
    /// Starts the entry block of a function that returns `ret`. Its parameters are bound by `bind_params`,
    /// `bind_closure` and `bind_captures`.
    fn new(
        unit: &'c mut Unit<'p, M>,
        mut b: FunctionBuilder<'f>,
        name: &str,
        file: &str,
        ret: &Ty,
        span: &Span,
        func: Option<FnId>,
    ) -> Result<Self, JitError> {
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let incoming = b.block_params(entry).to_vec();
        let ctx = incoming[0];
        let ret: Vec<types::Type> = leaves(ret, file, span)?.iter().map(|l| l.t).collect();
        let exit = b.create_block();
        for t in &ret {
            b.append_block_param(exit, *t);
        }
        Ok(FnCompiler {
            unit,
            b,
            name: name.to_string(),
            file: file.to_string(),
            span: *span,
            func,
            incoming,
            ctx,
            ret,
            vars: HashMap::new(),
            exit,
            owned: Vec::new(),
            pending: Vec::new(),
            tokens: HashMap::new(),
            tails: Vec::new(),
            loops: Vec::new(),
            plan: RcPlan::default(),
            borrowed_params: Vec::new(),
            variant: None,
            sig_view: None,
        })
    }

    /// Binds the parameters, from the incoming value `first` on, to the slots 0.. . A parameter with a counted word is
    /// owned by the function (it is released when the function leaves) unless `borrowed` says the parameter is borrowed
    /// (ADR 0054, point 4): then the caller keeps the reference, and the function does not release it. `borrowed` may be
    /// shorter than `params`: a parameter it does not mention is owned.
    fn bind_params(&mut self, params: &[Ty], first: usize, borrowed: &[bool]) -> Result<(), JitError> {
        let mut next = first;
        for (slot, param) in params.iter().enumerate() {
            let count = leaves(param, &self.file, &self.span)?.len();
            let values = self.incoming[next..next + count].to_vec();
            next += count;
            self.def_slot(slot, param, &values)?;
            let is_borrowed = borrowed.get(slot) == Some(&true);
            self.borrowed_params.resize(slot + 1, false);
            self.borrowed_params[slot] = is_borrowed;
            if !is_borrowed {
                self.own(slot, param);
            }
        }
        Ok(())
    }

    /// Whether slot `slot` is a borrowed parameter of this function: the frame does not own its value.
    fn is_borrowed_param(&self, slot: usize) -> bool {
        self.borrowed_params.get(slot) == Some(&true)
    }

    /// The borrow signatures this body follows: the unit's, or the variant's own (`owned_variant`).
    fn sigs_view(&self) -> Rc<Vec<Vec<bool>>> {
        self.sig_view.clone().unwrap_or_else(|| Rc::clone(&self.unit.sigs))
    }

    /// The closure object of a closure entry (the second incoming value): the entry owns it, and releases it when it
    /// leaves.
    fn bind_closure(&mut self) {
        let var = self.var(CLOSURE_SLOT, 0, types::I64);
        let closure = self.incoming[1];
        self.b.def_var(var, closure);
        self.own_leaf(CLOSURE_SLOT, 0, types::I64);
    }

    /// Copies the captured values of a lambda from its closure object into the slots its body reads (ADR 0011). Each
    /// copy is retained and owned by the entry, so an assignment to a captured variable in the body does not touch the
    /// object. A unit capture has no word (`lambda_value`).
    fn bind_captures(&mut self, function: &Function) -> Result<(), JitError> {
        let mut word = 0;
        for (slot, ty) in function.captures.iter().zip(&function.capture_tys) {
            for (i, leaf) in leaves(ty, &self.file, &self.span)?.into_iter().enumerate() {
                let offset = (8 * (CLOSURE_ENV + word)) as i32;
                word += 1;
                let raw = self.b.ins().load(types::I64, MemFlagsData::trusted(), self.incoming[1], offset);
                let value = from_word(&mut self.b, raw, leaf.t);
                let var = self.var(*slot, i, leaf.t);
                self.b.def_var(var, value);
                if leaf.counted {
                    self.retain(raw);
                }
            }
            self.own(*slot, ty);
        }
        Ok(())
    }

    /// Compiles the body of the function and finishes it.
    fn finish_body(self, body: &Expr, plan: RcPlan) -> Result<(), JitError> {
        let mut this = self;
        this.plan = plan;
        let out = this.expr(body)?;
        this.finish(out);
        Ok(())
    }

    /// Leaves the function with the value `out` of its body (or diverged), emits the exits and finishes the builder.
    fn finish(mut self, out: Out) {
        match out {
            Out::Value(values) => self.jump_exit(&values),
            Out::Unit => self.jump_exit(&[]),
            Out::Diverged => {}
        }
        self.finish_exits();
        self.b.seal_all_blocks();
        let config = self.unit.module.target_config();
        self.b.finalize(config);
    }

    fn unsupported(&self, what: &str, span: &Span) -> JitError {
        unsupported(what.to_string(), &self.file, span)
    }

    /// The Cranelift variable of word `part` of local `slot`, with machine type `t`. A slot holds values of one type at a
    /// time, so the variable is keyed by the type too.
    fn var(&mut self, slot: usize, part: usize, t: types::Type) -> Variable {
        if let Some(var) = self.vars.get(&(slot, part, t)) {
            return *var;
        }
        let var = self.b.declare_var(t);
        self.vars.insert((slot, part, t), var);
        var
    }

    /// Sets the words of slot `slot`, a value of type `ty`, to `values` (no release of the old ones).
    fn def_slot(&mut self, slot: usize, ty: &Ty, values: &[Value]) -> Result<(), JitError> {
        let leaves = leaves(ty, &self.file, &self.span)?;
        debug_assert_eq!(leaves.len(), values.len(), "a value has the words of its type");
        for (i, (leaf, value)) in leaves.iter().zip(values).enumerate() {
            let var = self.var(slot, i, leaf.t);
            self.b.def_var(var, *value);
        }
        Ok(())
    }

    /// The current words of slot `slot`, of the layout `leaves`.
    fn use_slot(&mut self, slot: usize, leaves: &[Leaf]) -> Vec<Value> {
        let mut values = Vec::with_capacity(leaves.len());
        for (i, leaf) in leaves.iter().enumerate() {
            let var = self.var(slot, i, leaf.t);
            values.push(self.b.use_var(var));
        }
        values
    }

    /// The value of `e` when it is a single word: `None` when the control flow left before it.
    fn value(&mut self, e: &Expr) -> Result<Option<Value>, JitError> {
        match self.values(e)? {
            Some(values) if values.len() == 1 => Ok(Some(values[0])),
            Some(_) => unreachable!("sema checks that an operand is a single word here"),
            None => Ok(None),
        }
    }

    /// The words of `e` for a consumer that only looks at them (ADR 0054, 67-C point 1). A local the plan borrows gives its
    /// words as they are: no reference is added, and the consumer must not release them (`false`). Any other expression
    /// is evaluated as an owned value, which the consumer releases (`true`). The consumer holds such words as it holds any
    /// temporary (`hold`) when it evaluates more operands. `None` when the control flow left before it.
    fn borrowed(&mut self, e: &Expr) -> Result<Option<(Vec<Value>, bool)>, JitError> {
        if let ExprKind::Local(slot) = e.kind {
            if self.plan.read(e) == Read::Borrow {
                let leaves = leaves(&e.ty, &self.file, &e.span)?;
                return Ok(Some((self.use_slot(slot, &leaves), false)));
            }
        }
        Ok(self.values(e)?.map(|words| (words, true)))
    }

    /// The words of `e`: `None` when the control flow left before it.
    fn values(&mut self, e: &Expr) -> Result<Option<Vec<Value>>, JitError> {
        match self.expr(e)? {
            Out::Value(values) => Ok(Some(values)),
            Out::Unit => Ok(Some(Vec::new())),
            Out::Diverged => Ok(None),
        }
    }

    fn expr(&mut self, e: &Expr) -> Result<Out, JitError> {
        match &e.kind {
            ExprKind::Int(n) => Ok(Out::Value(vec![self.b.ins().iconst(types::I64, *n)])),
            ExprKind::Bool(v) => Ok(Out::Value(vec![self.b.ins().iconst(types::I8, i64::from(*v))])),
            ExprKind::Float(x) | ExprKind::Length(x) => Ok(Out::Value(vec![self.b.ins().f64const(*x)])),
            ExprKind::Duration(n) => Ok(Out::Value(vec![self.b.ins().iconst(types::I64, *n)])),
            // A color is its RGBA bytes in the low 32 bits, the red byte lowest (ADR 0036).
            ExprKind::Color(rgba) => {
                Ok(Out::Value(vec![self.b.ins().iconst(types::I64, i64::from(u32::from_le_bytes(*rgba)))]))
            }
            ExprKind::Unit => Ok(Out::Unit),
            ExprKind::Local(slot) => self.local(*slot, e),
            ExprKind::Global(global) => self.global(*global, e),
            ExprKind::Call { callee, args, tail } => self.call(e, callee, args, *tail),
            ExprKind::InterpCall { function, subst, args, tail } => self.interp_call(e, *function, subst, args, *tail),
            ExprKind::LambdaInstance { instance, captures } => self.lambda_value(e, *instance, captures),
            ExprKind::Instance(instance) => self.function_value(*instance),
            ExprKind::Builtin(builtin) => self.builtin_value(e, *builtin),
            ExprKind::Native { native, args, tys } => self.native_expr(e, *native, args, tys),
            ExprKind::JsonDecode { schema, arg } => {
                let Some(schema) = schema else {
                    unreachable!("mono gives every json.decode of an instance its schema (ADR 0124)")
                };
                self.json_decode(schema, arg)
            }
            ExprKind::Str(parts) => self.string(parts),
            ExprKind::Tuple(items) => self.tuple(e, items),
            ExprKind::Record(fields) => self.record(e, fields),
            ExprKind::RecordUpdate { base, fields } => self.update(e, base, fields),
            // A component or a swizzle of a vector: the words of the letters, in order (ADR 0084).
            ExprKind::Field { base, label } if matches!(unaliased(&base.ty), Ty::Vec(_)) => {
                let Out::Value(words) = self.expr(base)? else { return Ok(Out::Diverged) };
                let picked =
                    label.chars().map(|c| words["xyzw".find(c).expect("sema checks the components")]).collect();
                Ok(Out::Value(picked))
            }
            ExprKind::Field { base, label } => {
                let index = field_index(&base.ty, label);
                self.project(e, base, index)
            }
            ExprKind::Vector { args } => self.vector(args),
            ExprKind::TupleItem { base, index } => self.project(e, base, *index),
            ExprKind::Neg(x) => self.neg(e, x),
            ExprKind::Not(x) => self.not(e, x),
            ExprKind::Binary { op, lhs, rhs } => self.binary(e, *op, lhs, rhs),
            ExprKind::If { cond, then, els } => self.if_(e, cond, then, els),
            ExprKind::Block { stmts, tail } => self.block(stmts, tail.as_deref()),
            ExprKind::While { cond, body } => self.while_loop(cond, body),
            ExprKind::Variant { enum_id, tag, args } => self.variant(e, *enum_id, *tag, args),
            ExprKind::Match { scrutinee, arms } => self.match_(e, scrutinee, arms),
            ExprKind::Try { operand, ok_tag } => self.try_(e, operand, *ok_tag),
            ExprKind::Array(items) => self.array(e, items),
            ExprKind::Index { base, index } => self.index(e, base, index),
            ExprKind::Assert { cond, text } => self.assert_(e, cond, text),
            ExprKind::For { pat, iter, body } => self.for_loop(pat, iter, body),
            ExprKind::Signal(slot) => self.signal_read(e, *slot),
            ExprKind::NewState { value, name, schema, ty } => self.new_state(e, value, name, schema, ty),
            ExprKind::NewDerived { thunk, name } => self.new_derived(e, thunk, name),
            ExprKind::Element { kind, props, children } => self.element(*kind, props, children),
            ExprKind::Children(list) => self.children_array(list),
            other => Err(self.unsupported(&describe(other), &e.span)),
        }
    }

    /// A read of local `slot`. A `Dup` read retains the counted words; a `Move` read (the slot's last use, ADR 0054
    /// point 2) hands them over and clears the slot, so the release when the function leaves does nothing.
    fn local(&mut self, slot: usize, e: &Expr) -> Result<Out, JitError> {
        let leaves = leaves(&e.ty, &self.file, &e.span)?;
        let values = self.use_slot(slot, &leaves);
        let moves = self.plan.read(e) == Read::Move;
        for (leaf, value) in leaves.iter().zip(&values) {
            if leaf.counted && !moves {
                self.retain(*value);
            }
        }
        if moves {
            for (i, leaf) in leaves.iter().enumerate() {
                if leaf.counted {
                    let var = self.var(slot, i, leaf.t);
                    let cleared = self.zero(leaf.t);
                    self.b.def_var(var, cleared);
                }
            }
        }
        Ok(out_of(&e.ty, values))
    }

    /// Reads a top-level let from the globals array of the context (each word is one `i64`, the globals' words are laid
    /// out by `GlobalLayout`).
    fn global(&mut self, global: usize, e: &Expr) -> Result<Out, JitError> {
        if let Some(native) = self.unit.mono.source_of(global) {
            // A niri source is read as the service operation with no arguments: `services::niri_native` reads a source
            // (ADR 0027). Any other source is not compiled yet.
            if matches!(native, Native::Niri(_)) {
                return self.service_call(e, native, &[]);
            }
            return Err(self.unsupported("a read of a source (a service such as niri)", &e.span));
        }
        let leaves = leaves(&e.ty, &self.file, &e.span)?;
        let base = self.unit.global_base[global];
        let mut values = Vec::with_capacity(leaves.len());
        if !leaves.is_empty() {
            let globals_offset = offset_of!(runtime::JitCtx<'static>, globals) as i32;
            let flags = MemFlagsData::trusted();
            let globals = self.b.ins().load(self.unit.ptr, flags, self.ctx, globals_offset);
            for (i, leaf) in leaves.iter().enumerate() {
                let offset = i32::try_from(8 * (base + i)).expect("a program has fewer globals than fit an i32 offset");
                let raw = self.b.ins().load(types::I64, flags, globals, offset);
                values.push(from_word(&mut self.b, raw, leaf.t));
            }
            for (leaf, value) in leaves.iter().zip(&values) {
                if leaf.counted {
                    self.retain(*value);
                }
            }
        }
        Ok(out_of(&e.ty, values))
    }

    fn call(&mut self, e: &Expr, callee: &Expr, args: &[Expr], tail: bool) -> Result<Out, JitError> {
        match &callee.kind {
            ExprKind::Instance(fid) => self.direct_call(e, *fid, args, tail),
            ExprKind::Builtin(Builtin::Print) => self.print(e, args),
            ExprKind::Builtin(Builtin::Panic) => self.panic_call(e, args),
            ExprKind::Builtin(builtin @ (Builtin::Int | Builtin::Float | Builtin::Px | Builtin::Ms)) => {
                self.conversion(e, *builtin, args)
            }
            ExprKind::Builtin(builtin) if runs_on_words(*builtin) => {
                let native = kachel_rt::natives::builtin_fn(*builtin).expect("a built-in on words has a native");
                let (params, ret) = builtin_signature(*builtin).expect("a built-in on words has a signature");
                self.native_call(e, native, &params, &ret, args, None)
            }
            ExprKind::Builtin(builtin) => Err(self.unsupported(&format!("the built-in `{}`", builtin.name()), &e.span)),
            _ => self.indirect_call(e, callee, args, tail),
        }
    }

    /// A call of a top-level function. Its arguments are evaluated first, in order. A call in tail position of a Kachel
    /// function is `return_call` (ADR 0039, point 4): it replaces this frame, so it is not counted in the depth and has
    /// no frame of its own in a trace (SPEC 7). Intrinsics are called as ordinary calls, as in the interpreter.
    fn direct_call(&mut self, e: &Expr, fid: FnId, args: &[Expr], tail: bool) -> Result<Out, JitError> {
        let mono = self.unit.mono;
        let callee = &mono.instances[fid].func;
        let intrinsic = callee.file.is_empty();
        // An intrinsic of the standard library has no file, and it is compiled where it is called: a native that the JIT
        // does not compile is refused at this call, in the caller's file (not in the intrinsic's).
        if let ExprKind::Native { native, .. } = &callee.body.kind {
            if intrinsic && is_service(*native) && !self.unit.session {
                return Err(self.unsupported(OUTSIDE_A_SESSION, &e.span));
            }
            if intrinsic && !native_compiled(*native, self.unit.session) {
                return Err(self.unsupported("a call of a standard library native (not compiled yet)", &e.span));
            }
        }
        let sigs = self.sigs_view();
        let mut values = vec![self.ctx];
        let mut arg_types = Vec::with_capacity(args.len());
        let mark = self.pending.len();
        // The counted temporaries that a borrowing callee does not keep: the call releases them after it (ADR 0054,
        // point 4). A borrowed argument is passed without a reference when the consumer only looks at it (`borrowed`).
        let mut released: Vec<(Ty, Vec<Value>)> = Vec::new();
        // Whether a tail call must release something after its call: an owned temporary, or a value the frame owns, is
        // passed to a borrowed parameter. Such a call is not a jump (see below).
        let mut frame_releases = false;
        for (i, arg) in args.iter().enumerate() {
            arg_types.push(arg.ty.to_ty());
            if sigs[fid].get(i) == Some(&true) {
                let Some((words, owned)) = self.borrowed(arg)? else {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                };
                let frame_owned = !matches!(arg.kind, ExprKind::Local(slot) if self.is_borrowed_param(slot));
                if owned {
                    self.hold(&arg.ty, &words);
                    released.push((arg.ty.to_ty(), words.clone()));
                }
                frame_releases |= owned || frame_owned;
                values.extend(words);
                continue;
            }
            match self.expr(arg)? {
                Out::Value(words) => {
                    self.hold(&arg.ty, &words);
                    values.extend(words);
                }
                Out::Unit => {}
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        let target = match self.variant {
            // A call of the instance of an owned variant goes to the variant (ADR 0054, 67-D point 1).
            Some((instance, id)) if instance == fid => Callee::Local(id),
            _ => self.unit.callee(fid, &arg_types, &e.ty, &self.file, &e.span)?,
        };
        // A local callee is referenced here, before the depth check, as it always was: the numbering of the references
        // in the CLIF of a dump follows this order.
        let callee_ref: Option<FuncRef> = match &target {
            Callee::Local(id) => Some(self.unit.module.declare_func_in_func(*id, self.b.func)),
            Callee::Cached(_) => None,
        };
        if tail && !intrinsic && frame_releases {
            // A borrowing callee gets a value the frame releases: the call cannot replace the frame. It is an ordinary call
            // with no depth count (the interpreter replaces the frame, so the depth is the same) and no frame of this
            // function in a panic's trace (ADR 0042, point 8). The released values are released after it, and the frame
            // returns the callee's value, or leaves the panic pending.
            self.pending.truncate(mark);
            let inst = match callee_ref {
                Some(func_ref) => self.b.ins().call(func_ref, &values),
                None => self.invoke(&target, &values),
            };
            let results = self.b.inst_results(inst).to_vec();
            for (ty, words) in &released {
                self.release_values(ty, words);
            }
            let flag = self.b.ins().load(types::I8, MemFlagsData::trusted(), self.ctx, 0);
            let propagate = self.b.create_block();
            let done = self.b.create_block();
            self.b.ins().brif(flag, propagate, &[], done, &[]);
            self.b.switch_to_block(propagate);
            self.b.seal_block(propagate);
            self.return_dummy();
            self.b.switch_to_block(done);
            self.b.seal_block(done);
            // The frame leaves here, so the temporaries of the enclosing expressions (a `match` scrutinee, say) are
            // released, as a jump to the callee releases them.
            self.release_pending();
            self.jump_exit(&results);
            return Ok(Out::Diverged);
        }
        if tail && !intrinsic {
            // The arguments are passed on, and the other temporaries are released. The block of the call releases the
            // owned slots of this frame before it calls (`finish_exits`), so the callee's panic flag is seen by our caller.
            self.pending.truncate(mark);
            self.release_pending();
            let block = self.b.create_block();
            let mut passed = Vec::with_capacity(values.len());
            for v in &values {
                let t = self.b.func.dfg.value_type(*v);
                self.b.append_block_param(block, t);
                passed.push(BlockArg::Value(*v));
            }
            self.b.ins().jump(block, &passed);
            self.tails.push(Tail::Direct(block, target));
            return Ok(Out::Diverged);
        }
        self.enter_depth(&e.span);
        self.pending.truncate(mark);
        let inst = match callee_ref {
            Some(func_ref) => self.b.ins().call(func_ref, &values),
            None => self.invoke(&target, &values),
        };
        let results = self.b.inst_results(inst).to_vec();
        self.leave_depth();
        for (ty, words) in &released {
            self.release_values(ty, words);
        }
        self.after_call(e, callee.file.is_empty(), &results)
    }

    /// A call of `callee` with `args` (the context first).
    fn invoke(&mut self, callee: &Callee, args: &[Value]) -> cranelift_codegen::ir::Inst {
        match callee {
            Callee::Local(id) => {
                let func_ref = self.unit.module.declare_func_in_func(*id, self.b.func);
                self.b.ins().call(func_ref, args)
            }
            Callee::Cached(code) => {
                let sig = self.b.import_signature(code.signature.clone());
                let addr = self.b.ins().iconst(self.unit.ptr, code.addr as i64);
                self.b.ins().call_indirect(sig, addr, args)
            }
        }
    }

    /// A tail call of `callee` with `args` (the context first): the current frame is replaced.
    fn return_invoke(&mut self, callee: &Callee, args: &[Value]) {
        match callee {
            Callee::Local(id) => {
                let func_ref = self.unit.module.declare_func_in_func(*id, self.b.func);
                self.b.ins().return_call(func_ref, args);
            }
            Callee::Cached(code) => {
                let sig = self.b.import_signature(code.signature.clone());
                let addr = self.b.ins().iconst(self.unit.ptr, code.addr as i64);
                self.b.ins().return_call_indirect(sig, addr, args);
            }
        }
    }

    /// The depth check of a non-tail call (ADR 0035, point 7): the call would be the frame number `depth + 1` of the
    /// stack, and the interpreter panics before pushing a frame when the stack already holds MAX_DEPTH frames.
    fn enter_depth(&mut self, span: &Span) {
        let depth_offset = std::mem::offset_of!(JitCtx<'static>, depth) as i32;
        let flags = MemFlagsData::trusted();
        let depth = self.b.ins().load(types::I64, flags, self.ctx, depth_offset);
        let deeper = self.b.ins().iadd_imm_s(depth, 1);
        self.b.ins().store(flags, deeper, self.ctx, depth_offset);
        let too_deep = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, deeper, kachel_ir::MAX_DEPTH as i64);
        self.trap_if(too_deep, "E0506", &format!("stack overflow (depth {})", kachel_ir::MAX_DEPTH), span);
    }

    /// Removes the frame that `enter_depth` added, after the call returned.
    fn leave_depth(&mut self) {
        let depth_offset = std::mem::offset_of!(JitCtx<'static>, depth) as i32;
        let flags = MemFlagsData::trusted();
        let depth = self.b.ins().load(types::I64, flags, self.ctx, depth_offset);
        let back = self.b.ins().iadd_imm_s(depth, -1);
        self.b.ins().store(flags, back, self.ctx, depth_offset);
    }

    /// After a non-tail call `e` returned `results`: when the callee left a panic pending, the frame of this call site is
    /// added and the function returns (`kachel_jit_push_frame`). `callee_intrinsic` is whether the callee has no source
    /// location, which drops its frame (see `FrameSite`). Gives the value of the call.
    fn after_call(&mut self, e: &Expr, callee_intrinsic: bool, results: &[Value]) -> Result<Out, JitError> {
        let flags = MemFlagsData::trusted();
        let frame = self.unit.tables.frames.len() as u32;
        self.unit.tables.frames.push(FrameSite {
            function: self.name.clone(),
            file: self.file.clone(),
            span: e.span,
            callee_intrinsic,
        });
        let flag = self.b.ins().load(types::I8, flags, self.ctx, 0);
        let propagate = self.b.create_block();
        self.b.set_cold_block(propagate);
        let cont = self.b.create_block();
        self.b.ins().brif(flag, propagate, &[], cont, &[]);

        self.b.switch_to_block(propagate);
        let frame_id = self.b.ins().iconst(types::I32, i64::from(frame));
        let push = self.unit.module.declare_func_in_func(self.unit.push_frame_fn, self.b.func);
        self.b.ins().call(push, &[self.ctx, frame_id]);
        self.return_dummy();

        self.b.switch_to_block(cont);
        Ok(out_of(&e.ty, results.to_vec()))
    }

    /// A call through a function value (ADR 0044, Part B): the callee is evaluated first, then the arguments; the
    /// closure object is passed to the call, which owns it (the closure entry releases it). The code word is read from
    /// the closure object. A tail call is `return_call_indirect` (ADR 0042, point 4), so a chain of calls through
    /// function values does not grow the stack.
    fn indirect_call(&mut self, e: &Expr, callee: &Expr, args: &[Expr], tail: bool) -> Result<Out, JitError> {
        let Ty::Fn(params, ret) = unaliased(&callee.ty) else {
            return Err(self.unsupported(&format!("a call of a value of type {}", callee.ty), &e.span));
        };
        let mark = self.pending.len();
        let Some(closure) = self.value(callee)? else {
            return Ok(Out::Diverged);
        };
        self.hold(&callee.ty, &[closure]);
        let mut values = vec![self.ctx, closure];
        for arg in args {
            match self.expr(arg)? {
                Out::Value(words) => {
                    self.hold(&arg.ty, &words);
                    values.extend(words);
                }
                Out::Unit => {}
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        let signature = self.unit.closure_signature(params, ret, &self.file, &e.span)?;
        let sig_ref = self.b.import_signature(signature);
        if tail {
            // The arguments and the closure pass to the callee, and the other temporaries are released, as for a direct
            // tail call (`direct_call`).
            self.pending.truncate(mark);
            self.release_pending();
            let block = self.b.create_block();
            let mut passed = Vec::with_capacity(values.len());
            for v in &values {
                let t = self.b.func.dfg.value_type(*v);
                self.b.append_block_param(block, t);
                passed.push(BlockArg::Value(*v));
            }
            self.b.ins().jump(block, &passed);
            let frame = self.unit.tables.frames.len() as u32;
            self.unit.tables.frames.push(FrameSite {
                function: self.name.clone(),
                file: self.file.clone(),
                span: e.span,
                callee_intrinsic: false,
            });
            self.tails.push(Tail::Closure(block, sig_ref, frame));
            return Ok(Out::Diverged);
        }
        self.enter_depth(&e.span);
        self.pending.truncate(mark);
        let code = self.b.ins().load(self.unit.ptr, MemFlagsData::trusted(), closure, (8 * CLOSURE_CODE) as i32);
        let inst = self.b.ins().call_indirect(sig_ref, code, &values);
        let results = self.b.inst_results(inst).to_vec();
        self.leave_depth();
        self.after_call(e, false, &results)
    }

    /// A lambda: its closure object, which captures the values of the slots `captures` of this frame by value (ADR 0011).
    /// Each captured value is read as a new reference, which the object owns. Unit captures have no word.
    fn lambda_value(&mut self, e: &Expr, instance: usize, captures: &[usize]) -> Result<Out, JitError> {
        let mono = self.unit.mono;
        let function = &mono.instances[instance].func;
        let code = self.unit.lambda_code(instance)?;
        let mut words = Vec::new();
        let mut env: Vec<Part> = Vec::with_capacity(captures.len());
        for (slot, ty) in captures.iter().zip(&function.capture_tys) {
            let leaves = leaves(ty, &self.file, &e.span)?;
            if leaves.is_empty() {
                continue;
            }
            let values = self.use_slot(*slot, &leaves);
            for (leaf, value) in leaves.iter().zip(&values) {
                if leaf.counted {
                    self.retain(*value);
                }
                words.push(self.as_word(*value));
            }
            env.push((ty.clone(), leaves.iter().map(|l| l.counted).collect()));
        }
        self.unit.lambda_env.entry(instance).or_insert_with(|| env.clone());
        let object = self.closure_new(closure_word(self.unit.keys[instance]), env, &words, code)?;
        Ok(Out::Value(vec![object]))
    }

    /// A function item used as a value (ADR 0011: a top-level function is a closure with an empty environment): its
    /// closure object, whose entry is the item's wrapper.
    fn function_value(&mut self, instance: usize) -> Result<Out, JitError> {
        let code = self.unit.item_code(instance)?;
        let object = self.closure_new(closure_word(self.unit.keys[instance]), Vec::new(), &[], code)?;
        Ok(Out::Value(vec![object]))
    }

    /// A built-in used as a value (ADR 0036, "Callbacks"): its closure object, whose entry is a wrapper for the type it is
    /// used at. A built-in that runs in the JIT as a native is supported; the others are not compiled yet. Its function
    /// word is `u64::MAX`, as a built-in has no function of the program.
    fn builtin_value(&mut self, e: &Expr, builtin: Builtin) -> Result<Out, JitError> {
        if !runs_on_words(builtin) && !is_intrinsic_builtin(builtin) {
            return Err(self.unsupported(&format!("the built-in `{}` used as a value", builtin.name()), &e.span));
        }
        let code = self.unit.builtin_code(builtin, &e.ty, &e.span)?;
        let object = self.closure_new(BUILTIN_FUNCTION, Vec::new(), &[], code)?;
        Ok(Out::Value(vec![object]))
    }

    /// Makes a closure object with the environment `env` (one part per captured value, whose words are `words`, which the
    /// object owns), the code `code`, and `function` as its function id: `kachel_jit_closure_new` with the words in a
    /// stack slot.
    fn closure_new(
        &mut self,
        function: u64,
        env: Vec<Part>,
        words: &[Value],
        code: ClosureCode,
    ) -> Result<Value, JitError> {
        let ptr = self.unit.ptr;
        let site = self.unit.tables.closures.len() as u32;
        self.unit.tables.closures.push(ClosureSite { function, env });
        let size = (8 * words.len().max(1)) as u32;
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3));
        for (i, word) in words.iter().enumerate() {
            self.b.ins().stack_store(ptr, *word, slot, (8 * i) as i32);
        }
        let env_addr = self.b.ins().stack_addr(ptr, slot, 0);
        let entry_ref = self.unit.module.declare_func_in_func(code.entry, self.b.func);
        let entry_addr = self.b.ins().func_addr(ptr, entry_ref);
        let adapter_ref = self.unit.module.declare_func_in_func(code.adapter, self.b.func);
        let adapter_addr = self.b.ins().func_addr(ptr, adapter_ref);
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let id = self.unit.helper("kachel_jit_closure_new", &[ptr, types::I32, ptr, ptr, ptr], Some(types::I64));
        let make = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(make, &[self.ctx, site_id, env_addr, entry_addr, adapter_addr]);
        Ok(self.b.inst_results(inst)[0])
    }

    /// `while cond do body end`: the header tests the condition, the body jumps back to it, and `break` and `continue`
    /// jump to the exit and to the header. Its value is unit.
    fn while_loop(&mut self, cond: &Expr, body: &Expr) -> Result<Out, JitError> {
        let header = self.b.create_block();
        self.b.ins().jump(header, &[]);
        self.b.switch_to_block(header);
        let Some(condition) = self.value(cond)? else {
            // The condition leaves the function (or the loop), so the header is done and no exit is needed.
            self.b.seal_block(header);
            return Ok(Out::Diverged);
        };
        let body_block = self.b.create_block();
        let exit = self.b.create_block();
        self.b.ins().brif(condition, body_block, &[], exit, &[]);

        self.b.switch_to_block(body_block);
        let mark = self.pending.len();
        self.loops.push(Loop { cont: header, exit, mark });
        let out = self.expr(body)?;
        self.loops.pop();
        match out {
            Out::Value(words) => {
                self.release_values(&body.ty, &words);
                self.b.ins().jump(header, &[]);
            }
            Out::Unit => {
                self.b.ins().jump(header, &[]);
            }
            Out::Diverged => {}
        }
        // Every edge into the header is known now.
        self.b.seal_block(header);
        self.b.switch_to_block(exit);
        Ok(Out::Unit)
    }

    /// Stores the words `values` of a value of type `ty` in slot `slot` (a `let`, or a `var`'s assignment): the words the
    /// slot held before are released when they are counted, and the slot owns the new ones.
    fn store_slot(&mut self, slot: usize, ty: &Ty, values: &[Value]) -> Result<(), JitError> {
        let leaves = leaves(ty, &self.file, &self.span)?;
        for (i, leaf) in leaves.iter().enumerate() {
            if leaf.counted {
                let var = self.var(slot, i, leaf.t);
                let old = self.b.use_var(var);
                self.release_string(old);
                self.own_leaf(slot, i, leaf.t);
            }
        }
        self.def_slot(slot, ty, values)
    }

    /// The zero of machine type `t`.
    fn zero(&mut self, t: types::Type) -> Value {
        if t == types::F64 {
            self.b.ins().f64const(0.0)
        } else {
            self.b.ins().iconst(t, 0)
        }
    }

    /// Returns dummy results from the current function: a panic path has no value to give.
    fn return_dummy(&mut self) {
        self.release_pending();
        let ret = self.ret.clone();
        let dummies: Vec<Value> = ret.iter().map(|t| self.zero(*t)).collect();
        self.jump_exit(&dummies);
    }

    /// Leaves the function with the words `values` (none for unit): a jump to the exit block, which releases the owned
    /// slots (`finish_exits`).
    fn jump_exit(&mut self, values: &[Value]) {
        let args: Vec<BlockArg> = values.iter().map(|v| BlockArg::Value(*v)).collect();
        self.b.ins().jump(self.exit, &args);
    }

    /// Emits the blocks that leave the function other than by the exit: each tail call releases the owned slots and
    /// makes its call; then the exit block releases them and returns. Called once the whole body is compiled, so that
    /// every owned slot is known.
    fn finish_exits(&mut self) {
        // The predecessors of these blocks are all known now, so they are sealed before a variable is read in them
        // (a read in an unsealed block would add block parameters).
        for tail in std::mem::take(&mut self.tails) {
            match tail {
                Tail::Direct(block, callee) => {
                    self.b.switch_to_block(block);
                    let params = self.b.block_params(block).to_vec();
                    self.b.seal_block(block);
                    self.release_owned();
                    self.return_invoke(&callee, &params);
                }
                Tail::Closure(block, sig, frame) => {
                    self.b.switch_to_block(block);
                    let params = self.b.block_params(block).to_vec();
                    self.b.seal_block(block);
                    // The closure object is held by the block (its argument), so its words can be read here.
                    let func =
                        self.b.ins().load(types::I64, MemFlagsData::trusted(), params[1], (8 * CLOSURE_FUNC) as i32);
                    let code =
                        self.b.ins().load(self.unit.ptr, MemFlagsData::trusted(), params[1], (8 * CLOSURE_CODE) as i32);
                    let intrinsic = self.b.create_block();
                    let tail = self.b.create_block();
                    let is_builtin = self.b.ins().icmp_imm_s(IntCC::Equal, func, BUILTIN_FUNCTION as i64);
                    self.b.ins().brif(is_builtin, intrinsic, &[], tail, &[]);

                    self.b.switch_to_block(tail);
                    self.b.seal_block(tail);
                    self.release_owned();
                    self.b.ins().return_call_indirect(sig, code, &params);

                    // A built-in is called as an ordinary call, so that its panic gets this frame (`push_frame`).
                    self.b.switch_to_block(intrinsic);
                    self.b.seal_block(intrinsic);
                    let inst = self.b.ins().call_indirect(sig, code, &params);
                    let results = self.b.inst_results(inst).to_vec();
                    let flag = self.b.ins().load(types::I8, MemFlagsData::trusted(), self.ctx, 0);
                    let propagate = self.b.create_block();
                    let done = self.b.create_block();
                    self.b.ins().brif(flag, propagate, &[], done, &[]);

                    self.b.switch_to_block(propagate);
                    self.b.seal_block(propagate);
                    let frame_id = self.b.ins().iconst(types::I32, i64::from(frame));
                    let push = self.unit.module.declare_func_in_func(self.unit.push_frame_fn, self.b.func);
                    self.b.ins().call(push, &[self.ctx, frame_id]);
                    self.return_dummy();

                    self.b.switch_to_block(done);
                    self.b.seal_block(done);
                    self.jump_exit(&results);
                }
            }
        }
        self.b.switch_to_block(self.exit);
        let results = self.b.block_params(self.exit).to_vec();
        self.b.seal_block(self.exit);
        self.release_owned();
        self.b.ins().return_(&results);
    }

    /// Records that the counted words of slot `slot` (of type `ty`) own their objects: a string, a function value, or a
    /// boxed object, which the code retains and releases.
    fn own(&mut self, slot: usize, ty: &Ty) {
        let flags = self.counted_of(ty);
        for (i, counted) in flags.into_iter().enumerate() {
            if counted {
                self.own_leaf(slot, i, types::I64);
            }
        }
    }

    fn own_leaf(&mut self, slot: usize, part: usize, t: types::Type) {
        if !self.owned.contains(&(slot, part, t)) {
            self.owned.push((slot, part, t));
        }
    }

    /// Releases the owned words: a word that was never assigned on the path holds 0, which releases nothing.
    fn release_owned(&mut self) {
        for (slot, part, t) in self.owned.clone() {
            let var = self.var(slot, part, t);
            let value = self.b.use_var(var);
            self.release_string(value);
        }
    }

    /// Releases the counted words of the borrowed parameters among `params`, whose words are `words` in the layout of
    /// `bind_params`. Used by a caller that owns the arguments of a borrowing callee (a closure entry, an item wrapper).
    fn release_borrowed(&mut self, params: &[Ty], words: &[Value], borrowed: &[bool]) -> Result<(), JitError> {
        let mut next = 0;
        for (param, is_borrowed) in params.iter().zip(borrowed) {
            let ls = leaves(param, &self.file, &self.span)?;
            if *is_borrowed {
                for (leaf, value) in ls.iter().zip(&words[next..next + ls.len()]) {
                    if leaf.counted {
                        self.release_string(*value);
                    }
                }
            }
            next += ls.len();
        }
        Ok(())
    }

    /// Releases the counted words that the expressions being compiled hold (the control flow leaves them behind).
    fn release_pending(&mut self) {
        for held in self.pending.clone() {
            self.release_held(held);
        }
    }

    /// Releases one held value: a counted word is released, a reuse token is freed.
    fn release_held(&mut self, held: Pending) {
        match held {
            Pending::Counted(value) => self.release_string(value),
            Pending::Token(token) => self.free_token(token),
        }
    }

    /// Releases the pending values from index `mark` on: the ones a `break` or a `continue` leaves behind, when the values
    /// below `mark` belong to the code around the loop.
    fn release_pending_from(&mut self, mark: usize) {
        for index in mark..self.pending.len() {
            let held = self.pending[index];
            self.release_held(held);
        }
    }

    /// Holds the counted words of `values`, a value of type `ty`, as temporaries of the expression being compiled
    /// (`release_pending`).
    fn hold(&mut self, ty: &Ty, values: &[Value]) {
        for value in self.counted_words(ty, values) {
            self.pending.push(Pending::Counted(value));
        }
    }

    /// Releases the counted words of `values`, a value of type `ty` that the code owns.
    fn release_values(&mut self, ty: &Ty, values: &[Value]) {
        for value in self.counted_words(ty, values) {
            self.release_string(value);
        }
    }

    /// Retains the counted words of `values`, a value of type `ty` that the code copies.
    fn retain_values(&mut self, ty: &Ty, values: &[Value]) {
        for value in self.counted_words(ty, values) {
            self.retain(value);
        }
    }

    /// The counted words among `values`, a value of type `ty`.
    fn counted_words(&self, ty: &Ty, values: &[Value]) -> Vec<Value> {
        let flags = self.counted_of(ty);
        values.iter().zip(flags).filter(|(_, counted)| *counted).map(|(v, _)| *v).collect()
    }

    /// Whether each word of a value of type `ty` is counted (empty for a type without words).
    fn counted_of(&self, ty: &Ty) -> Vec<bool> {
        leaves(ty, &self.file, &self.span).map(|leaves| leaves.iter().map(|l| l.counted).collect()).unwrap_or_default()
    }

    /// Frees the memory of the reuse token `token` that no constructor took (`kachel_rt::free_token`).
    fn free_token(&mut self, token: Value) {
        let free = self.unit.helper("kachel_jit_free_token", &[types::I64], None);
        let free = self.unit.module.declare_func_in_func(free, self.b.func);
        self.b.ins().call(free, &[token]);
    }

    /// The reuse token of the scrutinee `object` of a reuse arm (`kachel_rt::drop_reuse`): the object's memory when it was
    /// unique (its fields are released), else 0 (one reference was released).
    fn drop_reuse(&mut self, object: Value) -> Value {
        let drop = self.unit.helper("kachel_jit_drop_reuse", &[types::I64], Some(types::I64));
        let drop = self.unit.module.declare_func_in_func(drop, self.b.func);
        let inst = self.b.ins().call(drop, &[object]);
        self.b.inst_results(inst)[0]
    }

    /// The reuse token of the constructor `e`, when `e` is the value of a reuse arm (ADR 0054, 67-D point 3). The token
    /// leaves the pending values: the constructor takes it, so the arm no longer frees it. Called once the constructor's
    /// arguments are evaluated: an argument that leaves the function frees the token like any pending value.
    fn take_token(&mut self, e: &Expr) -> Option<Value> {
        let token = self.tokens.remove(&rc::addr_of(e))?;
        if let Some(at) = self.pending.iter().rposition(|held| *held == Pending::Token(token)) {
            self.pending.remove(at);
        }
        Some(token)
    }

    /// Releases the object `value` (a reference the code owns); a null word releases nothing.
    fn release_string(&mut self, value: Value) {
        let release = self.unit.helper("kachel_jit_release", &[types::I64], None);
        let release = self.unit.module.declare_func_in_func(release, self.b.func);
        self.b.ins().call(release, &[value]);
    }

    /// The body of the closure value of `print`, `assert` or `panic` (`compile_builtin_wrapper`): `params` are the
    /// parameter types and `words` the words of the arguments, which the entry owns. A failing assert or a panic is raised
    /// at `span`, the call of the value.
    fn intrinsic_wrapper(&mut self, builtin: Builtin, params: &[Ty], words: &[Value], span: &Span) -> Out {
        match builtin {
            Builtin::Print => {
                let ty = &params[0];
                let slot = self.words_slot(words);
                let info = self.info_of(ty);
                let ptr = self.unit.ptr;
                let id = self.unit.helper("kachel_jit_print_words", &[ptr, ptr, ptr], None);
                let print = self.unit.module.declare_func_in_func(id, self.b.func);
                self.b.ins().call(print, &[self.ctx, info, slot]);
                self.release_values(ty, words);
                Out::Unit
            }
            Builtin::Assert => {
                let failed = self.b.ins().icmp_imm_s(IntCC::Equal, words[0], 0);
                self.trap_if(failed, "E0504", "assertion failed", span);
                Out::Unit
            }
            _ => {
                self.panic_text(span, words[0]);
                self.release_string(words[0]);
                self.return_dummy();
                Out::Diverged
            }
        }
    }

    /// `assert(cond)` called directly: a false condition panics with E0504 and `assertion failed: TEXT` at the assert,
    /// as the interpreter does (`eval_assert`). Gives unit.
    fn assert_(&mut self, e: &Expr, cond: &Expr, text: &str) -> Result<Out, JitError> {
        let Some(holds) = self.value(cond)? else {
            return Ok(Out::Diverged);
        };
        let failed = self.b.ins().icmp_imm_s(IntCC::Equal, holds, 0);
        self.trap_if(failed, "E0504", &format!("assertion failed: {text}"), &e.span);
        Ok(Out::Unit)
    }

    /// `panic(message)`: raises E0505 with the text of the string at the call (the interpreter's `Builtin::Panic`). The
    /// call does not return, so the value is diverged.
    fn panic_call(&mut self, e: &Expr, args: &[Expr]) -> Result<Out, JitError> {
        let [message] = args else { unreachable!("sema checks the arity of panic") };
        let Some(values) = self.values(message)? else {
            return Ok(Out::Diverged);
        };
        self.panic_text(&e.span, values[0]);
        // The helper copies the message, so the string is released after it and before the return.
        self.release_values(&message.ty, &values);
        self.return_dummy();
        Ok(Out::Diverged)
    }

    /// The call of the panic of a string `text` (a string word, borrowed) at `span`, as the built-in `panic` raises it.
    /// The caller returns from the function afterwards.
    fn panic_text(&mut self, span: &Span, text: Value) {
        let site_id = self.panic_site("E0505", "", span);
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_panic_text", &[ptr, types::I32, types::I64], None);
        let panic = self.unit.module.declare_func_in_func(id, self.b.func);
        self.b.ins().call(panic, &[self.ctx, site_id, text]);
    }

    /// `print(x)`: an int or a bool through its helper, any other value through `print_words`, which shows it as the
    /// interpreter does.
    fn print(&mut self, e: &Expr, args: &[Expr]) -> Result<Out, JitError> {
        let [arg] = args else { unreachable!("sema checks the arity of print") };
        if leaves(&arg.ty, &self.file, &e.span).is_err() {
            return Err(self.unsupported(&format!("`print` of a value of type {}", arg.ty), &e.span));
        }
        let Some(values) = self.values(arg)? else {
            return Ok(Out::Diverged);
        };
        match unaliased(&arg.ty) {
            Ty::Int => {
                let print = self.unit.module.declare_func_in_func(self.unit.print_int_fn, self.b.func);
                self.b.ins().call(print, &[self.ctx, values[0]]);
            }
            Ty::Bool => {
                let print = self.unit.module.declare_func_in_func(self.unit.print_bool_fn, self.b.func);
                self.b.ins().call(print, &[self.ctx, values[0]]);
            }
            _ => {
                let words = self.words_slot(&values);
                let info = self.info_of(&arg.ty);
                let ptr = self.unit.ptr;
                let id = self.unit.helper("kachel_jit_print_words", &[ptr, ptr, ptr], None);
                let print = self.unit.module.declare_func_in_func(id, self.b.func);
                self.b.ins().call(print, &[self.ctx, info, words]);
            }
        }
        self.release_values(&arg.ty, &values);
        Ok(Out::Unit)
    }

    /// The interned type information of `ty`, as a constant pointer (it lives for the whole run).
    fn info_of(&mut self, ty: &Ty) -> Value {
        let info = kachel_rt::type_info(ty) as *const kachel_rt::TypeInfo as i64;
        self.b.ins().iconst(self.unit.ptr, info)
    }

    /// The address of a stack slot holding the words `values` (as words), for a call that reads them.
    fn words_slot(&mut self, values: &[Value]) -> Value {
        let ptr = self.unit.ptr;
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            (8 * values.len().max(1)) as u32,
            3,
        ));
        for (i, value) in values.iter().enumerate() {
            let word = self.as_word(*value);
            self.b.ins().stack_store(ptr, word, slot, (8 * i) as i32);
        }
        self.b.ins().stack_addr(ptr, slot, 0)
    }

    /// The word of a machine value: a float as its bits, a bool widened to 0 or 1.
    fn as_word(&mut self, value: Value) -> Value {
        to_word(&mut self.b, value)
    }

    /// The conversions `int`, `float`, `px` and `ms` (ADR 0036 "Natives"): done inline, with the panics of the native
    /// (E0507 for `int` of NaN or of a value outside the range of int).
    fn conversion(&mut self, e: &Expr, builtin: Builtin, args: &[Expr]) -> Result<Out, JitError> {
        let [arg] = args else { unreachable!("sema checks the arity of {}", builtin.name()) };
        let Some(value) = self.value(arg)? else {
            return Ok(Out::Diverged);
        };
        let out = match (builtin, unaliased(&arg.ty)) {
            (Builtin::Int, Ty::Float) => {
                let nan = self.b.ins().fcmp(FloatCC::Unordered, value, value);
                self.trap_if(nan, "E0507", "cannot convert NaN to int", &e.span);
                // The bounds are the powers of two that i64 cannot reach: values in [-2^63, 2^63) fit (as the native).
                let low = self.b.ins().f64const(-9.223_372_036_854_776e18);
                let high = self.b.ins().f64const(9.223_372_036_854_776e18);
                let above = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, value, low);
                let below = self.b.ins().fcmp(FloatCC::LessThan, value, high);
                let inside = self.b.ins().band(above, below);
                let outside = self.b.ins().bxor_imm_u(inside, 1);
                self.trap_if(outside, "E0507", "float out of int range", &e.span);
                self.b.ins().fcvt_to_sint_sat(types::I64, value)
            }
            (Builtin::Float, Ty::Int | Ty::Duration) => self.b.ins().fcvt_from_sint(types::F64, value),
            (Builtin::Float, Ty::Length) => value,
            (Builtin::Px, Ty::Float) => value,
            (Builtin::Ms, Ty::Int) => value,
            _ => return Err(self.unsupported(&format!("`{}` of a value of type {}", builtin.name(), arg.ty), &e.span)),
        };
        Ok(Out::Value(vec![out]))
    }

    fn neg(&mut self, e: &Expr, x: &Expr) -> Result<Out, JitError> {
        if matches!(unaliased(&x.ty), Ty::Vec(_)) {
            // Each component is negated (ADR 0084).
            let Out::Value(words) = self.expr(x)? else { return Ok(Out::Diverged) };
            let negated = words.into_iter().map(|w| self.b.ins().fneg(w)).collect();
            return Ok(Out::Value(negated));
        }
        let Some(value) = self.value(x)? else {
            return Ok(Out::Diverged);
        };
        match self.b.func.dfg.value_type(value) {
            t if t == types::F64 => Ok(Out::Value(vec![self.b.ins().fneg(value)])),
            t if t == types::I64 => {
                let zero = self.b.ins().iconst(types::I64, 0);
                let (negated, overflow) = self.b.ins().ssub_overflow(zero, value);
                self.trap_if(overflow, "E0501", "integer overflow", &e.span);
                Ok(Out::Value(vec![negated]))
            }
            _ => Err(self.unsupported(&format!("negation of a value of type {}", x.ty), &e.span)),
        }
    }

    fn not(&mut self, e: &Expr, x: &Expr) -> Result<Out, JitError> {
        self.expect_type(&x.ty, types::I8, "`not`", &e.span)?;
        let Some(value) = self.value(x)? else {
            return Ok(Out::Diverged);
        };
        Ok(Out::Value(vec![self.b.ins().bxor_imm_u(value, 1)]))
    }

    /// The operand types the operator takes: ints for arithmetic, ints or bools for comparisons. Other types are not
    /// compiled yet.
    fn expect_type(&self, ty: &Ty, want: types::Type, what: &str, span: &Span) -> Result<(), JitError> {
        match machine_type(ty, &self.file, span)? {
            Some(t) if t == want => Ok(()),
            _ => Err(self.unsupported(&format!("{what} on a value of type {ty}"), span)),
        }
    }

    fn binary(&mut self, e: &Expr, op: BinOp, lhs: &Expr, rhs: &Expr) -> Result<Out, JitError> {
        match op {
            BinOp::And => return self.logical(true, lhs, rhs),
            BinOp::Or => return self.logical(false, lhs, rhs),
            BinOp::Concat => return self.concat(lhs, rhs),
            _ if matches!(unaliased(&lhs.ty), Ty::Vec(_)) || matches!(unaliased(&rhs.ty), Ty::Vec(_)) => {
                return self.vector_binary(op, lhs, rhs);
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge if is_structural(&lhs.ty) => {
                return self.structural(op, lhs, rhs);
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let t = machine_type(&lhs.ty, &self.file, &e.span)?;
                if t != Some(types::I64) && t != Some(types::I8) && t != Some(types::F64) {
                    return Err(
                        self.unsupported(&format!("the comparison `{op:?}` of a value of type {}", lhs.ty), &e.span)
                    );
                }
            }
            _ => {
                let t = machine_type(&lhs.ty, &self.file, &e.span)?;
                if t != Some(types::I64) && t != Some(types::F64) {
                    return Err(
                        self.unsupported(&format!("the operator `{op:?}` on a value of type {}", lhs.ty), &e.span)
                    );
                }
            }
        }
        let mark = self.pending.len();
        let Some((lw, l_release)) = self.borrowed(lhs)? else {
            return Ok(Out::Diverged);
        };
        let l = lw[0];
        if l_release {
            self.hold(&lhs.ty, &[l]);
        }
        let Some((rw, r_release)) = self.borrowed(rhs)? else {
            self.pending.truncate(mark);
            return Ok(Out::Diverged);
        };
        let r = rw[0];
        self.pending.truncate(mark);
        if unaliased(&lhs.ty) == &Ty::Str {
            let result = self.string_comparison(op, l, r);
            // The operands are only looked at: an owned one is released here, a borrowed one is left to its slot.
            if l_release {
                self.release_string(l);
            }
            if r_release {
                self.release_string(r);
            }
            return Ok(Out::Value(vec![result]));
        }
        if self.b.func.dfg.value_type(l) == types::F64 {
            return Ok(Out::Value(vec![self.float_binary(op, l, r)]));
        }
        let result = match op {
            BinOp::Add => {
                let (sum, overflow) = self.b.ins().sadd_overflow(l, r);
                self.trap_if(overflow, "E0501", "integer overflow", &e.span);
                sum
            }
            BinOp::Sub => {
                let (difference, overflow) = self.b.ins().ssub_overflow(l, r);
                self.trap_if(overflow, "E0501", "integer overflow", &e.span);
                difference
            }
            BinOp::Mul => {
                let (product, overflow) = self.b.ins().smul_overflow(l, r);
                self.trap_if(overflow, "E0501", "integer overflow", &e.span);
                product
            }
            BinOp::Div | BinOp::Rem => self.divide(op == BinOp::Div, l, r, &e.span),
            BinOp::Eq => self.b.ins().icmp(IntCC::Equal, l, r),
            BinOp::Ne => self.b.ins().icmp(IntCC::NotEqual, l, r),
            BinOp::Lt => self.b.ins().icmp(IntCC::SignedLessThan, l, r),
            BinOp::Le => self.b.ins().icmp(IntCC::SignedLessThanOrEqual, l, r),
            BinOp::Gt => self.b.ins().icmp(IntCC::SignedGreaterThan, l, r),
            BinOp::Ge => self.b.ins().icmp(IntCC::SignedGreaterThanOrEqual, l, r),
            BinOp::Concat | BinOp::And | BinOp::Or => unreachable!("handled above"),
        };
        Ok(Out::Value(vec![result]))
    }

    /// `vec2(...)` and the other makers (ADR 0084): the components of the arguments in order. A `Color` gives its
    /// premultiplied components, computed as `value_ops::premultiplied` does: each channel as `c / 255 * (a / 255)`.
    fn vector(&mut self, args: &[Expr]) -> Result<Out, JitError> {
        let mut words = Vec::new();
        for arg in args {
            let Out::Value(values) = self.expr(arg)? else { return Ok(Out::Diverged) };
            if matches!(unaliased(&arg.ty), Ty::Color) {
                let color = values[0];
                let alpha_byte = self.b.ins().ushr_imm_u(color, 24);
                let alpha_byte = self.b.ins().band_imm_u(alpha_byte, 0xff);
                let alpha = self.b.ins().fcvt_from_uint(types::F64, alpha_byte);
                let full = self.b.ins().f64const(255.0);
                let alpha = self.b.ins().fdiv(alpha, full);
                for shift in [0, 8, 16] {
                    let channel = self.b.ins().ushr_imm_u(color, shift);
                    let channel = self.b.ins().band_imm_u(channel, 0xff);
                    let channel = self.b.ins().fcvt_from_uint(types::F64, channel);
                    let channel = self.b.ins().fdiv(channel, full);
                    words.push(self.b.ins().fmul(channel, alpha));
                }
                words.push(alpha);
            } else {
                words.extend(values);
            }
        }
        Ok(Out::Value(words))
    }

    /// An operator on two vectors of one type: an arithmetic operator per component, with the float meaning of each
    /// (the `float_binary` of a `float`), and `==` and `!=` as the conjunction of the component comparisons (ADR 0084).
    fn vector_binary(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr) -> Result<Out, JitError> {
        let Out::Value(l) = self.expr(lhs)? else { return Ok(Out::Diverged) };
        let Out::Value(r) = self.expr(rhs)? else { return Ok(Out::Diverged) };
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let mut same = self.b.ins().iconst(types::I8, 1);
            for (a, b) in l.into_iter().zip(r) {
                let equal = self.b.ins().fcmp(FloatCC::Equal, a, b);
                same = self.b.ins().band(same, equal);
            }
            return Ok(Out::Value(vec![if op == BinOp::Eq { same } else { self.b.ins().bxor_imm_u(same, 1) }]));
        }
        // A vector beside a `float` (ADR 0084) has one value for the `float`, which every component takes.
        let n = l.len().max(r.len());
        let component = |v: &[Value], i: usize| if v.len() == 1 { v[0] } else { v[i] };
        let result = (0..n).map(|i| self.float_binary(op, component(&l, i), component(&r, i))).collect();
        Ok(Out::Value(result))
    }

    /// A comparison of two tuples, records or enums (ADR 0015 order, `value_ops::eq` and `order` on the words under the
    /// operand's type). The operands are borrowed (`borrowed`): an owned one is released here, as the string comparison's
    /// operands are.
    fn structural(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr) -> Result<Out, JitError> {
        let mark = self.pending.len();
        let Some((l, l_release)) = self.borrowed(lhs)? else {
            return Ok(Out::Diverged);
        };
        if l_release {
            self.hold(&lhs.ty, &l);
        }
        let Some((r, r_release)) = self.borrowed(rhs)? else {
            self.pending.truncate(mark);
            return Ok(Out::Diverged);
        };
        self.pending.truncate(mark);
        let info = self.info_of(&lhs.ty);
        let (left, right) = (self.words_slot(&l), self.words_slot(&r));
        let ptr = self.unit.ptr;
        let result = match op {
            BinOp::Eq | BinOp::Ne => {
                let id = self.unit.helper("kachel_jit_equal_words", &[ptr, ptr, ptr], Some(types::I8));
                let equal = self.unit.module.declare_func_in_func(id, self.b.func);
                let inst = self.b.ins().call(equal, &[info, left, right]);
                let same = self.b.inst_results(inst)[0];
                if op == BinOp::Eq {
                    same
                } else {
                    self.b.ins().bxor_imm_u(same, 1)
                }
            }
            _ => {
                let id = self.unit.helper("kachel_jit_order_words", &[ptr, ptr, ptr], Some(types::I8));
                let order = self.unit.module.declare_func_in_func(id, self.b.func);
                let inst = self.b.ins().call(order, &[info, left, right]);
                let o = self.b.inst_results(inst)[0];
                match op {
                    BinOp::Lt => self.b.ins().icmp_imm_s(IntCC::Equal, o, -1),
                    BinOp::Le => self.b.ins().icmp_imm_s(IntCC::NotEqual, o, 1),
                    BinOp::Gt => self.b.ins().icmp_imm_s(IntCC::Equal, o, 1),
                    _ => self.b.ins().icmp_imm_s(IntCC::NotEqual, o, -1),
                }
            }
        };
        if l_release {
            self.release_values(&lhs.ty, &l);
        }
        if r_release {
            self.release_values(&rhs.ty, &r);
        }
        Ok(Out::Value(vec![result]))
    }

    /// An operator on two floats (a `float` or a `Length`). `==` and `!=` are IEEE (`NaN != NaN`, `0.0 == -0.0`); the
    /// other comparisons test the order of ADR 0015 (`value_ops::float_order`), which the helper gives.
    fn float_binary(&mut self, op: BinOp, l: Value, r: Value) -> Value {
        match op {
            BinOp::Add => self.b.ins().fadd(l, r),
            BinOp::Sub => self.b.ins().fsub(l, r),
            BinOp::Mul => self.b.ins().fmul(l, r),
            BinOp::Div => self.b.ins().fdiv(l, r),
            BinOp::Rem => {
                let id = self.unit.helper("kachel_jit_fmod", &[types::F64, types::F64], Some(types::F64));
                let fmod = self.unit.module.declare_func_in_func(id, self.b.func);
                let inst = self.b.ins().call(fmod, &[l, r]);
                self.b.inst_results(inst)[0]
            }
            BinOp::Eq => self.b.ins().fcmp(FloatCC::Equal, l, r),
            BinOp::Ne => self.b.ins().fcmp(FloatCC::NotEqual, l, r),
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let id = self.unit.helper("kachel_jit_float_order", &[types::F64, types::F64], Some(types::I8));
                let order = self.unit.module.declare_func_in_func(id, self.b.func);
                let inst = self.b.ins().call(order, &[l, r]);
                let o = self.b.inst_results(inst)[0];
                match op {
                    BinOp::Lt => self.b.ins().icmp_imm_s(IntCC::Equal, o, -1),
                    BinOp::Le => self.b.ins().icmp_imm_s(IntCC::NotEqual, o, 1),
                    BinOp::Gt => self.b.ins().icmp_imm_s(IntCC::Equal, o, 1),
                    _ => self.b.ins().icmp_imm_s(IntCC::NotEqual, o, -1),
                }
            }
            _ => unreachable!("sema rejects {op:?} on float"),
        }
    }

    /// Integer division or remainder. A zero divisor panics (E0502); `i64::MIN / -1` overflows (E0501). The remainder of
    /// `i64::MIN % -1` is 0, as in the interpreter, and the machine instruction is not run on it.
    fn divide(&mut self, quotient: bool, l: Value, r: Value, span: &Span) -> Value {
        let zero = self.b.ins().icmp_imm_s(IntCC::Equal, r, 0);
        self.trap_if(zero, "E0502", "division by zero", span);
        let minus_one = self.b.ins().icmp_imm_s(IntCC::Equal, r, -1);
        if quotient {
            let min = self.b.ins().icmp_imm_s(IntCC::Equal, l, i64::MIN);
            let overflow = self.b.ins().band(min, minus_one);
            self.trap_if(overflow, "E0501", "integer overflow", span);
            self.b.ins().sdiv(l, r)
        } else {
            let one = self.b.ins().iconst(types::I64, 1);
            let safe = self.b.ins().select(minus_one, one, r);
            let remainder = self.b.ins().srem(l, safe);
            let zero = self.b.ins().iconst(types::I64, 0);
            self.b.ins().select(minus_one, zero, remainder)
        }
    }

    /// `a and b` / `a or b`: `b` is evaluated only when it decides the result.
    fn logical(&mut self, and: bool, lhs: &Expr, rhs: &Expr) -> Result<Out, JitError> {
        let Some(l) = self.value(lhs)? else {
            return Ok(Out::Diverged);
        };
        let rhs_block = self.b.create_block();
        let short = self.b.create_block();
        let merge = self.b.create_block();
        self.b.append_block_param(merge, types::I8);
        if and {
            self.b.ins().brif(l, rhs_block, &[], short, &[]);
        } else {
            self.b.ins().brif(l, short, &[], rhs_block, &[]);
        }

        self.b.switch_to_block(rhs_block);
        if let Some(r) = self.value(rhs)? {
            self.b.ins().jump(merge, &[BlockArg::Value(r)]);
        }

        self.b.switch_to_block(short);
        let decided = self.b.ins().iconst(types::I8, i64::from(!and));
        self.b.ins().jump(merge, &[BlockArg::Value(decided)]);

        self.b.switch_to_block(merge);
        Ok(Out::Value(vec![self.b.block_params(merge)[0]]))
    }

    fn if_(&mut self, e: &Expr, cond: &Expr, then: &Expr, els: &Expr) -> Result<Out, JitError> {
        let Some(condition) = self.value(cond)? else {
            return Ok(Out::Diverged);
        };
        let result = leaves(&e.ty, &self.file, &e.span)?;
        let then_block = self.b.create_block();
        let else_block = self.b.create_block();
        let merge = self.b.create_block();
        for leaf in &result {
            self.b.append_block_param(merge, leaf.t);
        }
        self.b.ins().brif(condition, then_block, &[], else_block, &[]);

        let mut reached = false;
        for (block, branch) in [(then_block, then), (else_block, els)] {
            self.b.switch_to_block(block);
            match self.expr(branch)? {
                Out::Value(values) => {
                    let args: Vec<BlockArg> = values.iter().map(|v| BlockArg::Value(*v)).collect();
                    self.b.ins().jump(merge, &args);
                    reached = true;
                }
                Out::Unit => {
                    self.b.ins().jump(merge, &[]);
                    reached = true;
                }
                Out::Diverged => {}
            }
        }

        self.b.switch_to_block(merge);
        if !reached {
            // Both branches left the function: the merge block has no predecessor, so it gets a trap.
            self.b.ins().trap(TrapCode::unwrap_user(1));
            return Ok(Out::Diverged);
        }
        let values = self.b.block_params(merge).to_vec();
        Ok(out_of(&e.ty, values))
    }

    fn block(&mut self, stmts: &[Stmt], tail: Option<&Expr>) -> Result<Out, JitError> {
        for stmt in stmts {
            match stmt {
                Stmt::Let { slot, value } => match self.expr(value)? {
                    // The slot's previous counted words are released (a `let` in a loop runs again).
                    Out::Value(values) => self.store_slot(*slot, &value.ty, &values)?,
                    Out::Unit => {}
                    Out::Diverged => return Ok(Out::Diverged),
                },
                Stmt::Expr(x) => match self.expr(x)? {
                    Out::Diverged => return Ok(Out::Diverged),
                    Out::Value(values) => self.release_values(&x.ty, &values),
                    Out::Unit => {}
                },
                Stmt::Return(x) => {
                    match self.expr(x)? {
                        Out::Value(values) => {
                            self.release_pending();
                            self.jump_exit(&values);
                        }
                        Out::Unit => {
                            self.release_pending();
                            self.jump_exit(&[]);
                        }
                        Out::Diverged => {}
                    }
                    return Ok(Out::Diverged);
                }
                Stmt::Assign { slot, value } => {
                    if let Some((array_ty, item)) = append_item(*slot, value) {
                        if let Out::Diverged = self.append_assign(*slot, array_ty, item)? {
                            return Ok(Out::Diverged);
                        }
                        continue;
                    }
                    match self.expr(value)? {
                        Out::Value(values) => self.store_slot(*slot, &value.ty, &values)?,
                        Out::Unit => {}
                        Out::Diverged => return Ok(Out::Diverged),
                    }
                }
                Stmt::Break => {
                    let lp = *self.loops.last().expect("sema checks that break is in a loop");
                    self.release_pending_from(lp.mark);
                    self.b.ins().jump(lp.exit, &[]);
                    return Ok(Out::Diverged);
                }
                Stmt::Continue => {
                    let lp = *self.loops.last().expect("sema checks that continue is in a loop");
                    self.release_pending_from(lp.mark);
                    self.b.ins().jump(lp.cont, &[]);
                    return Ok(Out::Diverged);
                }
                Stmt::Update { slot, root, path, value, span } => {
                    if let Out::Diverged = self.update_place(*slot, root, path, value, span)? {
                        return Ok(Out::Diverged);
                    }
                }
                Stmt::WriteState { slot, value, name, span } => {
                    if let Out::Diverged = self.write_state(*slot, value, name, span)? {
                        return Ok(Out::Diverged);
                    }
                }
            }
        }
        match tail {
            Some(tail) => self.expr(tail),
            None => Ok(Out::Unit),
        }
    }

    /// `json.decode` (ADR 0020): the `Result` of decoding the text of `arg` into the type `schema` describes. The schema
    /// and the prelude enums go to a table of the code; the helper reads the text and builds the result (the same words as
    /// the interpreter's `decode_with`). The text is released after the call, as the arguments of a native are.
    fn json_decode(&mut self, schema: &JsonSchema, arg: &Expr) -> Result<Out, JitError> {
        let mark = self.pending.len();
        let Some(text) = self.values(arg)? else {
            self.pending.truncate(mark);
            return Ok(Out::Diverged);
        };
        self.hold(&arg.ty, &text);
        self.pending.truncate(mark);
        let site = self.unit.tables.json.len() as u32;
        let enums = DecodeEnums::of(&self.unit.mono.enums);
        self.unit.tables.json.push(runtime::JsonSite { schema: schema.clone(), enums });
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_json_decode", &[ptr, types::I32, types::I64], Some(types::I64));
        let decode = self.unit.module.declare_func_in_func(id, self.b.func);
        // The argument is a string (sema checks it): one word.
        let inst = self.b.ins().call(decode, &[self.ctx, site_id, text[0]]);
        let result = self.b.inst_results(inst)[0];
        self.release_values(&arg.ty, &text);
        Ok(Out::Value(vec![result]))
    }

    /// A call of a native of the standard library (`std/math` and the float natives, `std/str`). Its signature is the one
    /// the call gives: the argument types as parameters and the type of the call as the result.
    fn native_expr(&mut self, e: &Expr, native: Native, args: &[Expr], tys: &[Ty]) -> Result<Out, JitError> {
        if is_service(native) {
            return self.service_call(e, native, args);
        }
        if !native_compiled(native, self.unit.session) {
            return Err(self.unsupported("a call of a standard library native (not compiled yet)", &e.span));
        }
        let Some(function) = kachel_rt::natives::native_fn(native) else {
            return Err(self.unsupported("a call of a standard library native (not compiled yet)", &e.span));
        };
        let params: Vec<Ty> = args.iter().map(|a| a.ty.to_ty()).collect();
        self.native_call(e, function, &params, &e.ty, args, Some(tys))
    }

    /// A call of a service (`std/time`, `std/proc`, `kachel/niri`, `kachel/shell`; `is_service`). The helper
    /// A call of a dynamic function (ADR 0050, Amendment): the interpreter runs it with the substitution of the call, in
    /// the output and the session of this run (`kachel_jit_interp_call`). The arguments are borrowed words, as for a service
    /// call, and are released after it. The call is a frame of its own: a panic of the interpreter gets this call's frame.
    fn interp_call(
        &mut self,
        e: &Expr,
        function: FnId,
        subst: &kachel_rt::subst::Subst,
        args: &[Expr],
        tail: bool,
    ) -> Result<Out, JitError> {
        for arg in args {
            if crosses_to_interp(&arg.ty) {
                return Err(self.unsupported(
                    "a function, signal or element passed to a dynamic function (not shared with the interpreter yet)",
                    &arg.span,
                ));
            }
        }
        if crosses_to_interp(&e.ty) {
            return Err(self.unsupported(
                "a dynamic function that returns a function, signal or element (not shared with the interpreter yet)",
                &e.span,
            ));
        }
        let mut values: Vec<Vec<Value>> = Vec::with_capacity(args.len());
        let mark = self.pending.len();
        for arg in args {
            leaves(&arg.ty, &self.file, &arg.span)?;
            match self.expr(arg)? {
                Out::Value(words) => {
                    self.hold(&arg.ty, &words);
                    values.push(words);
                }
                // A unit argument has no words.
                Out::Unit => values.push(Vec::new()),
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        self.pending.truncate(mark);
        let arg_tys: Vec<Ty> = args.iter().map(|a| a.ty.to_ty()).collect();
        let arg_infos: Vec<&'static TypeInfo> = arg_tys.iter().map(kachel_rt::type_info).collect();
        let ret = leaves(&e.ty, &self.file, &e.span)?;
        let globals = self.unit.interp_globals(&self.file, &e.span)?;

        // The argument words, in a stack slot of the calling function, then the result slot.
        let words: usize = values.iter().map(Vec::len).sum();
        let args_slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            (8 * words.max(1)) as u32,
            3,
        ));
        let ptr = self.unit.ptr;
        let mut next = 0;
        for value_words in &values {
            for value in value_words {
                let word = self.as_word(*value);
                self.b.ins().stack_store(ptr, word, args_slot, 8 * next);
                next += 1;
            }
        }
        let args_addr = self.b.ins().stack_addr(ptr, args_slot, 0);
        let (out_slot, out_addr) = self.out_words(ret.len());

        self.unit.interp = true;
        let site = self.unit.tables.interps.len() as u32;
        self.unit.tables.interps.push(runtime::InterpSite {
            program: Arc::clone(self.unit.mono.program.as_ref().expect("a program with a dynamic function is kept")),
            function,
            subst: subst.clone(),
            args: arg_infos,
            globals,
        });
        self.enter_depth(&e.span);
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let id = self.unit.helper("kachel_jit_interp_call", &[ptr, types::I32, ptr, ptr], Some(types::I32));
        let interp = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(interp, &[self.ctx, site_id, args_addr, out_addr]);
        let flag = self.b.inst_results(inst)[0];
        self.leave_depth();
        for (value_words, ty) in values.iter().zip(&arg_tys) {
            self.release_values(ty, value_words);
        }
        let mut results = Vec::with_capacity(ret.len());
        for (i, leaf) in ret.iter().enumerate() {
            let raw = self.b.ins().stack_load(ptr, types::I64, out_slot, (8 * i) as i32);
            results.push(from_word(&mut self.b, raw, leaf.t));
        }
        if tail {
            // A tail call replaces the frame of its caller (SPEC 7), so the caller adds no frame to a panic.
            self.propagate_panic(flag);
            return Ok(out_of(&e.ty, results));
        }
        // The panic flag is set when the interpreter panicked: the call's frame is added, and the function returns.
        self.after_call(e, false, &results)
    }

    /// `kachel_jit_service` runs the shared operation of `kachel_ir::services` on the session's state, with the arguments
    /// as borrowed words: they are released after the call, and a panic it raises is pending, so the function returns with
    /// it (as a failed signal does, `propagate_panic`). Only a session runs services (E0017 otherwise).
    fn service_call(&mut self, e: &Expr, native: Native, args: &[Expr]) -> Result<Out, JitError> {
        if !self.unit.session {
            return Err(self.unsupported(OUTSIDE_A_SESSION, &e.span));
        }
        let Some(func) = self.func else {
            return Err(self.unsupported("a service of the standard library in a built-in wrapper", &e.span));
        };
        let mut values: Vec<Vec<Value>> = Vec::with_capacity(args.len());
        let mark = self.pending.len();
        for arg in args {
            leaves(&arg.ty, &self.file, &arg.span)?;
            match self.expr(arg)? {
                Out::Value(words) => {
                    self.hold(&arg.ty, &words);
                    values.push(words);
                }
                // A unit argument has no words.
                Out::Unit => values.push(Vec::new()),
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        self.pending.truncate(mark);
        let arg_tys: Vec<Ty> = args.iter().map(|a| a.ty.to_ty()).collect();
        let arg_infos: Vec<&'static TypeInfo> = arg_tys.iter().map(kachel_rt::type_info).collect();
        let ret = leaves(&e.ty, &self.file, &e.span)?;

        // The argument words, in a stack slot of the calling function, then the result slot.
        let words: usize = values.iter().map(Vec::len).sum();
        let args_slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            (8 * words.max(1)) as u32,
            3,
        ));
        let ptr = self.unit.ptr;
        let mut next = 0;
        for value_words in &values {
            for value in value_words {
                let word = self.as_word(*value);
                self.b.ins().stack_store(ptr, word, args_slot, 8 * next);
                next += 1;
            }
        }
        let args_addr = self.b.ins().stack_addr(ptr, args_slot, 0);
        let (out_slot, out_addr) = self.out_words(ret.len());

        let reader = self.reader_site(&e.span);
        let site = self.unit.tables.services.len() as u32;
        self.unit.tables.services.push(runtime::ServiceSite {
            op: native,
            func,
            args: arg_infos,
            span: e.span,
            reader,
        });
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let id = self.unit.helper("kachel_jit_service", &[ptr, types::I32, ptr, ptr], Some(types::I32));
        let service = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(service, &[self.ctx, site_id, args_addr, out_addr]);
        let flag = self.b.inst_results(inst)[0];
        for (value_words, ty) in values.iter().zip(&arg_tys) {
            self.release_values(ty, value_words);
        }
        self.propagate_panic(flag);

        let mut out = Vec::with_capacity(ret.len());
        for (i, leaf) in ret.iter().enumerate() {
            let raw = self.b.ins().stack_load(ptr, types::I64, out_slot, (8 * i) as i32);
            out.push(from_word(&mut self.b, raw, leaf.t));
        }
        Ok(out_of(&e.ty, out))
    }

    /// A signal site with no value, for the panics of a service call: the frame of the function that calls it (see
    /// `runtime::ServiceSite::reader`). Returns its index.
    fn reader_site(&mut self, span: &Span) -> u32 {
        let site = self.unit.tables.signals.len() as u32;
        self.unit.tables.signals.push(SignalSite {
            function: self.name.clone(),
            file: self.file.clone(),
            span: *span,
            info: None,
            declared: None,
            name: String::new(),
        });
        site
    }

    /// Calls the native `native` with the argument values of `args`, following the native calling convention (ADR 0036):
    /// `sig_params` and `sig_ret` are the signature of the native, whose variables the call's types solve.
    fn native_call(
        &mut self,
        e: &Expr,
        native: NativeFn,
        sig_params: &[Ty],
        sig_ret: &Ty,
        args: &[Expr],
        tys: Option<&[Ty]>,
    ) -> Result<Out, JitError> {
        let mut values: Vec<Vec<Value>> = Vec::with_capacity(args.len());
        let mut arg_tys = Vec::with_capacity(args.len());
        let mut release = Vec::with_capacity(args.len());
        let mark = self.pending.len();
        for arg in args {
            leaves(&arg.ty, &self.file, &arg.span)?;
            arg_tys.push(arg.ty.to_ty());
            // A native borrows its arguments: a borrowed local is not retained, and an owned one is released after the call.
            match self.borrowed(arg)? {
                Some((words, owned)) => {
                    if owned {
                        self.hold(&arg.ty, &words);
                    }
                    release.push(owned);
                    values.push(words);
                }
                None => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        self.pending.truncate(mark);
        // A mono program gives the type arguments of its natives (ADR 0047); a call made without monomorphization has none,
        // and its concrete types are the signature.
        let type_args = match tys {
            Some(tys) if !tys.is_empty() => tys.iter().map(kachel_rt::type_info).collect(),
            _ => native_type_args(sig_params, sig_ret, &arg_tys, &e.ty),
        };
        self.native_values(&e.span, &e.ty, native, type_args, &values, &arg_tys, &release)
    }

    /// The call of a native with argument values (`native_call` after the arguments are evaluated). The result is owned
    /// by the caller; the arguments are borrowed by the native, so the counted words of the owned ones are released after
    /// the call, on the panic path too. The native's panic becomes the pending panic at `span` (`kachel_jit_native_panic`),
    /// as the interpreter reports it (`Machine::fail`). `ret_ty` is the type of the call; `args` holds the words of each
    /// argument, of the type in `arg_tys`. `release` says which arguments the caller owns (and so the call releases);
    /// a borrowed argument is left to its slot.
    #[allow(clippy::too_many_arguments)]
    fn native_values(
        &mut self,
        span: &Span,
        ret_ty: &Ty,
        native: NativeFn,
        type_args: Vec<&'static TypeInfo>,
        args: &[Vec<Value>],
        arg_tys: &[Ty],
        release: &[bool],
    ) -> Result<Out, JitError> {
        let ret = leaves(ret_ty, &self.file, span)?;
        let type_args = type_args.into_boxed_slice();
        let type_args_ptr = type_args.as_ptr() as i64;
        self.unit.tables.type_args.push(type_args);

        // The argument words, then the result, in stack slots of the calling function.
        let words: usize = args.iter().map(Vec::len).sum();
        let args_slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            (8 * words.max(1)) as u32,
            3,
        ));
        let ptr = self.unit.ptr;
        let mut next = 0;
        for values in args {
            for value in values {
                let word = self.as_word(*value);
                self.b.ins().stack_store(ptr, word, args_slot, 8 * next);
                next += 1;
            }
        }
        let ret_slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            (8 * ret.len().max(1)) as u32,
            3,
        ));

        let mut signature = self.unit.module.make_signature();
        for _ in 0..4 {
            signature.params.push(AbiParam::new(ptr));
        }
        signature.returns.push(AbiParam::new(types::I32));
        let sig_ref = self.b.import_signature(signature);
        let function = self.b.ins().iconst(ptr, native as usize as i64);
        let tys = self.b.ins().iconst(ptr, type_args_ptr);
        let args_addr = self.b.ins().stack_addr(ptr, args_slot, 0);
        let ret_addr = self.b.ins().stack_addr(ptr, ret_slot, 0);
        let inst = self.b.ins().call_indirect(sig_ref, function, &[self.ctx, tys, args_addr, ret_addr]);
        let code = self.b.inst_results(inst)[0];
        for ((values, ty), owned) in args.iter().zip(arg_tys).zip(release) {
            if *owned {
                self.release_values(ty, values);
            }
        }
        let failed = self.b.ins().icmp_imm_s(IntCC::NotEqual, code, 0);
        self.native_panic_if(failed, span);

        if matches!(unaliased(ret_ty), Ty::Unit) {
            return Ok(Out::Unit);
        }
        let mut values = Vec::with_capacity(ret.len());
        for (i, leaf) in ret.iter().enumerate() {
            let raw = self.b.ins().stack_load(ptr, types::I64, ret_slot, (8 * i) as i32);
            values.push(from_word(&mut self.b, raw, leaf.t));
        }
        Ok(Out::Value(values))
    }

    /// A string literal: its object is made now and owned by the tables; the value is a new reference to it.
    fn literal(&mut self, text: &str) -> Value {
        let object = kachel_rt::str_new(text);
        self.unit.tables.literals.push(object);
        let value = self.b.ins().iconst(types::I64, object as i64);
        self.retain(value);
        value
    }

    /// Adds a reference to the object `value` (a new owned value of the same object).
    fn retain(&mut self, value: Value) {
        let retain = self.unit.helper("kachel_jit_retain", &[types::I64], None);
        let retain = self.unit.module.declare_func_in_func(retain, self.b.func);
        self.b.ins().call(retain, &[value]);
    }

    /// A string expression: a literal, or the concatenation of its parts, each shown as `show` gives it (ADR 0036). The
    /// parts are evaluated in order; the result is owned by the caller.
    fn string(&mut self, parts: &[StrPart]) -> Result<Out, JitError> {
        if parts.iter().all(|p| matches!(p, StrPart::Text(_))) {
            let text: String = parts
                .iter()
                .map(|p| match p {
                    StrPart::Text(t) => t.to_string(),
                    StrPart::Expr(_) => unreachable!("all parts are text"),
                })
                .collect();
            return Ok(Out::Value(vec![self.literal(&text)]));
        }
        let mark = self.pending.len();
        let mut accumulated: Option<Value> = None;
        for part in parts {
            if let Some(left) = accumulated {
                self.pending.push(Pending::Counted(left));
            }
            let piece = match part {
                StrPart::Text(text) => self.literal(text),
                StrPart::Expr(x) if matches!(unaliased(&x.ty), Ty::Unit) => {
                    // A unit value has no machine value: the expression runs, and it shows as `()` (as the interpreter).
                    if let Out::Diverged = self.expr(x)? {
                        self.pending.truncate(mark);
                        return Ok(Out::Diverged);
                    }
                    self.literal("()")
                }
                StrPart::Expr(x) => {
                    let Some(values) = self.values(x)? else {
                        self.pending.truncate(mark);
                        return Ok(Out::Diverged);
                    };
                    self.show(x, values)?
                }
            };
            self.pending.truncate(mark);
            accumulated = Some(match accumulated {
                None => piece,
                Some(left) => self.concat_values(left, piece),
            });
        }
        Ok(Out::Value(vec![match accumulated {
            Some(value) => value,
            None => self.literal(""),
        }]))
    }

    /// `show` of the words `values` of the type of `x`: a new string, and the words are released.
    fn show(&mut self, x: &Expr, values: Vec<Value>) -> Result<Value, JitError> {
        let (params, ret) = builtin_signature(Builtin::Show).expect("show has a signature");
        let native = kachel_rt::natives::builtin_fn(Builtin::Show).expect("show is a native");
        let arg_tys = [x.ty.to_ty()];
        let type_args = native_type_args(&params, &ret, &arg_tys, &Ty::Str);
        match self.native_values(&x.span, &Ty::Str, native, type_args, &[values], &arg_tys, &[true])? {
            Out::Value(v) => Ok(v[0]),
            Out::Unit | Out::Diverged => unreachable!("show returns a string"),
        }
    }

    /// The concatenation of two owned strings: a new string; both are released.
    fn concat_values(&mut self, left: Value, right: Value) -> Value {
        let id = self.unit.helper("kachel_jit_concat", &[types::I64, types::I64], Some(types::I64));
        let concat = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(concat, &[left, right]);
        let joined = self.b.inst_results(inst)[0];
        self.release_string(left);
        self.release_string(right);
        joined
    }

    /// `l .. r` on two strings (both owned).
    fn concat(&mut self, lhs: &Expr, rhs: &Expr) -> Result<Out, JitError> {
        let mark = self.pending.len();
        let Some(l) = self.value(lhs)? else {
            return Ok(Out::Diverged);
        };
        self.hold(&lhs.ty, &[l]);
        let Some(r) = self.value(rhs)? else {
            self.pending.truncate(mark);
            return Ok(Out::Diverged);
        };
        self.pending.truncate(mark);
        Ok(Out::Value(vec![self.concat_values(l, r)]))
    }

    /// A comparison of two strings: `==` and `!=` by `value_ops::eq`, the others by the order of `value_ops::order` (bytes
    /// of the text, SPEC 6.5), as the interpreter compares them. The operands are borrowed: the caller releases them.
    fn string_comparison(&mut self, op: BinOp, l: Value, r: Value) -> Value {
        let info = self.info_of(&Ty::Str);
        let result = match op {
            BinOp::Eq | BinOp::Ne => {
                let id =
                    self.unit.helper("kachel_jit_equal", &[self.unit.ptr, types::I64, types::I64], Some(types::I8));
                let equal = self.unit.module.declare_func_in_func(id, self.b.func);
                let inst = self.b.ins().call(equal, &[info, l, r]);
                let same = self.b.inst_results(inst)[0];
                if op == BinOp::Eq {
                    same
                } else {
                    self.b.ins().bxor_imm_u(same, 1)
                }
            }
            _ => {
                let id =
                    self.unit.helper("kachel_jit_order", &[self.unit.ptr, types::I64, types::I64], Some(types::I8));
                let order = self.unit.module.declare_func_in_func(id, self.b.func);
                let inst = self.b.ins().call(order, &[info, l, r]);
                let o = self.b.inst_results(inst)[0];
                match op {
                    BinOp::Lt => self.b.ins().icmp_imm_s(IntCC::Equal, o, -1),
                    BinOp::Le => self.b.ins().icmp_imm_s(IntCC::NotEqual, o, 1),
                    BinOp::Gt => self.b.ins().icmp_imm_s(IntCC::Equal, o, 1),
                    _ => self.b.ins().icmp_imm_s(IntCC::NotEqual, o, -1),
                }
            }
        };
        result
    }

    /// A tuple expression: its items are evaluated in order (each held while the next is evaluated), then the aggregate
    /// of `ty` is built from them (`aggregate`).
    fn tuple(&mut self, e: &Expr, items: &[Expr]) -> Result<Out, JitError> {
        let mark = self.pending.len();
        let mut parts = Vec::with_capacity(items.len());
        for item in items {
            match self.expr(item)? {
                Out::Value(words) => {
                    self.hold(&item.ty, &words);
                    parts.push(words);
                }
                Out::Unit => parts.push(Vec::new()),
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        self.pending.truncate(mark);
        let token = self.take_token(e);
        let words = self.aggregate_at(&e.span, &e.ty, parts, token)?;
        Ok(Out::Value(words))
    }

    /// A variant of enum `index` (an index into `MonoProgram::enums`), with its payload in order. A fieldless enum is its
    /// tag; otherwise the payload's words move into a new variant object (ADR 0036, "Heap objects").
    fn variant(&mut self, e: &Expr, index: usize, tag: usize, args: &[Expr]) -> Result<Out, JitError> {
        if !self.unit.mono.enums[index].variants.iter().any(|(_, payload)| !payload.is_empty()) {
            return Ok(Out::Value(vec![self.b.ins().iconst(types::I64, tag as i64)]));
        }
        let Ty::Enum { args: ty_args, .. } = unaliased(&e.ty) else { unreachable!("sema types a variant as its enum") };
        let payload = self.variant_payload(index, ty_args, tag);
        let mark = self.pending.len();
        let mut parts = Vec::with_capacity(args.len());
        for arg in args {
            match self.expr(arg)? {
                Out::Value(words) => {
                    self.hold(&arg.ty, &words);
                    parts.push(words);
                }
                Out::Unit => parts.push(Vec::new()),
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        self.pending.truncate(mark);
        let mut site_parts: Vec<Part> = Vec::with_capacity(payload.len());
        for ty in &payload {
            let flags = leaves(ty, &self.file, &e.span)?.iter().map(|l| l.counted).collect();
            site_parts.push((ty.clone(), flags));
        }
        let flat: Vec<Value> = parts.into_iter().flatten().collect();
        let token = self.take_token(e);
        let site = self.unit.tables.variants.len() as u32;
        self.unit.tables.variants.push((tag as u64, site_parts));
        let words = self.words_slot(&flat);
        let ptr = self.unit.ptr;
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let inst = match token {
            None => {
                let id = self.unit.helper("kachel_jit_variant_new", &[ptr, types::I32, ptr], Some(types::I64));
                let make = self.unit.module.declare_func_in_func(id, self.b.func);
                self.b.ins().call(make, &[self.ctx, site_id, words])
            }
            // The object is built in the reuse token of the arm (ADR 0054, 67-D point 3).
            Some(token) => {
                let id = self.unit.helper(
                    "kachel_jit_variant_new_at",
                    &[ptr, types::I32, ptr, types::I64],
                    Some(types::I64),
                );
                let make = self.unit.module.declare_func_in_func(id, self.b.func);
                self.b.ins().call(make, &[self.ctx, site_id, words, token])
            }
        };
        Ok(Out::Value(vec![self.b.inst_results(inst)[0]]))
    }

    /// The payload types of variant `tag` of enum `index` at the type arguments `args` (concrete): the enum's payload types
    /// with its parameters replaced (the instance's substitution, ADR 0044).
    fn variant_payload(&self, index: usize, args: &[Ty], tag: usize) -> Vec<Ty> {
        let def = &self.unit.mono.enums[index];
        let s: subst::Subst = def.params.iter().copied().zip(args.iter().cloned()).collect();
        def.variants[tag].1.iter().map(|t| subst::close(t, &s)).collect()
    }

    /// The index in `MonoProgram::enums` of the enum with global id `id` (a `Ty::Enum` names its enum by the id).
    fn enum_index(&self, id: usize) -> usize {
        self.unit.mono.enums.iter().position(|d| d.id == id).expect("sema checks that an enum type is declared")
    }

    /// Whether enum `index` has a variant with a payload: then its value is a pointer to a variant object, else its tag.
    fn has_payload(&self, index: usize) -> bool {
        self.unit.mono.enums[index].variants.iter().any(|(_, payload)| !payload.is_empty())
    }

    /// The tag of a value of enum `index` with words `values`: the object's tag word, or the value itself (fieldless).
    fn tag_of(&mut self, index: usize, values: &[Value]) -> Value {
        if self.has_payload(index) {
            self.b.ins().load(types::I64, MemFlagsData::trusted(), values[0], (8 * VARIANT_TAG) as i32)
        } else {
            values[0]
        }
    }

    /// The words of a payload part of type `ty` at word `offset` of the variant object `object` (read after the tag
    /// test, since another variant's payload may be shorter). The words are borrowed.
    fn payload_words(&mut self, object: Value, offset: usize, ty: &Ty) -> Result<Vec<Value>, JitError> {
        let leaves = leaves(ty, &self.file, &self.span)?;
        let mut values = Vec::with_capacity(leaves.len());
        for (i, leaf) in leaves.iter().enumerate() {
            let at = i32::try_from(8 * (VARIANT_BODY + offset + i))
                .expect("a variant has fewer words than fit an i32 offset");
            let raw = self.b.ins().load(types::I64, MemFlagsData::trusted(), object, at);
            values.push(from_word(&mut self.b, raw, leaf.t));
        }
        Ok(values)
    }

    /// `match`: the arms are tested in source order, each as a chain of tests that falls through to the next arm (ADR
    /// 0046). The scrutinee is held while the arms run; a binding retains what it binds, and the scrutinee is released when
    /// the chosen arm's value is ready. Sema checks that a match is exhaustive, so no arm falling through is a bug: it
    /// traps.
    fn match_(&mut self, e: &Expr, scrutinee: &Expr, arms: &[Arm]) -> Result<Out, JitError> {
        let Some((values, release)) = self.borrowed(scrutinee)? else {
            return Ok(Out::Diverged);
        };
        let result = leaves(&e.ty, &self.file, &e.span)?;
        let merge = self.b.create_block();
        for leaf in &result {
            self.b.append_block_param(merge, leaf.t);
        }
        let mut reached = false;
        for arm in arms {
            let next = self.b.create_block();
            let arm_mark = self.pending.len();
            // A reuse arm (ADR 0054, 67-D point 3) takes the scrutinee's object over, and no other arm releases it.
            let ctor = self.plan.reuse_of(arm);
            // The scrutinee is held while the arm runs: a guard or a body that leaves the function releases it.
            if release {
                self.hold(&scrutinee.ty, &values);
            }
            self.pattern(&arm.pat, &scrutinee.ty, &values, next)?;
            if let Some(guard) = &arm.guard {
                match self.value(guard)? {
                    Some(passed) => {
                        let body = self.b.create_block();
                        self.b.ins().brif(passed, body, &[], next, &[]);
                        self.b.switch_to_block(body);
                    }
                    // The guard left the function: the arm's body is not reached.
                    None => {
                        self.pending.truncate(arm_mark);
                        self.b.switch_to_block(next);
                        continue;
                    }
                }
            }
            // The bindings hold what they bind, so the scrutinee's fields are released by `drop_reuse`, and its memory is the
            // token that the constructor of the arm builds in (ADR 0054, 67-D point 3).
            let reuse = match ctor {
                Some(ctor) if release => {
                    self.pending.truncate(arm_mark);
                    let token = self.drop_reuse(values[0]);
                    self.pending.push(Pending::Token(token));
                    self.tokens.insert(ctor, token);
                    true
                }
                _ => false,
            };
            let outcome = self.expr(&arm.body)?;
            // A token that the constructor did not take is freed here, when the arm's value is reached without it.
            let leftover = ctor.and_then(|ctor| self.tokens.remove(&ctor));
            let words = match outcome {
                Out::Value(words) => Some(words),
                Out::Unit => Some(Vec::new()),
                Out::Diverged => None,
            };
            if let Some(words) = words {
                if let Some(token) = leftover {
                    self.free_token(token);
                }
                if release && !reuse {
                    self.release_values(&scrutinee.ty, &values);
                }
                let args: Vec<BlockArg> = words.iter().map(|v| BlockArg::Value(*v)).collect();
                self.b.ins().jump(merge, &args);
                reached = true;
            }
            self.pending.truncate(arm_mark);
            self.b.switch_to_block(next);
        }
        // The last arm's failure: no arm matched (sema checks exhaustiveness, so this is not reached).
        self.b.ins().trap(TrapCode::unwrap_user(1));
        self.b.switch_to_block(merge);
        if !reached {
            // Every arm left the function: the merge block has no predecessor, so it gets a trap.
            self.b.ins().trap(TrapCode::unwrap_user(1));
            return Ok(Out::Diverged);
        }
        let values = self.b.block_params(merge).to_vec();
        Ok(out_of(&e.ty, values))
    }

    /// The test of `pat` against the words `values` of a value of type `ty`: control continues in the current block when
    /// the pattern matches, binding what it names, and goes to `fail` otherwise (ADR 0046).
    fn pattern(&mut self, pat: &MatchPat, ty: &Ty, values: &[Value], fail: Block) -> Result<(), JitError> {
        match pat {
            MatchPat::Wild => {}
            MatchPat::Bind(slot) => {
                self.retain_values(ty, values);
                self.store_slot(*slot, ty, values)?;
            }
            MatchPat::Lit(lit) => {
                let same = self.literal_test(lit, values);
                self.test(same, fail);
            }
            MatchPat::Tuple(pats) => {
                let items = self.fields_of(ty, values)?;
                for ((p, item_ty), item) in pats.iter().zip(item_types(ty)).zip(&items) {
                    self.pattern(p, &item_ty, item, fail)?;
                }
            }
            MatchPat::Record(fields) => {
                let items = self.fields_of(ty, values)?;
                let types = item_types(ty);
                for (label, p) in fields {
                    let index = field_index(ty, label);
                    self.pattern(p, &types[index], &items[index], fail)?;
                }
            }
            MatchPat::Variant { enum_id, tag, args } => {
                let tag_word = self.tag_of(*enum_id, values);
                let same = self.b.ins().icmp_imm_s(IntCC::Equal, tag_word, *tag as i64);
                self.test(same, fail);
                let Ty::Enum { args: ty_args, .. } = unaliased(ty) else {
                    unreachable!("sema checks that a variant pattern matches an enum")
                };
                let payload = self.variant_payload(*enum_id, ty_args, *tag);
                let mut offset = 0;
                for (p, part) in args.iter().zip(&payload) {
                    let words = if self.has_payload(*enum_id) {
                        self.payload_words(values[0], offset, part)?
                    } else {
                        Vec::new()
                    };
                    offset += leaves(part, &self.file, &self.span)?.len();
                    self.pattern(p, part, &words, fail)?;
                }
            }
        }
        Ok(())
    }

    /// Continues in a new block when `cond` holds, and branches to `fail` otherwise.
    fn test(&mut self, cond: Value, fail: Block) {
        let pass = self.b.create_block();
        self.b.ins().brif(cond, pass, &[], fail, &[]);
        self.b.switch_to_block(pass);
    }

    /// Whether the words `values` (of a value of the literal's type) are the literal: an int or a bool by its word, a string
    /// by `value_ops::eq` (`kachel_jit_equal`), borrowed on both sides.
    fn literal_test(&mut self, lit: &Literal, values: &[Value]) -> Value {
        match lit {
            Literal::Int(n) => self.b.ins().icmp_imm_s(IntCC::Equal, values[0], *n),
            Literal::Bool(b) => self.b.ins().icmp_imm_s(IntCC::Equal, values[0], i64::from(*b)),
            Literal::Str(text) => {
                let object = kachel_rt::str_new(text);
                self.unit.tables.literals.push(object);
                let literal = self.b.ins().iconst(types::I64, object as i64);
                let info = self.info_of(&Ty::Str);
                let id =
                    self.unit.helper("kachel_jit_equal", &[self.unit.ptr, types::I64, types::I64], Some(types::I8));
                let equal = self.unit.module.declare_func_in_func(id, self.b.func);
                let inst = self.b.ins().call(equal, &[info, values[0], literal]);
                self.b.inst_results(inst)[0]
            }
        }
    }

    /// `try operand` (SPEC 7): the payload of the variant `ok_tag`, or the operand itself returned from the function (`None`
    /// or `Err`, which has the function's return type with the same words).
    fn try_(&mut self, e: &Expr, operand: &Expr, ok_tag: usize) -> Result<Out, JitError> {
        let Some(values) = self.values(operand)? else {
            return Ok(Out::Diverged);
        };
        let Ty::Enum { id, args, .. } = unaliased(&operand.ty) else {
            unreachable!("sema checks that `try` takes an enum")
        };
        let index = self.enum_index(*id);
        let tag = self.tag_of(index, &values);
        let ok = self.b.ins().icmp_imm_s(IntCC::Equal, tag, ok_tag as i64);
        let carried = self.b.create_block();
        let returned = self.b.create_block();
        self.b.ins().brif(ok, carried, &[], returned, &[]);

        self.b.switch_to_block(returned);
        self.release_pending();
        self.jump_exit(&values);

        self.b.switch_to_block(carried);
        let payload = self.variant_payload(index, args, ok_tag);
        let part = payload.first().cloned().unwrap_or(Ty::Unit);
        let words = if self.has_payload(index) { self.payload_words(values[0], 0, &part)? } else { Vec::new() };
        self.retain_values(&part, &words);
        self.release_values(&operand.ty, &values);
        Ok(out_of(&e.ty, words))
    }

    /// A record literal: its fields are evaluated in source order, and the aggregate takes them in label order.
    fn record(&mut self, e: &Expr, fields: &[(Arc<str>, Expr)]) -> Result<Out, JitError> {
        let mark = self.pending.len();
        let mut given: Vec<(String, Vec<Value>)> = Vec::with_capacity(fields.len());
        for (label, item) in fields {
            match self.expr(item)? {
                Out::Value(words) => {
                    self.hold(&item.ty, &words);
                    given.push((label.to_string(), words));
                }
                Out::Unit => given.push((label.to_string(), Vec::new())),
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        self.pending.truncate(mark);
        let Ty::Record(sorted, _) = unaliased(&e.ty) else {
            unreachable!("sema types a record literal as a record");
        };
        let mut parts = Vec::with_capacity(sorted.len());
        for (name, _) in sorted {
            let at = given
                .iter()
                .position(|(label, _)| label == name)
                .expect("sema checks that a record literal has every field of its type");
            parts.push(std::mem::take(&mut given[at].1));
        }
        let token = self.take_token(e);
        let words = self.aggregate_at(&e.span, &e.ty, parts, token)?;
        Ok(Out::Value(words))
    }

    /// `{base with fields}`: a copy of `base` with the given fields replaced. The base is evaluated first, then the new
    /// fields in source order. The unchanged fields are retained for the copy, and the base is released.
    fn update(&mut self, e: &Expr, base: &Expr, fields: &[(Arc<str>, Expr)]) -> Result<Out, JitError> {
        let mark = self.pending.len();
        // A local base that no field assigns is read after the fields (ADR 0054, point 4): its read is then the last use,
        // so it can move. Otherwise the base is read first.
        let base_first = !rc::fields_first(base, fields);
        let mut base_words = None;
        if base_first {
            let Some(words) = self.values(base)? else {
                return Ok(Out::Diverged);
            };
            self.hold(&base.ty, &words);
            base_words = Some(words);
        }
        let mut updated: Vec<(usize, Vec<Value>)> = Vec::with_capacity(fields.len());
        for (label, item) in fields {
            let index = field_index(&base.ty, label);
            match self.expr(item)? {
                Out::Value(words) => {
                    self.hold(&item.ty, &words);
                    updated.push((index, words));
                }
                Out::Unit => updated.push((index, Vec::new())),
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        let base_words = match base_words {
            Some(words) => words,
            None => match self.values(base)? {
                Some(words) => words,
                None => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            },
        };
        self.pending.truncate(mark);
        let old = self.fields_of(&base.ty, &base_words)?;
        // A boxed base that the expression owns (a move of a local, or a temporary) is updated in place when no other
        // reference to it exists (ADR 0054, point 5). A base that is still held elsewhere is copied, as is an unboxed one.
        let owned_base = match base.kind {
            ExprKind::Local(_) => self.plan.read(base) == Read::Move,
            _ => true,
        };
        if !owned_base || !is_boxed(&base.ty, &self.file, &self.span)? {
            let words = self.copy_record(&e.span, &e.ty, &base.ty, &base_words, &old, updated)?;
            return Ok(Out::Value(words));
        }
        let object = base_words[0];
        // Unique when the variable's reference is the only one (`kachel_rt::is_unique`, read inline; ADR 0054, 73-A point 2).
        let rc = self.b.ins().load(types::I32, MemFlagsData::trusted(), object, REF_COUNT_OFFSET as i32);
        let one = self.b.ins().iconst(types::I32, 1);
        let unique = self.b.ins().icmp(IntCC::Equal, rc, one);
        let in_place = self.b.create_block();
        let copy = self.b.create_block();
        let merge = self.b.create_block();
        self.b.append_block_param(merge, types::I64);
        self.b.ins().brif(unique, in_place, &[], copy, &[]);

        // In place: the replaced fields' words are released, and the new ones are stored into the object, which is kept.
        self.b.switch_to_block(in_place);
        self.b.seal_block(in_place);
        let mut starts = Vec::with_capacity(old.len());
        let mut at = 0;
        for item in item_types(&base.ty) {
            starts.push(at);
            at += leaves(&item, &self.file, &self.span)?.len();
        }
        let item_tys = item_types(&base.ty);
        for (index, words) in &updated {
            self.release_values(&item_tys[*index], &old[*index]);
            // The field's words are stored at their body offsets (`kachel_rt::boxed_set`, inline).
            for (k, word) in words.iter().enumerate() {
                let raw = self.as_word(*word);
                let offset = 8 * (BOXED_BODY + starts[*index] + k) as i32;
                self.b.ins().store(MemFlagsData::trusted(), raw, object, offset);
            }
        }
        self.b.ins().jump(merge, &[BlockArg::Value(object)]);

        // Copied: the unchanged fields are retained for the copy, and the base is released.
        // The copy is the helper path of a shared record, which is cold (73-B, point 2).
        self.b.set_cold_block(copy);
        self.b.switch_to_block(copy);
        self.b.seal_block(copy);
        let words = self.copy_record(&e.span, &e.ty, &base.ty, &base_words, &old, updated)?;
        self.b.ins().jump(merge, &[BlockArg::Value(words[0])]);

        self.b.switch_to_block(merge);
        self.b.seal_block(merge);
        Ok(Out::Value(vec![self.b.block_params(merge)[0]]))
    }

    /// The copy of a record `base_words` (of type `base_ty`, with the words `old` of its items) with the fields `updated`
    /// replaced: the unchanged items are retained for the copy, the base is released, and the new record's words are
    /// returned (ADR 0054: the copy path of `update`).
    fn copy_record(
        &mut self,
        span: &Span,
        ty: &Ty,
        base_ty: &Ty,
        base_words: &[Value],
        old: &[Vec<Value>],
        mut updated: Vec<(usize, Vec<Value>)>,
    ) -> Result<Vec<Value>, JitError> {
        let mut parts = Vec::with_capacity(old.len());
        for (index, item) in item_types(base_ty).iter().enumerate() {
            match updated.iter().position(|(at, _)| *at == index) {
                Some(at) => parts.push(std::mem::take(&mut updated[at].1)),
                None => {
                    let kept = old[index].clone();
                    self.retain_values(item, &kept);
                    parts.push(kept);
                }
            }
        }
        self.release_values(base_ty, base_words);
        self.aggregate(span, ty, parts)
    }

    /// The field or item `index` of `base`: its words are retained (a new reference), and the base is released.
    fn project(&mut self, e: &Expr, base: &Expr, index: usize) -> Result<Out, JitError> {
        let Some((base_words, release)) = self.borrowed(base)? else {
            return Ok(Out::Diverged);
        };
        let field = self.fields_of(&base.ty, &base_words)?.swap_remove(index);
        let item = item_types(&base.ty).swap_remove(index);
        self.retain_values(&item, &field);
        if release {
            self.release_values(&base.ty, &base_words);
        }
        Ok(out_of(&e.ty, field))
    }

    /// The words of each item of a tuple or record value `words` (its words in layout order, or the one pointer of a
    /// boxed object, whose items are loaded). The words are borrowed: nothing is retained or released here.
    fn fields_of(&mut self, ty: &Ty, words: &[Value]) -> Result<Vec<Vec<Value>>, JitError> {
        let boxed = is_boxed(ty, &self.file, &self.span)?;
        let mut out = Vec::new();
        let mut offset = 0;
        for item in item_types(ty) {
            let leaves = leaves(&item, &self.file, &self.span)?;
            let mut values = Vec::with_capacity(leaves.len());
            for (i, leaf) in leaves.iter().enumerate() {
                if boxed {
                    let at = i32::try_from(8 * (BOXED_BODY + offset + i))
                        .expect("a boxed value has fewer words than fit an i32 offset");
                    let raw = self.b.ins().load(types::I64, MemFlagsData::trusted(), words[0], at);
                    values.push(from_word(&mut self.b, raw, leaf.t));
                } else {
                    values.push(words[offset + i]);
                }
            }
            offset += leaves.len();
            out.push(values);
        }
        Ok(out)
    }

    /// The aggregate of type `ty` from its items' words `parts` (in layout order). Unboxed, its words are the items'
    /// words in order. Boxed, the words go into a new boxed object (ADR 0036, "Heap objects"), which the value owns; the
    /// counted words of the items are moved into it, not retained again.
    fn aggregate(&mut self, span: &Span, ty: &Ty, parts: Vec<Vec<Value>>) -> Result<Vec<Value>, JitError> {
        self.aggregate_at(span, ty, parts, None)
    }

    /// `aggregate` of a tuple or record literal `e`, built in the reuse token `token` when there is one (ADR 0054, 67-D
    /// point 3). A token is only given for a boxed value (the reuse shape checks it), so an inline value frees it.
    fn aggregate_at(
        &mut self,
        span: &Span,
        ty: &Ty,
        parts: Vec<Vec<Value>>,
        token: Option<Value>,
    ) -> Result<Vec<Value>, JitError> {
        let flat: Vec<Value> = parts.into_iter().flatten().collect();
        if !is_boxed(ty, &self.file, span)? {
            if let Some(token) = token {
                self.free_token(token);
            }
            return Ok(flat);
        }
        let mut site_parts: Vec<Part> = Vec::new();
        for item in item_types(ty) {
            let flags = leaves(&item, &self.file, span)?.iter().map(|l| l.counted).collect();
            site_parts.push((item, flags));
        }
        let site = self.unit.tables.boxes.len() as u32;
        self.unit.tables.boxes.push(site_parts);
        let words = self.words_slot(&flat);
        let ptr = self.unit.ptr;
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let inst = match token {
            None => {
                let id = self.unit.helper("kachel_jit_boxed_new", &[ptr, types::I32, ptr], Some(types::I64));
                let make = self.unit.module.declare_func_in_func(id, self.b.func);
                self.b.ins().call(make, &[self.ctx, site_id, words])
            }
            Some(token) => {
                let id =
                    self.unit.helper("kachel_jit_boxed_new_at", &[ptr, types::I32, ptr, types::I64], Some(types::I64));
                let make = self.unit.module.declare_func_in_func(id, self.b.func);
                self.b.ins().call(make, &[self.ctx, site_id, words, token])
            }
        };
        Ok(vec![self.b.inst_results(inst)[0]])
    }

    /// The site of a signal node in the current function (`runtime::SignalSite`): the index the helpers take.
    fn signal_site(
        &mut self,
        span: &Span,
        info: Option<&'static kachel_rt::TypeInfo>,
        declared: Option<kachel_ir::Declared>,
        name: &str,
    ) -> Value {
        let site = self.unit.tables.signals.len() as u32;
        self.unit.tables.signals.push(SignalSite {
            function: self.name.clone(),
            file: self.file.clone(),
            span: *span,
            info,
            declared,
            name: name.to_string(),
        });
        self.b.ins().iconst(types::I32, i64::from(site))
    }

    /// A stack slot of `n` words for a helper to store the words of a value in, and its address for the call.
    fn out_words(&mut self, n: usize) -> (StackSlot, Value) {
        let slot =
            self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, (8 * n.max(1)) as u32, 3));
        let ptr = self.unit.ptr;
        let addr = self.b.ins().stack_addr(ptr, slot, 0);
        (slot, addr)
    }

    /// After a helper that may leave a panic pending (`flag` is its result): the function returns, with no frame of this
    /// call site, as the interpreter adds none where a signal fails. Continues after the check.
    fn propagate_panic(&mut self, flag: Value) {
        let panic_block = self.b.create_block();
        self.b.set_cold_block(panic_block);
        let cont = self.b.create_block();
        self.b.ins().brif(flag, panic_block, &[], cont, &[]);

        self.b.switch_to_block(panic_block);
        self.return_dummy();

        self.b.switch_to_block(cont);
    }

    /// `ExprKind::Signal(slot)`: a tracked read of the signal whose handle is in `slot`. The helper stores the value's
    /// words in a stack slot, owned by the code.
    fn signal_read(&mut self, e: &Expr, slot: usize) -> Result<Out, JitError> {
        let leaves = leaves(&e.ty, &self.file, &e.span)?;
        let handle = self.use_slot(slot, &[Leaf { t: types::I64, counted: false }])[0];
        let site = self.signal_site(&e.span, None, None, "");
        let (words, addr) = self.out_words(leaves.len());
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_signal_read", &[ptr, types::I32, types::I64, ptr], Some(types::I32));
        let read = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(read, &[self.ctx, site, handle, addr]);
        let flag = self.b.inst_results(inst)[0];
        self.propagate_panic(flag);
        let mut values = Vec::with_capacity(leaves.len());
        for (i, leaf) in leaves.iter().enumerate() {
            let raw = self.b.ins().stack_load(self.unit.ptr, types::I64, words, (8 * i) as i32);
            values.push(from_word(&mut self.b, raw, leaf.t));
        }
        Ok(out_of(&e.ty, values))
    }

    /// `ExprKind::NewState`: a new cell holding the value, which the call moves into the cell. Its handle is one word.
    fn new_state(
        &mut self,
        e: &Expr,
        value: &Expr,
        name: &str,
        schema: &Option<kachel_ir::JsonSchema>,
        ty: &Option<String>,
    ) -> Result<Out, JitError> {
        let Some(words) = self.values(value)? else {
            return Ok(Out::Diverged);
        };
        let addr = self.words_slot(&words);
        let info = kachel_rt::type_info(&value.ty);
        let declared =
            kachel_ir::Declared { name: name.into(), derived: false, schema: schema.clone(), ty: ty.clone() };
        let site = self.signal_site(&e.span, Some(info), Some(declared), "");
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_new_state", &[ptr, types::I32, ptr], Some(types::I64));
        let make = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(make, &[self.ctx, site, addr]);
        Ok(Out::Value(vec![self.b.inst_results(inst)[0]]))
    }

    /// `ExprKind::NewDerived`: a memo of the closure `thunk`, computed now. Its handle is one word.
    fn new_derived(&mut self, e: &Expr, thunk: &Expr, name: &str) -> Result<Out, JitError> {
        let Some(closure) = self.value(thunk)? else {
            return Ok(Out::Diverged);
        };
        let info = kachel_rt::type_info(&thunk.ty);
        let declared = kachel_ir::Declared { name: name.into(), derived: true, schema: None, ty: None };
        let site = self.signal_site(&e.span, Some(info), Some(declared), "");
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_new_derived", &[ptr, types::I32, types::I64], Some(types::I64));
        let make = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(make, &[self.ctx, site, closure]);
        Ok(Out::Value(vec![self.b.inst_results(inst)[0]]))
    }

    /// `Stmt::WriteState`: the cell whose handle is in `slot` gets the value. A write in a binding or a `derived` value is
    /// E0510, a panic of this function.
    fn write_state(&mut self, slot: usize, value: &Expr, name: &str, span: &Span) -> Result<Out, JitError> {
        let Some(words) = self.values(value)? else {
            return Ok(Out::Diverged);
        };
        let handle = self.use_slot(slot, &[Leaf { t: types::I64, counted: false }])[0];
        let addr = self.words_slot(&words);
        let info = kachel_rt::type_info(&value.ty);
        let site = self.signal_site(span, Some(info), None, name);
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_write_state", &[ptr, types::I32, types::I64, ptr], Some(types::I32));
        let write = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(write, &[self.ctx, site, handle, addr]);
        let flag = self.b.inst_results(inst)[0];
        self.propagate_panic(flag);
        Ok(Out::Unit)
    }

    /// `ExprKind::Element` (ADR 0036, "Signals and UI"): each prop is a binding of its closure, made in order, and then the
    /// children in order. The helper builds the description from the words, which the call moves into it.
    fn element(&mut self, kind: ElementKind, props: &[(Arc<str>, Expr)], children: &[Child]) -> Result<Out, JitError> {
        let mut words = Vec::with_capacity(props.len());
        let mut labels = Vec::with_capacity(props.len());
        for (label, x) in props {
            let Some(closure) = self.value(x)? else {
                return Ok(Out::Diverged);
            };
            words.push(self.binding_of(x, closure));
            labels.push(label.clone());
        }
        let Some(sites) = self.child_sites(children, &mut words)? else {
            return Ok(Out::Diverged);
        };
        let site = self.element_site(Some(kind), labels, sites);
        Ok(Out::Value(vec![self.words_call("kachel_jit_element", site, &words)]))
    }

    /// `ExprKind::Children`: the children of a branch or an item, as an array of `Element` values.
    fn children_array(&mut self, children: &[Child]) -> Result<Out, JitError> {
        let mut words = Vec::new();
        let Some(sites) = self.child_sites(children, &mut words)? else {
            return Ok(Out::Diverged);
        };
        let site = self.element_site(None, Vec::new(), sites);
        Ok(Out::Value(vec![self.words_call("kachel_jit_children", site, &words)]))
    }

    /// The children of an element or a branch, in order, with the words they store (see `runtime::ChildSite`): an element,
    /// or a region's binding of its selector or items and the closures of its branches or its key and body. None when the
    /// control flow leaves before the end.
    fn child_sites(&mut self, children: &[Child], words: &mut Vec<Value>) -> Result<Option<Vec<ChildSite>>, JitError> {
        let mut sites = Vec::with_capacity(children.len());
        for child in children {
            let site = match child {
                Child::One(x) => {
                    let Some(value) = self.value(x)? else {
                        return Ok(None);
                    };
                    words.push(value);
                    ChildSite::One
                }
                Child::Select { select, branches } => {
                    let Some(closure) = self.value(select)? else {
                        return Ok(None);
                    };
                    words.push(self.binding_of(select, closure));
                    let mut infos = Vec::with_capacity(branches.len());
                    for branch in branches {
                        let Some(closure) = self.value(branch)? else {
                            return Ok(None);
                        };
                        words.push(closure);
                        infos.push(kachel_rt::type_info(&branch.ty));
                    }
                    ChildSite::Select { branches: infos, span: select.span }
                }
                Child::Each { items, key, body, key_span } => {
                    let Some(closure) = self.value(items)? else {
                        return Ok(None);
                    };
                    words.push(self.binding_of(items, closure));
                    let Some(key_closure) = self.value(key)? else {
                        return Ok(None);
                    };
                    words.push(key_closure);
                    let Some(body_closure) = self.value(body)? else {
                        return Ok(None);
                    };
                    words.push(body_closure);
                    ChildSite::Each {
                        key: kachel_rt::type_info(&key.ty),
                        body: kachel_rt::type_info(&body.ty),
                        key_span: *key_span,
                        span: items.span,
                    }
                }
            };
            sites.push(site);
        }
        Ok(Some(sites))
    }

    /// The site of an element or of the children of a branch, in the tables: the index the helpers take.
    fn element_site(&mut self, kind: Option<ElementKind>, labels: Vec<Arc<str>>, children: Vec<ChildSite>) -> Value {
        let site = self.unit.tables.elements.len() as u32;
        self.unit.tables.elements.push(ElementSite { kind, labels, children });
        self.b.ins().iconst(types::I32, i64::from(site))
    }

    /// The binding of the closure `closure` of expression `x` (`kachel_jit_binding`): its handle, one word.
    fn binding_of(&mut self, x: &Expr, closure: Value) -> Value {
        let info = kachel_rt::type_info(&x.ty);
        let site = self.signal_site(&x.span, Some(info), None, "");
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_binding", &[ptr, types::I32, types::I64], Some(types::I64));
        let make = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(make, &[self.ctx, site, closure]);
        self.b.inst_results(inst)[0]
    }

    /// Calls the helper `name` of `site` with the words the code stores for it, in a stack slot; the helper returns one word.
    fn words_call(&mut self, name: &'static str, site: Value, words: &[Value]) -> Value {
        let addr = self.words_slot(words);
        let ptr = self.unit.ptr;
        let id = self.unit.helper(name, &[ptr, types::I32, ptr], Some(types::I64));
        let call = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(call, &[self.ctx, site, addr]);
        self.b.inst_results(inst)[0]
    }

    /// `trap_if` for the panic of a native call: the native has recorded its panic, which becomes the pending one.
    fn native_panic_if(&mut self, flag: Value, span: &Span) {
        let panic_block = self.b.create_block();
        self.b.set_cold_block(panic_block);
        let cont = self.b.create_block();
        self.b.ins().brif(flag, panic_block, &[], cont, &[]);

        self.b.switch_to_block(panic_block);
        self.native_panic_site(span);

        self.b.switch_to_block(cont);
    }

    /// The panic of a native that the current block has raised (`RtCtx::raise`): the pending panic is made at `span`, and the
    /// function returns. The block ends here.
    fn native_panic_site(&mut self, span: &Span) {
        let site = self.unit.tables.sites.len() as u32;
        self.unit.tables.sites.push(PanicSite {
            code: "",
            message: String::new(),
            function: self.name.clone(),
            file: self.file.clone(),
            span: *span,
        });
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_native_panic", &[ptr, types::I32], None);
        let panic = self.unit.module.declare_func_in_func(id, self.b.func);
        self.b.ins().call(panic, &[self.ctx, site_id]);
        self.return_dummy();
    }

    /// Branches to a cold block when `flag` is set: the block records the panic of a new site and returns. Continues in
    /// the block after the check.
    fn trap_if(&mut self, flag: Value, code: &'static str, message: &str, span: &Span) {
        let panic_block = self.b.create_block();
        self.b.set_cold_block(panic_block);
        let cont = self.b.create_block();
        self.b.ins().brif(flag, panic_block, &[], cont, &[]);

        self.b.switch_to_block(panic_block);
        self.raise(code, message, span);

        self.b.switch_to_block(cont);
    }

    /// The panic site of code `code` and `message` at `span`, in the current function: the index `kachel_jit_panic` takes.
    fn panic_site(&mut self, code: &'static str, message: &str, span: &Span) -> Value {
        let site = self.unit.tables.sites.len() as u32;
        self.unit.tables.sites.push(PanicSite {
            code,
            message: message.to_string(),
            function: self.name.clone(),
            file: self.file.clone(),
            span: *span,
        });
        self.b.ins().iconst(types::I32, i64::from(site))
    }

    /// Raises the panic of `code` and `message` at `span` and returns from the function. The block ends here.
    fn raise(&mut self, code: &'static str, message: &str, span: &Span) {
        let site_id = self.panic_site(code, message, span);
        let panic = self.unit.module.declare_func_in_func(self.unit.panic_fn, self.b.func);
        self.b.ins().call(panic, &[self.ctx, site_id]);
        self.return_dummy();
    }
}

/// For `xs = append(xs, v)` on the variable `slot` (the shape the interpreter moves, ADR 0047): the type of `xs` and the
/// expression `v`.
fn append_item(slot: usize, value: &Expr) -> Option<(&Ty, &Expr)> {
    let ExprKind::Call { callee, args, .. } = &value.kind else {
        return None;
    };
    let is_append = matches!(callee.kind, ExprKind::Builtin(Builtin::Append));
    let is_self = matches!(args.first().map(|a| &a.kind), Some(ExprKind::Local(s)) if *s == slot);
    if is_append && is_self {
        Some((&args[0].ty, args.get(1)?))
    } else {
        None
    }
}

/// Whether a comparison of values of `ty` is structural (a tuple, a record or an enum), not a machine comparison.
fn is_structural(ty: &Ty) -> bool {
    matches!(
        unaliased(ty),
        Ty::Unit
            | Ty::Tuple(_)
            | Ty::Record(_, None)
            | Ty::Enum { .. }
            | Ty::Array(_)
            | Ty::Map(..)
            | Ty::Range
            | Ty::Regex
            | Ty::Bytes
    )
}

/// The built-ins with no native that the backends run themselves: `print`, `assert` and `panic`. They are compiled as
/// closure values too (`show(print)`), with a body of their own.
fn is_intrinsic_builtin(builtin: Builtin) -> bool {
    matches!(builtin, Builtin::Print | Builtin::Assert | Builtin::Panic)
}

/// The type behind any aliases.
/// Whether a value of `ty` has a function, a signal or an element in it. Such a value is not shared with the interpreter
/// yet: a closure object of compiled code is not a closure of the interpreter, so a call of a dynamic function refuses it.
fn crosses_to_interp(ty: &Ty) -> bool {
    match ty {
        Ty::Fn(..) | Ty::Signal | Ty::Element => true,
        Ty::Alias { ty, .. } | Ty::Array(ty) => crosses_to_interp(ty),
        Ty::Tuple(items) => items.iter().any(crosses_to_interp),
        Ty::Record(fields, _) => fields.iter().any(|(_, t)| crosses_to_interp(t)),
        Ty::Enum { args, .. } => args.iter().any(crosses_to_interp),
        Ty::Map(key, value) => crosses_to_interp(key) || crosses_to_interp(value),
        _ => false,
    }
}

fn unaliased(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => unaliased(ty),
        other => other,
    }
}

/// Whether a value of the type is a reference-counted object, which the code retains and releases: a string, or a
/// function value (a closure object, ADR 0036). Behind any aliases.
fn counted(ty: &Ty) -> bool {
    matches!(unaliased(ty), Ty::Str | Ty::Regex | Ty::Bytes | Ty::Fn(..) | Ty::Array(_) | Ty::Map(..) | Ty::Element)
}

/// The parameter and result types of a function type (a closure's or a function item's), behind any aliases.
fn fn_type(ty: &Ty, file: &str, span: &Span) -> Result<(Vec<Ty>, Ty), JitError> {
    match unaliased(ty) {
        Ty::Fn(params, ret) => Ok((params.clone(), (**ret).clone())),
        other => Err(unsupported(format!("a value of type {other}, not a function"), file, span)),
    }
}

/// The machine type of a scalar Kachel type (one word, not a tuple or record), or `None` for a type that is not
/// compiled yet. The inner `None` is unit.
fn machine_repr(ty: &Ty) -> Option<Option<types::Type>> {
    match ty {
        Ty::Int | Ty::Duration | Ty::Time | Ty::Color | Ty::Str => Some(Some(types::I64)),
        // A regular expression is one counted pointer to its object (ADR 0036, the layout of `Regex`).
        Ty::Regex => Some(Some(types::I64)),
        // A payload of bytes is one counted pointer to its object, as a regex is (#262, part A).
        Ty::Bytes => Some(Some(types::I64)),
        // A signal is its handle: one word, not counted (ADR 0036, "Signals and UI").
        Ty::Signal => Some(Some(types::I64)),
        // An element or a region is one counted pointer to its object (`nodes::element_words`).
        Ty::Element => Some(Some(types::I64)),
        // A function value is its closure object: one word, the pointer.
        Ty::Fn(..) | Ty::Array(_) | Ty::Map(..) => Some(Some(types::I64)),
        Ty::Float | Ty::Length => Some(Some(types::F64)),
        Ty::Bool => Some(Some(types::I8)),
        Ty::Unit => Some(None),
        Ty::Alias { ty, .. } => machine_repr(ty),
        _ => None,
    }
}

/// The machine type of a scalar Kachel type: `None` for unit, and an error for a type the JIT does not compile as one
/// word (a tuple or record is a sequence of words, see `leaves`).
fn machine_type(ty: &Ty, file: &str, span: &Span) -> Result<Option<types::Type>, JitError> {
    match machine_repr(ty) {
        Some(t) => Ok(t),
        None => Err(unsupported(format!("a value of type {ty}"), file, span)),
    }
}

/// Why a program without a session (`kachel test`, `kachel run` of a program that opens nothing) has no code for a service.
const OUTSIDE_A_SESSION: &str = "a service of the standard library (time, processes, niri, shell) outside a session";

/// Whether the JIT compiles the standard library native `native`: the float, math, string, array, map, regular expression
/// and JSON natives (`json.decode` is lowered with its type, not as a native), and the services when the code runs in a
/// session (`is_service`).
fn native_compiled(native: Native, session: bool) -> bool {
    if is_service(native) {
        return session;
    }
    matches!(
        native,
        Native::Float(_)
            | Native::Math(_)
            | Native::Str(_)
            | Native::Color(_)
            | Native::Material(_)
            | Native::Array(_)
            | Native::Map(_)
            | Native::Re(_)
            | Native::Fuzzy(_)
            | Native::Json(_)
            | Native::Time(_)
            | Native::Settings(_)
    )
}

/// Whether `native` is a service (ADR 0025–0030, 0093): time, processes, files, niri and the shell. It runs on the state of a session,
/// through `kachel_ir::services`.
fn is_service(native: Native) -> bool {
    match native {
        // `time.format` is a native of kachel-rt (`natives::time_fn`); `time.now` and `time.after` are services.
        Native::Time(_) => kachel_rt::natives::native_fn(native).is_none(),
        Native::Proc(_)
        | Native::Fs(_)
        | Native::Picture(_)
        | Native::Niri(_)
        | Native::Shell(_)
        | Native::Dbus(_)
        | Native::Calls(_)
        | Native::Cover(_)
        | Native::Apps(_)
        | Native::Audio(_)
        | Native::Brightness(_)
        | Native::Clipboard(_)
        | Native::Idle(_)
        | Native::Keyboard(_)
        | Native::System(_)
        | Native::Nightlight(_)
        | Native::Lock(_)
        | Native::Icons(_)
        | Native::Http(_)
        | Native::Polkit(_) => true,
        _ => false,
    }
}

fn unsupported(what: String, file: &str, span: &Span) -> JitError {
    JitError::Unsupported { what, file: file.to_string(), span: *span }
}

/// The name of an expression the JIT does not compile, for the diagnostic.
fn describe(kind: &ExprKind) -> String {
    let name = match kind {
        ExprKind::Float(_) => "a float",
        ExprKind::Length(_) => "a length",
        ExprKind::Duration(_) => "a duration",
        ExprKind::Color(_) => "a color",
        ExprKind::Str(_) => "a string",
        ExprKind::Lambda { .. } | ExprKind::LambdaInstance { .. } => "a lambda",
        ExprKind::Function(_) | ExprKind::Instance(_) => "a function used as a value",
        ExprKind::Builtin(_) => "a built-in function used as a value",
        ExprKind::Native { .. } => "a call of a standard library native",
        ExprKind::Tuple(_) => "a tuple",
        ExprKind::Array(_) => "an array",
        ExprKind::Index { .. } => "an index",
        ExprKind::For { .. } => "a for loop",
        ExprKind::While { .. } => "a while loop",
        ExprKind::Record(_) | ExprKind::RecordUpdate { .. } => "a record",
        ExprKind::Field { .. } => "a field access",
        ExprKind::TupleItem { .. } => "a tuple item",
        ExprKind::Variant { .. } => "an enum variant",
        ExprKind::Try { .. } => "`try`",
        ExprKind::Assert { .. } => "`assert`",
        ExprKind::Match { .. } => "`match`",
        ExprKind::Signal(_) => "a signal",
        ExprKind::NewState { .. } => "`state`",
        ExprKind::NewDerived { .. } => "`derived`",
        _ => "this expression",
    };
    name.to_string()
}
