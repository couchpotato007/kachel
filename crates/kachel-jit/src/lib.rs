//! The Cranelift JIT of Kachel (ADR 0035, ADR 0039). It compiles the typed IR of `kachel_ir::Program` to machine code
//! and runs it. Programs or constructs outside the supported subset are refused with `JitError::Unsupported` before
//! anything runs.

use kachel_diag::Span;
use kachel_ir::{FnId, Panic, Program};
use std::io::Write;

/// Why the JIT did not run a program: a runtime panic of the program, or a construct it does not compile yet.
#[derive(Debug)]
pub enum JitError {
    Panic(Panic),
    Unsupported { what: String, file: String, span: Span },
}

/// Runs `main` of the program, after the initializers of its top-level lets (the JIT counterpart of `kachel_ir::run`).
pub fn run(program: &Program, out: &mut dyn Write) -> Result<(), JitError> {
    let Some(main) = program.main else {
        return Ok(());
    };
    run_entry(program, main, out)
}

/// Runs `entry` (a test function) after the initializers of the top-level lets.
pub fn run_entry(program: &Program, entry: FnId, out: &mut dyn Write) -> Result<(), JitError> {
    let compiled = Compiled::compile(program, &[entry])?;
    compiled.run(entry, out).map_err(JitError::Panic)
}

/// The compiled program: every function reached from the initializers and the given entries.
pub struct Compiled {
    _private: (),
}

impl Compiled {
    /// Compiles everything reached from the initializers and `entries`. Nothing runs here.
    pub fn compile(program: &Program, entries: &[FnId]) -> Result<Compiled, JitError> {
        let _ = (program, entries);
        Err(JitError::Unsupported {
            what: "every construct (the JIT has no lowering yet)".into(),
            file: String::new(),
            span: kachel_diag::span_of("", 0..0),
        })
    }

    /// Runs the initializers, then `entry`, writing the program output to `out`.
    pub fn run(&self, entry: FnId, out: &mut dyn Write) -> Result<(), Panic> {
        let _ = (entry, out);
        unreachable!("compile never returns a value yet")
    }
}
