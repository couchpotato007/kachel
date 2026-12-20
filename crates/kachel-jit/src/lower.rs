//! Lowering of the typed IR to Cranelift IR (ADR 0039).
//!
//! Every reached function is compiled once with the `tail` calling convention: its first parameter is the context
//! pointer, then one machine value per non-unit parameter; a non-unit result is its only return value. A call of a
//! Kachel function is followed by a check of the panic flag: when it is set, the caller adds its frame and returns. A
//! panic site records the panic and returns. Both paths are cold blocks.
//!
//! The functions are the instances of a `MonoProgram` (ADR 0044): a `FnId` in this module is an instance index, and the
//! Cranelift name of an instance is `kachel_{index}_{name}`. A body has no type variables, so its types are read as they
//! are.
//!
//! The value of an expression is `Out`: a machine value, unit (no value), or diverged (the control flow left the
//! function, by `return` or a panic path, so the code after it is not emitted).

use crate::runtime::{self, ClosureSite, FrameSite, JitCtx, PanicSite, Tables};
use kachel_ir::MAX_DEPTH;
use crate::keys::instance_keys;
use crate::{JitCache, JitError};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, AbiParam, Block, BlockArg, FuncRef, InstBuilder, MemFlagsData, Signature, SigRef, StackSlotData, StackSlotKind, TrapCode, UserFuncName, Value};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use kachel_diag::Span;
use kachel_rt::{NativeFn, CLOSURE_CODE, CLOSURE_ENV};
use kachel_ir::{builtin_signature, native_type_args, runs_on_words, BinOp, Builtin, Expr, ExprKind, FnId, Function, MonoProgram, Native, RefusalKind, Stmt, StrPart, Ty};
use std::collections::HashMap;
use std::mem::offset_of;

/// What lowering produces: the module that owns the code, the tables of the panic sites, and the addresses of the shims.
pub(crate) struct Product {
    pub module: JITModule,
    /// The initializers that run, in order: (global index, the shim of the function that computes it).
    pub inits: Vec<(usize, *const u8)>,
    /// The shim of each entry point (initializers and given entries).
    pub shims: HashMap<FnId, *const u8>,
    /// The Kachel name and the Cranelift IR text of each compiled function, in the order they were compiled (shims excluded).
    pub clif: Vec<(String, String)>,
    /// The functions and lambdas compiled here (not the cached ones).
    pub compiled_instances: usize,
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

/// The whole compilation: the module, and the functions declared and still to compile.
struct Unit<'p> {
    mono: &'p MonoProgram,
    module: JITModule,
    ptr: types::Type,
    tables: Tables,
    funcs: HashMap<FnId, Declared>,
    pending: Vec<FnId>,
    /// The closure entries declared and not compiled yet, with their Cranelift ids.
    pending_closures: Vec<(FuncId, ClosureJob)>,
    /// The closure code of each function value that the program makes (one per key).
    closures: HashMap<ClosureKey, ClosureCode>,
    /// The Kachel name and the CLIF text of each compiled function, in compile order (see `Product::clif`).
    clif: Vec<(String, String)>,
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
}

/// Compiles the initializers of `mono` and the functions reached from them and from its entries. An instance whose key
/// `cache` has is not compiled again: its code is called by its absolute address (ADR 0044, Part B). The instances
/// compiled here are added to the cache.
pub(crate) fn compile(mono: &MonoProgram, cache: &mut JitCache) -> Result<Product, JitError> {
    if let Some(refused) = &mono.refused {
        let what = match refused.kind {
            RefusalKind::PolymorphicRecursion => {
                format!("the polymorphic recursion of `{}` (its types grow at each call)", refused.function)
            }
            RefusalKind::PolymorphicLocal => {
                "a polymorphic local that a lambda captures (its copies per use are not captured yet)".to_string()
            }
        };
        return Err(unsupported(what, &refused.file, &refused.span));
    }
    if let Some((name, instance)) = mono.components.first() {
        let function = &mono.instances[*instance].func;
        return Err(unsupported(format!("the component `{name}` (a shell program)"), &function.file, &function.body.span));
    }
    // The inits are the initializers that run (sources are left out, ADR 0027), and the entries are the given roots.
    let roots: Vec<FnId> = mono
        .inits
        .iter()
        .map(|(_, f)| *f)
        .chain(mono.entries.iter().map(|(_, f)| *f))
        .collect();

    // The tables are taken out of the cache while this compilation runs, and put back whatever happens: the code in
    // the cache refers to their indices and owns their literals.
    let tables = std::mem::take(&mut *cache.tables.borrow_mut());
    let mut unit = Unit::new(mono, instance_keys(mono), cache.code.clone(), tables);
    let outcome = unit.lower_roots(&roots);
    *cache.tables.borrow_mut() = std::mem::take(&mut unit.tables);
    let (inits, shims, compiled) = outcome?;
    cache.code.extend(compiled);
    Ok(Product {
        module: unit.module,
        inits,
        shims,
        clif: unit.clif,
        compiled_instances: unit.compiled_count,
    })
}

impl<'p> Unit<'p> {
    /// Declares and compiles the roots, builds their shims, and finalizes the module. Returns the inits and the shims
    /// (their addresses), and the code of the instances this compilation made, by key.
    #[allow(clippy::type_complexity)]
    fn lower_roots(
        &mut self,
        roots: &[FnId],
    ) -> Result<(Vec<(usize, *const u8)>, HashMap<FnId, *const u8>, Vec<(u64, CachedFn)>), JitError> {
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
        self.module
            .finalize_definitions()
            .unwrap_or_else(|e| panic!("the JIT cannot link its functions: {e}"));
        let mono = self.mono;
        let inits = mono
            .inits
            .iter()
            .map(|(g, f)| (*g, self.module.get_finalized_function(shim_ids[f])))
            .collect();
        let shims = mono
            .entries
            .iter()
            .map(|(f, i)| (*f, self.module.get_finalized_function(shim_ids[i])))
            .collect();
        let compiled = self
            .compiled
            .iter()
            .map(|c| {
                let code = CachedFn {
                    addr: self.module.get_finalized_function(c.id) as usize,
                    signature: c.signature.clone(),
                };
                (self.keys[c.fid], code)
            })
            .collect();
        Ok((inits, shims, compiled))
    }

    fn new(mono: &'p MonoProgram, keys: Vec<u64>, cached: HashMap<u64, CachedFn>, tables: Tables) -> Unit<'p> {
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").expect("`opt_level` is a setting of Cranelift");
        // Cranelift's x86_64 tail calls rely on frame pointers (ADR 0039, point 4).
        flags.set("preserve_frame_pointers", "true").expect("`preserve_frame_pointers` is a setting of Cranelift");
        let isa = cranelift_native::builder()
            .expect("the host architecture is supported by Cranelift")
            .finish(settings::Flags::new(flags))
            .expect("the host ISA is built with the default flags");
        let mut builder = JITBuilder::with_isa(isa, default_libcall_names());
        builder.symbol("kachel_jit_panic", runtime::kachel_jit_panic as *const u8);
        builder.symbol("kachel_jit_push_frame", runtime::kachel_jit_push_frame as *const u8);
        builder.symbol("kachel_jit_print_int", runtime::kachel_jit_print_int as *const u8);
        builder.symbol("kachel_jit_print_bool", runtime::kachel_jit_print_bool as *const u8);
        builder.symbol("kachel_jit_print_word", runtime::kachel_jit_print_word as *const u8);
        builder.symbol("kachel_jit_fmod", runtime::kachel_jit_fmod as *const u8);
        builder.symbol("kachel_jit_float_order", runtime::kachel_jit_float_order as *const u8);
        builder.symbol("kachel_jit_native_panic", runtime::kachel_jit_native_panic as *const u8);
        builder.symbol("kachel_jit_retain", runtime::kachel_jit_retain as *const u8);
        builder.symbol("kachel_jit_release", runtime::kachel_jit_release as *const u8);
        builder.symbol("kachel_jit_concat", runtime::kachel_jit_concat as *const u8);
        builder.symbol("kachel_jit_equal", runtime::kachel_jit_equal as *const u8);
        builder.symbol("kachel_jit_order", runtime::kachel_jit_order as *const u8);
        builder.symbol("kachel_jit_closure_new", runtime::kachel_jit_closure_new as *const u8);
        let mut module = JITModule::new(builder);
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
            funcs: HashMap::new(),
            pending: Vec::new(),
            pending_closures: Vec::new(),
            closures: HashMap::new(),
            clif: Vec::new(),
            panic_fn,
            push_frame_fn,
            print_int_fn,
            print_bool_fn,
            helpers: HashMap::new(),
        }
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

    /// Declares an entry point: a function without parameters, as an initializer or an entry is.
    fn declare_root(&mut self, fid: FnId) -> Result<(), JitError> {
        if self.funcs.contains_key(&fid) {
            return Ok(());
        }
        let function = &self.mono.instances[fid].func;
        let ret = function.body.ty.clone();
        self.callee(fid, &[], &ret, &function.file, &function.body.span)?;
        Ok(())
    }

    /// The Cranelift id of function `fid`, declared on its first call. The call site gives the types of the arguments.
    fn callee(&mut self, fid: FnId, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<Callee, JitError> {
        if let Some(declared) = self.funcs.get(&fid) {
            return Ok(Callee::Local(declared.id));
        }
        if let Some(code) = self.cached.get(&self.keys[fid]) {
            return Ok(Callee::Cached(code.clone()));
        }
        Ok(Callee::Local(self.declare(fid, params, ret, file, span)?))
    }

    fn declare(&mut self, fid: FnId, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<FuncId, JitError> {
        let signature = self.signature(params, ret, file, span)?;
        let name = format!("kachel_{fid}_{}", self.mono.instances[fid].func.name);
        let id = self
            .module
            .declare_function(&name, Linkage::Local, &signature)
            .unwrap_or_else(|e| panic!("the JIT cannot declare {name}: {e}"));
        self.funcs.insert(
            fid,
            Declared {
                id,
                params: params.to_vec(),
                ret: ret.clone(),
            },
        );
        self.pending.push(fid);
        Ok(id)
    }

    fn signature(&self, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<Signature, JitError> {
        let mut signature = Signature::new(CallConv::Tail);
        signature.params.push(AbiParam::new(self.ptr));
        for param in params {
            if let Some(t) = machine_type(param, file, span)? {
                signature.params.push(AbiParam::new(t));
            }
        }
        if let Some(t) = machine_type(ret, file, span)? {
            signature.returns.push(AbiParam::new(t));
        }
        Ok(signature)
    }

    /// The signature of a closure entry: the context, the closure object, then the machine parameters (ADR 0044, Part B).
    fn closure_signature(&self, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<Signature, JitError> {
        let mut signature = Signature::new(CallConv::Tail);
        signature.params.push(AbiParam::new(self.ptr));
        signature.params.push(AbiParam::new(self.ptr));
        for param in params {
            if let Some(t) = machine_type(param, file, span)? {
                signature.params.push(AbiParam::new(t));
            }
        }
        if let Some(t) = machine_type(ret, file, span)? {
            signature.returns.push(AbiParam::new(t));
        }
        Ok(signature)
    }

    /// Compiles the declared functions and closure entries until none is left: compiling one may declare more.
    fn compile_pending(&mut self) -> Result<(), JitError> {
        loop {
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
        self.compiled.push(CompiledFn {
            fid,
            id: declared.id,
            signature: signature.clone(),
        });
        self.compiled_count += 1;
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        cl.func.name = UserFuncName::user(0, declared.id.as_u32());
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let builder = FunctionBuilder::new(&mut cl.func, &mut builder_ctx);
            let mut compiler = FnCompiler::new(self, builder, &function.name, &function.file, &declared.ret, &function.body.span)?;
            compiler.bind_params(&declared.params, 1, true)?;
            compiler.finish_body(&function.body)?;
        }
        // The CLIF text is taken before the context is compiled, which optimizes it in place.
        self.clif.push((function.name.clone(), cl.func.to_string()));
        self.module
            .define_function(declared.id, &mut cl)
            .unwrap_or_else(|e| panic!("the JIT cannot compile {}: {e:?}", function.name));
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
        self.module
            .define_function(id, &mut cl)
            .unwrap_or_else(|e| panic!("the JIT cannot compile {name}: {e:?}"));
        self.module.clear_context(&mut cl);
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
            let builder = FunctionBuilder::new(&mut cl.func, &mut builder_ctx);
            let mut compiler = FnCompiler::new(self, builder, &function.name, &function.file, &ret, &function.body.span)?;
            compiler.bind_closure();
            compiler.bind_params(&params, 2, true)?;
            compiler.bind_captures(function)?;
            compiler.finish_body(&function.body)?;
        }
        self.clif.push((function.name.clone(), cl.func.to_string()));
        self.define(id, cl, &function.name);
        Ok(())
    }

    /// The closure entry of a function item used as a value: it releases the closure (which has no environment) and
    /// tail-calls the item, so a chain of calls through function values does not grow the stack.
    fn compile_item_wrapper(&mut self, id: FuncId, instance: usize) -> Result<(), JitError> {
        let mono = self.mono;
        let function = &mono.instances[instance].func;
        let (params, ret) = fn_type(&function.ty, &function.file, &function.body.span)?;
        let direct = self.callee(instance, &params, &ret, &function.file, &function.body.span)?;
        let signature = self.closure_signature(&params, &ret, &function.file, &function.body.span)?;
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let mut compiler = FnCompiler::new(self, FunctionBuilder::new(&mut cl.func, &mut builder_ctx), &function.name, &function.file, &ret, &function.body.span)?;
            let values = compiler.incoming.clone();
            compiler.release_string(values[1]);
            let mut args = vec![values[0]];
            args.extend_from_slice(&values[2..]);
            if function.file.is_empty() {
                // An intrinsic has no frame of its own and is called as an ordinary call (ADR 0042, point 2).
                let inst = compiler.invoke(&direct, &args);
                let results = compiler.b.inst_results(inst).to_vec();
                match results.first() {
                    Some(v) => compiler.b.ins().return_(&[*v]),
                    None => compiler.b.ins().return_(&[]),
                };
            } else {
                compiler.return_invoke(&direct, &args);
            }
            compiler.finish(Out::Diverged);
        }
        self.define(id, cl, &function.name);
        Ok(())
    }

    /// The closure entry of a built-in used as a value at the function type `ty`: it releases the closure and calls the
    /// native of the built-in with the words of its arguments (the arguments are owned by the wrapper, so the native's
    /// call releases them, as `native_values` does for any argument).
    fn compile_builtin_wrapper(&mut self, id: FuncId, builtin: Builtin, ty: &Ty) -> Result<(), JitError> {
        let span = kachel_diag::span_of("", 0..0);
        let (params, ret) = fn_type(ty, "", &span)?;
        let native = kachel_rt::natives::builtin_fn(builtin).expect("a built-in used as a value has a native");
        let (sig_params, sig_ret) = builtin_signature(builtin).expect("a built-in used as a value has a signature");
        let name = format!("<{}>", builtin.name());
        let signature = self.closure_signature(&params, &ret, "", &span)?;
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let mut compiler = FnCompiler::new(self, FunctionBuilder::new(&mut cl.func, &mut builder_ctx), &name, "", &ret, &span)?;
            let values = compiler.incoming.clone();
            compiler.release_string(values[1]);
            let mut args = Vec::new();
            let mut arg_tys = Vec::new();
            let mut next = 2;
            for param in &params {
                if machine_type(param, "", &span)?.is_some() {
                    args.push(values[next]);
                    arg_tys.push(param.clone());
                    next += 1;
                }
            }
            let out = compiler.native_values(&span, &ret, native, &sig_params, &sig_ret, &args, &arg_tys)?;
            compiler.finish(out);
        }
        self.define(id, cl, &name);
        Ok(())
    }

    /// The closure code of `key`, declared on its first use: the entry (declared with `name`, compiled later from `job`)
    /// and the adapter, which is compiled now. A key has one code for the whole compilation.
    #[allow(clippy::too_many_arguments)]
    fn closure_code(&mut self, key: ClosureKey, job: ClosureJob, name: &str, params: &[Ty], ret: &Ty, file: &str, span: &Span) -> Result<ClosureCode, JitError> {
        if let Some(code) = self.closures.get(&key) {
            return Ok(*code);
        }
        let signature = self.closure_signature(params, ret, file, span)?;
        let entry = self
            .module
            .declare_function(name, Linkage::Local, &signature)
            .unwrap_or_else(|e| panic!("the JIT cannot declare {name}: {e}"));
        let adapter = self.adapter(entry, params, file, span, name)?;
        let code = ClosureCode { entry, adapter };
        self.closures.insert(key, code);
        self.pending_closures.push((entry, job));
        Ok(code)
    }

    /// The adapter of a closure entry (ADR 0044, Part B): a SystemV function `(ctx, closure, args, ret) -> u32` that
    /// the run's callback calls with the words of the arguments (borrowed, as `RtCtx::call` gives them). It retains the
    /// closure and the object arguments, which the entry consumes, stores the result words, and returns 1 when the
    /// entry left a panic pending (the callback's convention), 0 otherwise.
    fn adapter(&mut self, entry: FuncId, params: &[Ty], file: &str, span: &Span, name: &str) -> Result<FuncId, JitError> {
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
                let Some(t) = machine_type(param, file, span)? else {
                    continue;
                };
                let raw = b.ins().load(types::I64, flags, args, (8 * word) as i32);
                word += 1;
                if counted(param) {
                    b.ins().call(retain_ref, &[raw]);
                }
                let value = match t {
                    t if t == types::I8 => b.ins().ireduce(types::I8, raw),
                    t if t == types::F64 => b.ins().bitcast(types::F64, MemFlagsData::new(), raw),
                    _ => raw,
                };
                entry_args.push(value);
            }
            let callee = self.module.declare_func_in_func(entry, b.func);
            let inst = b.ins().call(callee, &entry_args);
            if let Some(result) = b.inst_results(inst).first().copied() {
                let word = match b.func.dfg.value_type(result) {
                    t if t == types::F64 => b.ins().bitcast(types::I64, MemFlagsData::new(), result),
                    t if t == types::I8 => b.ins().uextend(types::I64, result),
                    _ => result,
                };
                b.ins().store(flags, word, ret_ptr, 0);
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

    /// The shim of entry `fid`: a function with the SystemV calling convention that calls `fid` with the context and
    /// returns its value as an `i64` (0 for unit). Rust calls only shims, because it cannot call `tail` functions.
    fn shim(&mut self, fid: FnId) -> Result<FuncId, JitError> {
        let mono = self.mono;
        let function = &mono.instances[fid].func;
        let ret = function.body.ty.clone();
        let callee = self.callee(fid, &[], &ret, &function.file, &function.body.span)?;
        let mut signature = self.module.make_signature();
        signature.params.push(AbiParam::new(self.ptr));
        signature.returns.push(AbiParam::new(types::I64));
        let name = format!("kachel_shim_{fid}");
        let id = self
            .module
            .declare_function(&name, Linkage::Local, &signature)
            .unwrap_or_else(|e| panic!("the JIT cannot declare {name}: {e}"));
        let mut cl = self.module.make_context();
        cl.func.signature = signature;
        let mut builder_ctx = FunctionBuilderContext::new();
        {
            let mut b = FunctionBuilder::new(&mut cl.func, &mut builder_ctx);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            let ctx = b.block_params(entry)[0];
            let inst = match &callee {
                Callee::Local(id) => {
                    let func_ref = self.module.declare_func_in_func(*id, b.func);
                    b.ins().call(func_ref, &[ctx])
                }
                Callee::Cached(code) => {
                    let sig = b.import_signature(code.signature.clone());
                    let addr = b.ins().iconst(self.ptr, code.addr as i64);
                    b.ins().call_indirect(sig, addr, &[ctx])
                }
            };
            let value = match machine_repr(&ret) {
                Some(Some(t)) if t == types::I8 => {
                    let result = b.inst_results(inst)[0];
                    b.ins().uextend(types::I64, result)
                }
                Some(Some(t)) if t == types::F64 => {
                    let result = b.inst_results(inst)[0];
                    b.ins().bitcast(types::I64, MemFlagsData::new(), result)
                }
                Some(Some(_)) => b.inst_results(inst)[0],
                _ => b.ins().iconst(types::I64, 0),
            };
            b.ins().return_(&[value]);
            b.seal_all_blocks();
            let config = self.module.target_config();
            b.finalize(config);
        }
        self.module
            .define_function(id, &mut cl)
            .unwrap_or_else(|e| panic!("the JIT cannot compile {name}: {e}"));
        self.module.clear_context(&mut cl);
        Ok(id)
    }
}

fn declare_import(module: &mut JITModule, name: &str, params: &[types::Type]) -> FuncId {
    declare_import_returning(module, name, params, None)
}

/// `declare_import` for a helper that returns a value of machine type `ret`.
fn declare_import_returning(module: &mut JITModule, name: &str, params: &[types::Type], ret: Option<types::Type>) -> FuncId {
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

/// The value of an expression.
#[derive(Clone, Copy)]
enum Out {
    Value(Value),
    Unit,
    Diverged,
}

/// The slot of the closure object of a closure entry: the entry owns it, and it is not a slot of the program.
const CLOSURE_SLOT: usize = usize::MAX;

/// A tail call that leaves a function: its block takes the arguments, releases the owned slots and makes the call
/// (`finish_exits`).
enum Tail {
    /// A call of a Kachel function (`return_call`), or of a cached one (`return_call_indirect`).
    Direct(Block, Callee),
    /// A call through a function value (`return_call_indirect`): the block's first two parameters are the context and the
    /// closure object, and the code word is read from the closure.
    Closure(Block, SigRef),
}

/// Compiles the body of one function.
struct FnCompiler<'c, 'p, 'f> {
    unit: &'c mut Unit<'p>,
    b: FunctionBuilder<'f>,
    /// The name and the file of the function: its frames and the locations of its panics.
    name: String,
    file: String,
    /// The span the function's types are checked at.
    span: Span,
    /// The block parameters of the entry: the context, then the closure object (closure entries), then the parameters.
    incoming: Vec<Value>,
    /// The context pointer: the first parameter of the function.
    ctx: Value,
    /// The machine type of the result, `None` for unit.
    ret: Option<types::Type>,
    vars: HashMap<(usize, types::Type), Variable>,
    /// The block that returns from the function: it takes the result (when there is one) and releases the owned slots
    /// first (plain reference counting, ADR 0035 stage 1). Every return, and every panic path, jumps to it.
    exit: Block,
    /// The slots that own a string (the parameters and the `let`s of strings): released when the function leaves.
    owned: Vec<usize>,
    /// The strings of the expressions being compiled that are not consumed yet (arguments evaluated so far, the left
    /// operand of an operator). A panic or a return releases them where it leaves.
    pending: Vec<Value>,
    /// The tail calls that leave the function (`finish_exits`).
    tails: Vec<Tail>,
    /// The loops being compiled, innermost last: the block of the condition (`continue`) and the exit (`break`).
    loops: Vec<(Block, Block)>,
}

impl<'c, 'p, 'f> FnCompiler<'c, 'p, 'f> {
    /// Starts the entry block of a function that returns `ret`. Its parameters are bound by `bind_params`,
    /// `bind_closure` and `bind_captures`.
    fn new(unit: &'c mut Unit<'p>, mut b: FunctionBuilder<'f>, name: &str, file: &str, ret: &Ty, span: &Span) -> Result<Self, JitError> {
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let incoming = b.block_params(entry).to_vec();
        let ctx = incoming[0];
        let ret = machine_type(ret, file, span)?;
        let exit = b.create_block();
        if let Some(t) = ret {
            b.append_block_param(exit, t);
        }
        Ok(FnCompiler {
            unit,
            b,
            name: name.to_string(),
            file: file.to_string(),
            span: *span,
            incoming,
            ctx,
            ret,
            vars: HashMap::new(),
            exit,
            owned: Vec::new(),
            pending: Vec::new(),
            tails: Vec::new(),
            loops: Vec::new(),
        })
    }

    /// Binds the parameters, from the incoming value `first` on, to the slots 0.. . A parameter of a string or a function
    /// value is owned by the function when `owned` (it is released when the function leaves).
    fn bind_params(&mut self, params: &[Ty], first: usize, owned: bool) -> Result<(), JitError> {
        let mut next = first;
        for (slot, param) in params.iter().enumerate() {
            if let Some(t) = machine_type(param, &self.file, &self.span)? {
                let var = self.var(slot, t);
                let value = self.incoming[next];
                self.b.def_var(var, value);
                next += 1;
                if owned {
                    self.own(slot, param);
                }
            }
        }
        Ok(())
    }

    /// The closure object of a closure entry (the second incoming value): the entry owns it, and releases it when it
    /// leaves.
    fn bind_closure(&mut self) {
        let var = self.var(CLOSURE_SLOT, types::I64);
        let closure = self.incoming[1];
        self.b.def_var(var, closure);
        self.owned.push(CLOSURE_SLOT);
    }

    /// Copies the captured values of a lambda from its closure object into the slots its body reads (ADR 0011). Each
    /// copy is retained and owned by the entry, so an assignment to a captured variable in the body does not touch the
    /// object. A unit capture has no word (`lambda_value`).
    fn bind_captures(&mut self, function: &Function) -> Result<(), JitError> {
        let mut word = 0;
        for (slot, ty) in function.captures.iter().zip(&function.capture_tys) {
            let Some(t) = machine_type(ty, &self.file, &self.span)? else {
                continue;
            };
            let offset = (8 * (CLOSURE_ENV + word)) as i32;
            word += 1;
            let raw = self.b.ins().load(types::I64, MemFlagsData::trusted(), self.incoming[1], offset);
            let value = match t {
                t if t == types::I8 => self.b.ins().ireduce(types::I8, raw),
                t if t == types::F64 => self.b.ins().bitcast(types::F64, MemFlagsData::new(), raw),
                _ => raw,
            };
            let var = self.var(*slot, t);
            self.b.def_var(var, value);
            if counted(ty) {
                self.retain(raw);
            }
            self.own(*slot, ty);
        }
        Ok(())
    }

    /// Compiles the body of the function and finishes it.
    fn finish_body(self, body: &Expr) -> Result<(), JitError> {
        let mut this = self;
        let out = this.expr(body)?;
        this.finish(out);
        Ok(())
    }

    /// Leaves the function with the value `out` of its body (or diverged), emits the exits and finishes the builder.
    fn finish(mut self, out: Out) {
        match out {
            Out::Value(v) => self.jump_exit(Some(v)),
            Out::Unit => self.jump_exit(None),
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

    /// The Cranelift variable of local `slot` with machine type `t`. A slot holds values of one type at a time, so the
    /// variable is keyed by the type too.
    fn var(&mut self, slot: usize, t: types::Type) -> Variable {
        if let Some(var) = self.vars.get(&(slot, t)) {
            return *var;
        }
        let var = self.b.declare_var(t);
        self.vars.insert((slot, t), var);
        var
    }

    /// The value of `e` when it is a machine value: `None` when the control flow left before it.
    fn value(&mut self, e: &Expr) -> Result<Option<Value>, JitError> {
        match self.expr(e)? {
            Out::Value(v) => Ok(Some(v)),
            Out::Unit => unreachable!("sema checks that an operand has a value"),
            Out::Diverged => Ok(None),
        }
    }

    fn expr(&mut self, e: &Expr) -> Result<Out, JitError> {
        match &e.kind {
            ExprKind::Int(n) => Ok(Out::Value(self.b.ins().iconst(types::I64, *n))),
            ExprKind::Bool(v) => Ok(Out::Value(self.b.ins().iconst(types::I8, i64::from(*v)))),
            ExprKind::Float(x) | ExprKind::Length(x) => Ok(Out::Value(self.b.ins().f64const(*x))),
            ExprKind::Duration(n) => Ok(Out::Value(self.b.ins().iconst(types::I64, *n))),
            // A color is its RGBA bytes in the low 32 bits, the red byte lowest (ADR 0036).
            ExprKind::Color(rgba) => Ok(Out::Value(self.b.ins().iconst(types::I64, i64::from(u32::from_le_bytes(*rgba))))),
            ExprKind::Unit => Ok(Out::Unit),
            ExprKind::Local(slot) => self.local(*slot, e),
            ExprKind::Global(global) => self.global(*global, e),
            ExprKind::Call { callee, args, tail } => self.call(e, callee, args, *tail),
            ExprKind::LambdaInstance { instance, captures } => self.lambda_value(e, *instance, captures),
            ExprKind::Instance(instance) => self.function_value(*instance),
            ExprKind::Builtin(builtin) => self.builtin_value(e, *builtin),
            ExprKind::Native { native, args } => self.native_expr(e, *native, args),
            ExprKind::Str(parts) => self.string(parts),
            ExprKind::Neg(x) => self.neg(e, x),
            ExprKind::Not(x) => self.not(e, x),
            ExprKind::Binary { op, lhs, rhs } => self.binary(e, *op, lhs, rhs),
            ExprKind::If { cond, then, els } => self.if_(e, cond, then, els),
            ExprKind::Block { stmts, tail } => self.block(&e.span, stmts, tail.as_deref()),
            ExprKind::While { cond, body } => self.while_loop(cond, body),
            other => Err(self.unsupported(&describe(other), &e.span)),
        }
    }

    fn local(&mut self, slot: usize, e: &Expr) -> Result<Out, JitError> {
        match machine_type(&e.ty, &self.file, &e.span)? {
            None => Ok(Out::Unit),
            Some(t) => {
                let var = self.var(slot, t);
                let value = self.b.use_var(var);
                if counted(&e.ty) {
                    self.retain(value);
                }
                Ok(Out::Value(value))
            }
        }
    }

    /// Reads a top-level let from the globals array of the context (each global is one `i64`).
    fn global(&mut self, global: usize, e: &Expr) -> Result<Out, JitError> {
        if self.unit.mono.source_of(global).is_some() {
            return Err(self.unsupported("a read of a source (a service such as niri)", &e.span));
        }
        let Some(t) = machine_type(&e.ty, &self.file, &e.span)? else {
            return Ok(Out::Unit);
        };
        let offset = i32::try_from(global * 8).expect("a program has fewer globals than fit an i32 offset");
        let globals_offset = offset_of!(runtime::JitCtx<'static>, globals) as i32;
        let flags = MemFlagsData::trusted();
        let base = self.b.ins().load(self.unit.ptr, flags, self.ctx, globals_offset);
        let raw = self.b.ins().load(types::I64, flags, base, offset);
        let value = match t {
            types::I8 => self.b.ins().ireduce(types::I8, raw),
            types::F64 => self.b.ins().bitcast(types::F64, MemFlagsData::new(), raw),
            _ => raw,
        };
        if counted(&e.ty) {
            self.retain(value);
        }
        Ok(Out::Value(value))
    }

    fn call(&mut self, e: &Expr, callee: &Expr, args: &[Expr], tail: bool) -> Result<Out, JitError> {
        match &callee.kind {
            ExprKind::Instance(fid) => self.direct_call(e, *fid, args, tail),
            ExprKind::Builtin(Builtin::Print) => self.print(e, args),
            ExprKind::Builtin(builtin @ (Builtin::Int | Builtin::Float | Builtin::Px | Builtin::Ms)) => {
                self.conversion(e, *builtin, args)
            }
            ExprKind::Builtin(builtin) if runs_on_words(*builtin) => {
                let native = kachel_rt::natives::builtin_fn(*builtin).expect("a built-in on words has a native");
                let (params, ret) = builtin_signature(*builtin).expect("a built-in on words has a signature");
                self.native_call(e, native, &params, &ret, args)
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
        let mut values = vec![self.ctx];
        let mut arg_types = Vec::with_capacity(args.len());
        let mark = self.pending.len();
        for arg in args {
            arg_types.push(arg.ty.clone());
            match self.expr(arg)? {
                Out::Value(v) => {
                    self.hold(&arg.ty, v);
                    values.push(v);
                }
                Out::Unit => {}
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        let target = self.unit.callee(fid, &arg_types, &e.ty, &self.file, &e.span)?;
        // A local callee is referenced here, before the depth check, as it always was: the numbering of the references
        // in the CLIF of a dump follows this order.
        let callee_ref: Option<FuncRef> = match &target {
            Callee::Local(id) => Some(self.unit.module.declare_func_in_func(*id, self.b.func)),
            Callee::Cached(_) => None,
        };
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
        let too_deep = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, deeper, MAX_DEPTH as i64);
        self.trap_if(too_deep, "E0506", &format!("stack overflow (depth {MAX_DEPTH})"), span);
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
        match machine_type(&e.ty, &self.file, &e.span)? {
            None => Ok(Out::Unit),
            Some(_) => Ok(Out::Value(results[0])),
        }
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
        self.hold(&callee.ty, closure);
        let mut values = vec![self.ctx, closure];
        for arg in args {
            match self.expr(arg)? {
                Out::Value(v) => {
                    self.hold(&arg.ty, v);
                    values.push(v);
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
            self.tails.push(Tail::Closure(block, sig_ref));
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
        let mut words = Vec::with_capacity(captures.len());
        let mut env = Vec::with_capacity(captures.len());
        for (slot, ty) in captures.iter().zip(&function.capture_tys) {
            let Some(t) = machine_type(ty, &self.file, &e.span)? else {
                continue;
            };
            let var = self.var(*slot, t);
            let value = self.b.use_var(var);
            if counted(ty) {
                self.retain(value);
            }
            words.push(self.as_word(value));
            env.push((ty.clone(), vec![counted(ty)]));
        }
        let object = self.closure_new(mono.instances[instance].function as u64, env, &words, code)?;
        Ok(Out::Value(object))
    }

    /// A function item used as a value (ADR 0011: a top-level function is a closure with an empty environment): its
    /// closure object, whose entry is the item's wrapper.
    fn function_value(&mut self, instance: usize) -> Result<Out, JitError> {
        let mono = self.unit.mono;
        let code = self.unit.item_code(instance)?;
        let object = self.closure_new(mono.instances[instance].function as u64, Vec::new(), &[], code)?;
        Ok(Out::Value(object))
    }

    /// A built-in used as a value (ADR 0036, "Callbacks"): its closure object, whose entry is a wrapper for the type it is
    /// used at. A built-in that runs in the JIT as a native is supported; the others are not compiled yet. Its function
    /// word is `u64::MAX`, as a built-in has no function of the program.
    fn builtin_value(&mut self, e: &Expr, builtin: Builtin) -> Result<Out, JitError> {
        if !runs_on_words(builtin) {
            return Err(self.unsupported(&format!("the built-in `{}` used as a value", builtin.name()), &e.span));
        }
        let code = self.unit.builtin_code(builtin, &e.ty, &e.span)?;
        let object = self.closure_new(u64::MAX, Vec::new(), &[], code)?;
        Ok(Out::Value(object))
    }

    /// Makes a closure object with the environment `env` (one part per word of `words`, which the object owns), the code
    /// `code`, and `function` as its function id: `kachel_jit_closure_new` with the words in a stack slot.
    fn closure_new(&mut self, function: u64, env: Vec<kachel_rt::Part>, words: &[Value], code: ClosureCode) -> Result<Value, JitError> {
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
        self.loops.push((header, exit));
        let out = self.expr(body)?;
        self.loops.pop();
        match out {
            Out::Value(v) => {
                self.release_if_counted(&body.ty, v);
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

    /// `slot = value` for a `var`: the value replaces the one the slot holds, which a string releases.
    fn assign_slot(&mut self, slot: usize, value: &Expr, v: Value) -> Result<(), JitError> {
        let t = machine_type(&value.ty, &self.file, &value.span)?.expect("a value has a machine type");
        let var = self.var(slot, t);
        if counted(&value.ty) {
            let old = self.b.use_var(var);
            self.release_string(old);
            self.own(slot, &value.ty);
        }
        self.b.def_var(var, v);
        Ok(())
    }

    /// The zero of machine type `t`.
    fn zero(&mut self, t: types::Type) -> Value {
        if t == types::F64 {
            self.b.ins().f64const(0.0)
        } else {
            self.b.ins().iconst(t, 0)
        }
    }

    /// Returns a dummy result from the current function: a panic path has no value to give.
    fn return_dummy(&mut self) {
        self.release_pending();
        let dummy = self.ret.map(|t| self.zero(t));
        self.jump_exit(dummy);
    }

    /// Leaves the function with `value` (none for unit): a jump to the exit block, which releases the owned slots
    /// (`finish_exits`).
    fn jump_exit(&mut self, value: Option<Value>) {
        match value {
            Some(v) => {
                self.b.ins().jump(self.exit, &[BlockArg::Value(v)]);
            }
            None => {
                self.b.ins().jump(self.exit, &[]);
            }
        }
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
                Tail::Closure(block, sig) => {
                    self.b.switch_to_block(block);
                    let params = self.b.block_params(block).to_vec();
                    self.b.seal_block(block);
                    self.release_owned();
                    // The closure object is held by the block (its argument), so its code word can be read here.
                    let code = self.b.ins().load(self.unit.ptr, MemFlagsData::trusted(), params[1], (8 * CLOSURE_CODE) as i32);
                    self.b.ins().return_call_indirect(sig, code, &params);
                }
            }
        }
        self.b.switch_to_block(self.exit);
        let result = self.b.block_params(self.exit).first().copied();
        self.b.seal_block(self.exit);
        self.release_owned();
        match self.ret {
            Some(_) => {
                let value = result.expect("the exit block takes the result");
                self.b.ins().return_(&[value]);
            }
            None => {
                self.b.ins().return_(&[]);
            }
        }
    }

    /// Records that `slot` (of type `ty`) owns its object when the type is reference-counted (a string or a function).
    fn own(&mut self, slot: usize, ty: &Ty) {
        if counted(ty) && !self.owned.contains(&slot) {
            self.owned.push(slot);
        }
    }

    /// Releases the owned slots: a slot that was never assigned on the path holds 0, which releases nothing.
    fn release_owned(&mut self) {
        for slot in self.owned.clone() {
            let var = self.var(slot, types::I64);
            let value = self.b.use_var(var);
            self.release_string(value);
        }
    }

    /// Releases the strings that the expressions being compiled hold (the control flow leaves them behind).
    fn release_pending(&mut self) {
        for value in self.pending.clone() {
            self.release_string(value);
        }
    }

    /// Holds `value` of type `ty` as a temporary of the expression being compiled, if it is counted (`release_pending`).
    fn hold(&mut self, ty: &Ty, value: Value) {
        if counted(ty) {
            self.pending.push(value);
        }
    }

    /// Releases the string `value` (a reference the code owns); a null word releases nothing.
    fn release_string(&mut self, value: Value) {
        let release = self.unit.helper("kachel_jit_release", &[types::I64], None);
        let release = self.unit.module.declare_func_in_func(release, self.b.func);
        self.b.ins().call(release, &[value]);
    }

    /// `print(x)`: an int or a bool through its helper, any other one-word value through `print_word`, which shows it as
    /// the interpreter does.
    fn print(&mut self, e: &Expr, args: &[Expr]) -> Result<Out, JitError> {
        let [arg] = args else {
            unreachable!("sema checks the arity of print")
        };
        match machine_repr(&arg.ty) {
            Some(Some(_)) => {}
            _ => return Err(self.unsupported(&format!("`print` of a value of type {}", arg.ty), &e.span)),
        }
        let Some(value) = self.value(arg)? else {
            return Ok(Out::Diverged);
        };
        let (helper, call_args) = match unaliased(&arg.ty) {
            Ty::Int => (self.unit.print_int_fn, vec![self.ctx, value]),
            Ty::Bool => (self.unit.print_bool_fn, vec![self.ctx, value]),
            _ => {
                let bits = self.as_word(value);
                let info = self.info_of(&arg.ty);
                let ptr = self.unit.ptr;
                let id = self.unit.helper("kachel_jit_print_word", &[ptr, ptr, types::I64], None);
                (id, vec![self.ctx, info, bits])
            }
        };
        let print = self.unit.module.declare_func_in_func(helper, self.b.func);
        self.b.ins().call(print, &call_args);
        self.release_if_counted(&arg.ty, value);
        Ok(Out::Unit)
    }

    /// The interned type information of `ty`, as a constant pointer (it lives for the whole run).
    fn info_of(&mut self, ty: &Ty) -> Value {
        let info = kachel_rt::type_info(ty) as *const kachel_rt::TypeInfo as i64;
        self.b.ins().iconst(self.unit.ptr, info)
    }

    /// The word of a machine value: a float as its bits, a bool widened to 0 or 1.
    fn as_word(&mut self, value: Value) -> Value {
        match self.b.func.dfg.value_type(value) {
            t if t == types::F64 => self.b.ins().bitcast(types::I64, MemFlagsData::new(), value),
            t if t == types::I8 => self.b.ins().uextend(types::I64, value),
            _ => value,
        }
    }

    /// The conversions `int`, `float`, `px` and `ms` (ADR 0036 "Natives"): done inline, with the panics of the native
    /// (E0507 for `int` of NaN or of a value outside the range of int).
    fn conversion(&mut self, e: &Expr, builtin: Builtin, args: &[Expr]) -> Result<Out, JitError> {
        let [arg] = args else {
            unreachable!("sema checks the arity of {}", builtin.name())
        };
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
        Ok(Out::Value(out))
    }

    fn neg(&mut self, e: &Expr, x: &Expr) -> Result<Out, JitError> {
        let Some(value) = self.value(x)? else {
            return Ok(Out::Diverged);
        };
        match self.b.func.dfg.value_type(value) {
            t if t == types::F64 => Ok(Out::Value(self.b.ins().fneg(value))),
            t if t == types::I64 => {
                let zero = self.b.ins().iconst(types::I64, 0);
                let (negated, overflow) = self.b.ins().ssub_overflow(zero, value);
                self.trap_if(overflow, "E0501", "integer overflow", &e.span);
                Ok(Out::Value(negated))
            }
            _ => Err(self.unsupported(&format!("negation of a value of type {}", x.ty), &e.span)),
        }
    }

    fn not(&mut self, e: &Expr, x: &Expr) -> Result<Out, JitError> {
        self.expect_type(&x.ty, types::I8, "`not`", &e.span)?;
        let Some(value) = self.value(x)? else {
            return Ok(Out::Diverged);
        };
        Ok(Out::Value(self.b.ins().bxor_imm_u(value, 1)))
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
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let t = machine_type(&lhs.ty, &self.file, &e.span)?;
                if t != Some(types::I64) && t != Some(types::I8) && t != Some(types::F64) {
                    return Err(self.unsupported(&format!("the comparison `{op:?}` of a value of type {}", lhs.ty), &e.span));
                }
            }
            _ => {
                let t = machine_type(&lhs.ty, &self.file, &e.span)?;
                if t != Some(types::I64) && t != Some(types::F64) {
                    return Err(self.unsupported(&format!("the operator `{op:?}` on a value of type {}", lhs.ty), &e.span));
                }
            }
        }
        let mark = self.pending.len();
        let Some(l) = self.value(lhs)? else {
            return Ok(Out::Diverged);
        };
        self.hold(&lhs.ty, l);
        let Some(r) = self.value(rhs)? else {
            self.pending.truncate(mark);
            return Ok(Out::Diverged);
        };
        self.pending.truncate(mark);
        if unaliased(&lhs.ty) == &Ty::Str {
            return Ok(Out::Value(self.string_comparison(op, l, r)));
        }
        if self.b.func.dfg.value_type(l) == types::F64 {
            return Ok(Out::Value(self.float_binary(op, l, r)));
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
        Ok(Out::Value(result))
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
        Ok(Out::Value(self.b.block_params(merge)[0]))
    }

    fn if_(&mut self, e: &Expr, cond: &Expr, then: &Expr, els: &Expr) -> Result<Out, JitError> {
        let Some(condition) = self.value(cond)? else {
            return Ok(Out::Diverged);
        };
        let result = machine_type(&e.ty, &self.file, &e.span)?;
        let then_block = self.b.create_block();
        let else_block = self.b.create_block();
        let merge = self.b.create_block();
        if let Some(t) = result {
            self.b.append_block_param(merge, t);
        }
        self.b.ins().brif(condition, then_block, &[], else_block, &[]);

        let mut reached = false;
        for (block, branch) in [(then_block, then), (else_block, els)] {
            self.b.switch_to_block(block);
            match self.expr(branch)? {
                Out::Value(v) => {
                    self.b.ins().jump(merge, &[BlockArg::Value(v)]);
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
        Ok(match result {
            Some(_) => Out::Value(self.b.block_params(merge)[0]),
            None => Out::Unit,
        })
    }

    fn block(&mut self, span: &Span, stmts: &[Stmt], tail: Option<&Expr>) -> Result<Out, JitError> {
        for stmt in stmts {
            match stmt {
                Stmt::Let { slot, value } => match self.expr(value)? {
                    Out::Value(v) => {
                        let t = machine_type(&value.ty, &self.file, &value.span)?
                            .expect("a value has a machine type");
                        let var = self.var(*slot, t);
                        if counted(&value.ty) {
                            // The slot's previous string is released (a `let` in a loop runs again).
                            let old = self.b.use_var(var);
                            self.release_string(old);
                            self.own(*slot, &value.ty);
                        }
                        self.b.def_var(var, v);
                    }
                    Out::Unit => {}
                    Out::Diverged => return Ok(Out::Diverged),
                },
                Stmt::Expr(x) => match self.expr(x)? {
                    Out::Diverged => return Ok(Out::Diverged),
                    Out::Value(v) => self.release_if_counted(&x.ty, v),
                    Out::Unit => {}
                },
                Stmt::Return(x) => {
                    match self.expr(x)? {
                        Out::Value(v) => {
                            self.release_pending();
                            self.jump_exit(Some(v));
                        }
                        Out::Unit => {
                            self.release_pending();
                            self.jump_exit(None);
                        }
                        Out::Diverged => {}
                    }
                    return Ok(Out::Diverged);
                }
                Stmt::Assign { slot, value } => match self.expr(value)? {
                    Out::Value(v) => self.assign_slot(*slot, value, v)?,
                    Out::Unit => {}
                    Out::Diverged => return Ok(Out::Diverged),
                },
                Stmt::Break => {
                    let &(_, exit) = self.loops.last().expect("sema checks that break is in a loop");
                    self.release_pending();
                    self.b.ins().jump(exit, &[]);
                    return Ok(Out::Diverged);
                }
                Stmt::Continue => {
                    let &(header, _) = self.loops.last().expect("sema checks that continue is in a loop");
                    self.release_pending();
                    self.b.ins().jump(header, &[]);
                    return Ok(Out::Diverged);
                }
                other => return Err(self.unsupported(&describe_stmt(other), span)),
            }
        }
        match tail {
            Some(tail) => self.expr(tail),
            None => Ok(Out::Unit),
        }
    }

    /// A call of a native of the standard library (`std/math` and the float natives, `std/str`). Its signature is the one
    /// the call gives: the argument types as parameters and the type of the call as the result.
    fn native_expr(&mut self, e: &Expr, native: Native, args: &[Expr]) -> Result<Out, JitError> {
        match native {
            Native::Float(_) | Native::Math(_) | Native::Str(_) => {}
            _ => return Err(self.unsupported("a call of a standard library native (not compiled yet)", &e.span)),
        }
        let Some(function) = kachel_rt::natives::native_fn(native) else {
            return Err(self.unsupported("a call of a standard library native (not compiled yet)", &e.span));
        };
        let params: Vec<Ty> = args.iter().map(|a| a.ty.clone()).collect();
        self.native_call(e, function, &params, &e.ty, args)
    }

    /// Calls the native `native` with the argument values of `args`, following the native calling convention (ADR 0036):
    /// `sig_params` and `sig_ret` are the signature of the native, whose variables the call's types solve.
    fn native_call(&mut self, e: &Expr, native: NativeFn, sig_params: &[Ty], sig_ret: &Ty, args: &[Expr]) -> Result<Out, JitError> {
        let mut values = Vec::with_capacity(args.len());
        let mut arg_tys = Vec::with_capacity(args.len());
        let mark = self.pending.len();
        for arg in args {
            machine_type(&arg.ty, &self.file, &arg.span)?
                .ok_or_else(|| self.unsupported(&format!("a native with an argument of type {}", arg.ty), &arg.span))?;
            arg_tys.push(arg.ty.clone());
            match self.expr(arg)? {
                Out::Value(v) => {
                    self.hold(&arg.ty, v);
                    values.push(v);
                }
                Out::Unit => unreachable!("sema checks that a native's argument has a value"),
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        self.pending.truncate(mark);
        self.native_values(&e.span, &e.ty, native, sig_params, sig_ret, &values, &arg_tys)
    }

    /// The call of a native with argument values (`native_call` after the arguments are evaluated). The result is owned
    /// by the caller; the arguments are borrowed by the native, so the owned ones (strings) are released after the call,
    /// on the panic path too. The native's panic becomes the pending panic at `span` (`kachel_jit_native_panic`), as the
    /// interpreter reports it (`Machine::fail`). `ret_ty` is the type of the call.
    #[allow(clippy::too_many_arguments)]
    fn native_values(
        &mut self,
        span: &Span,
        ret_ty: &Ty,
        native: NativeFn,
        sig_params: &[Ty],
        sig_ret: &Ty,
        values: &[Value],
        arg_tys: &[Ty],
    ) -> Result<Out, JitError> {
        let ret = machine_type(ret_ty, &self.file, span)?;
        let type_args = native_type_args(sig_params, sig_ret, arg_tys, ret_ty).into_boxed_slice();
        let type_args_ptr = type_args.as_ptr() as i64;
        self.unit.tables.type_args.push(type_args);

        // The argument words, then the result, in stack slots of the calling function.
        let args_slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            (8 * values.len().max(1)) as u32,
            3,
        ));
        let ptr = self.unit.ptr;
        for (i, value) in values.iter().enumerate() {
            let word = self.as_word(*value);
            self.b.ins().stack_store(ptr, word, args_slot, (8 * i) as i32);
        }
        let ret_slot = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));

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
        for (value, ty) in values.iter().zip(arg_tys) {
            self.release_if_counted(ty, *value);
        }
        let failed = self.b.ins().icmp_imm_s(IntCC::NotEqual, code, 0);
        self.native_panic_if(failed, span);

        let Some(t) = ret else {
            return Ok(Out::Unit);
        };
        let raw = self.b.ins().stack_load(ptr, types::I64, ret_slot, 0);
        let value = match t {
            t if t == types::I8 => self.b.ins().ireduce(types::I8, raw),
            t if t == types::F64 => self.b.ins().bitcast(types::F64, MemFlagsData::new(), raw),
            _ => raw,
        };
        Ok(Out::Value(value))
    }

    /// Releases the value `value` of type `ty` when it is counted (the one reference the expression owns).
    fn release_if_counted(&mut self, ty: &Ty, value: Value) {
        if counted(ty) {
            self.release_string(value);
        }
    }

    /// A string literal: its object is made now and owned by the tables; the value is a new reference to it.
    fn literal(&mut self, text: &str) -> Value {
        let object = kachel_rt::str_new(text);
        self.unit.tables.literals.push(object);
        let value = self.b.ins().iconst(types::I64, object as i64);
        self.retain(value);
        value
    }

    /// Adds a reference to the string `value` (a new owned value of the same string).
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
            return Ok(Out::Value(self.literal(&text)));
        }
        let mark = self.pending.len();
        let mut accumulated: Option<Value> = None;
        for part in parts {
            if let Some(left) = accumulated {
                self.pending.push(left);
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
                    let Some(value) = self.value(x)? else {
                        self.pending.truncate(mark);
                        return Ok(Out::Diverged);
                    };
                    self.show(x, value)?
                }
            };
            self.pending.truncate(mark);
            accumulated = Some(match accumulated {
                None => piece,
                Some(left) => self.concat_values(left, piece),
            });
        }
        Ok(Out::Value(match accumulated {
            Some(value) => value,
            None => self.literal(""),
        }))
    }

    /// `show` of the value `value` of the type of `x`: a new string, and `value` is released.
    fn show(&mut self, x: &Expr, value: Value) -> Result<Value, JitError> {
        let (params, ret) = builtin_signature(Builtin::Show).expect("show has a signature");
        let native = kachel_rt::natives::builtin_fn(Builtin::Show).expect("show is a native");
        let arg_tys = [x.ty.clone()];
        match self.native_values(&x.span, &Ty::Str, native, &params, &ret, &[value], &arg_tys)? {
            Out::Value(v) => Ok(v),
            Out::Unit | Out::Diverged => unreachable!("show returns a string"),
        }
    }

    /// The concatenation of two owned strings: a new string; both are released.
    fn concat_values(&mut self, left: Value, right: Value) -> Value {
        let ptr = self.unit.ptr;
        let id = self.unit.helper("kachel_jit_concat", &[types::I64, types::I64], Some(types::I64));
        let concat = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(concat, &[left, right]);
        let joined = self.b.inst_results(inst)[0];
        let _ = ptr;
        self.release_if_counted(&Ty::Str, left);
        self.release_if_counted(&Ty::Str, right);
        joined
    }

    /// `l .. r` on two strings (both owned).
    fn concat(&mut self, lhs: &Expr, rhs: &Expr) -> Result<Out, JitError> {
        let mark = self.pending.len();
        let Some(l) = self.value(lhs)? else {
            return Ok(Out::Diverged);
        };
        self.hold(&lhs.ty, l);
        let Some(r) = self.value(rhs)? else {
            self.pending.truncate(mark);
            return Ok(Out::Diverged);
        };
        self.pending.truncate(mark);
        Ok(Out::Value(self.concat_values(l, r)))
    }

    /// A comparison of two strings (both owned, released here): `==` and `!=` by `value_ops::eq`, the others by the order of
    /// `value_ops::order` (bytes of the text, SPEC 6.5), as the interpreter compares them.
    fn string_comparison(&mut self, op: BinOp, l: Value, r: Value) -> Value {
        let info = self.info_of(&Ty::Str);
        let result = match op {
            BinOp::Eq | BinOp::Ne => {
                let id = self.unit.helper("kachel_jit_equal", &[self.unit.ptr, types::I64, types::I64], Some(types::I8));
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
                let id = self.unit.helper("kachel_jit_order", &[self.unit.ptr, types::I64, types::I64], Some(types::I8));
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
        self.release_if_counted(&Ty::Str, l);
        self.release_if_counted(&Ty::Str, r);
        result
    }

    /// `trap_if` for the panic of a native call: the native has recorded its panic, which becomes the pending one.
    fn native_panic_if(&mut self, flag: Value, span: &Span) {
        let panic_block = self.b.create_block();
        self.b.set_cold_block(panic_block);
        let cont = self.b.create_block();
        self.b.ins().brif(flag, panic_block, &[], cont, &[]);

        self.b.switch_to_block(panic_block);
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

        self.b.switch_to_block(cont);
    }

    /// Branches to a cold block when `flag` is set: the block records the panic of a new site and returns. Continues in
    /// the block after the check.
    fn trap_if(&mut self, flag: Value, code: &'static str, message: &str, span: &Span) {
        let panic_block = self.b.create_block();
        self.b.set_cold_block(panic_block);
        let cont = self.b.create_block();
        self.b.ins().brif(flag, panic_block, &[], cont, &[]);

        self.b.switch_to_block(panic_block);
        let site = self.unit.tables.sites.len() as u32;
        self.unit.tables.sites.push(PanicSite {
            code,
            message: message.to_string(),
            function: self.name.clone(),
            file: self.file.clone(),
            span: *span,
        });
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let panic = self.unit.module.declare_func_in_func(self.unit.panic_fn, self.b.func);
        self.b.ins().call(panic, &[self.ctx, site_id]);
        self.return_dummy();

        self.b.switch_to_block(cont);
    }
}

/// The type behind any aliases.
fn unaliased(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => unaliased(ty),
        other => other,
    }
}

/// Whether a value of the type is a reference-counted object, which the code retains and releases: a string, or a
/// function value (a closure object, ADR 0036). Behind any aliases.
fn counted(ty: &Ty) -> bool {
    matches!(unaliased(ty), Ty::Str | Ty::Fn(..))
}

/// The parameter and result types of a function type (a closure's or a function item's), behind any aliases.
fn fn_type(ty: &Ty, file: &str, span: &Span) -> Result<(Vec<Ty>, Ty), JitError> {
    match unaliased(ty) {
        Ty::Fn(params, ret) => Ok((params.clone(), (**ret).clone())),
        other => Err(unsupported(format!("a value of type {other}, not a function"), file, span)),
    }
}

/// The machine type of a Kachel type, or `None` for a type that is not compiled yet. The inner `None` is unit.
fn machine_repr(ty: &Ty) -> Option<Option<types::Type>> {
    match ty {
        Ty::Int | Ty::Duration | Ty::Time | Ty::Color | Ty::Str => Some(Some(types::I64)),
        // A function value is its closure object: one word, the pointer.
        Ty::Fn(..) => Some(Some(types::I64)),
        Ty::Float | Ty::Length => Some(Some(types::F64)),
        Ty::Bool => Some(Some(types::I8)),
        Ty::Unit => Some(None),
        Ty::Alias { ty, .. } => machine_repr(ty),
        _ => None,
    }
}

/// The machine type of a Kachel type: `None` for unit, and an error for a type the JIT does not compile yet.
fn machine_type(ty: &Ty, file: &str, span: &Span) -> Result<Option<types::Type>, JitError> {
    match machine_repr(ty) {
        Some(t) => Ok(t),
        None => Err(unsupported(format!("a value of type {ty}"), file, span)),
    }
}

fn unsupported(what: String, file: &str, span: &Span) -> JitError {
    JitError::Unsupported {
        what,
        file: file.to_string(),
        span: *span,
    }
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
        ExprKind::JsonDecode { .. } => "`json.decode`",
        ExprKind::Match { .. } => "`match`",
        ExprKind::Element { .. } | ExprKind::Children(_) => "an element",
        ExprKind::Signal(_) => "a signal",
        ExprKind::NewState { .. } => "`state`",
        ExprKind::NewDerived { .. } => "`derived`",
        _ => "this expression",
    };
    name.to_string()
}

fn describe_stmt(stmt: &Stmt) -> String {
    match stmt {
        Stmt::Assign { .. } => "an assignment to a variable",
        Stmt::WriteState { .. } => "a write of a state",
        Stmt::Update { .. } => "an update of a place",
        Stmt::Break => "`break`",
        Stmt::Continue => "`continue`",
        Stmt::Let { .. } | Stmt::Expr(_) | Stmt::Return(_) => "this statement",
    }
    .to_string()
}
