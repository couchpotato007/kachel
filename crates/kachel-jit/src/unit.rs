//! A code unit (ADR 0053, point 6): the machine code of one compilation, and what the code needs to stay valid.
//!
//! A unit owns the module of its compilation and frees the module's memory when the last `Arc` of the unit goes. The
//! holders are the cache entries of its functions, the `Compiled` values that were compiled with it, the units that call
//! its code (`deps`), and the closures of a carried state (pins, `kachel_rt::closure_pin`).

use std::collections::HashSet;
use std::sync::Arc;

use cranelift_jit::JITModule;

pub(crate) struct CodeUnit {
    /// The module that owns the code. Taken and freed in `Drop`.
    module: Option<JITModule>,
    /// The addresses of the closure entries and adapters the module defines: a closure object names its code by one.
    closures: HashSet<usize>,
    /// The first word of each global the code was compiled with (`GlobalLayout::base`): the code reads them there.
    pub(crate) globals: Vec<usize>,
    /// Whether the code calls the interpreter (an interpreter call site, ADR 0050), itself or through a dependency.
    pub(crate) interp: bool,
    /// The units whose code this one calls. They are kept alive as long as this unit is.
    _deps: Vec<Arc<CodeUnit>>,
}

// SAFETY: a unit's code is never written after it is finalised, and the module is touched only by `Drop`, which runs once,
// when no `Arc` of the unit is left. The fields are plain data: the addresses, the globals layout and the other units.
unsafe impl Send for CodeUnit {}
// SAFETY: as for `Send`: shared references only read the addresses, the layout and the flag.
unsafe impl Sync for CodeUnit {}

impl CodeUnit {
    pub(crate) fn new(
        module: JITModule,
        closures: Vec<usize>,
        globals: Vec<usize>,
        interp: bool,
        deps: Vec<Arc<CodeUnit>>,
    ) -> CodeUnit {
        CodeUnit {
            module: Some(module),
            closures: closures.into_iter().collect(),
            globals,
            interp,
            _deps: deps,
        }
    }

    /// Whether the code at `address` is a closure entry or adapter of this unit.
    pub(crate) fn defines_closure(&self, address: usize) -> bool {
        self.closures.contains(&address)
    }
}

impl Drop for CodeUnit {
    fn drop(&mut self) {
        if let Some(module) = self.module.take() {
            // SAFETY: the unit is dropped when no `Arc` of it is left: no cache entry, no `Compiled`, no pin and no unit
            // that calls it, so none of its functions is running or can be called again.
            unsafe { module.free_memory() };
        }
    }
}
