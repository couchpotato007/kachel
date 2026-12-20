//! The signal nodes of a program (SPEC 10.2, ADR 0036 "Signals and UI", ADR 0049): what a `state`, a `derived` value, a
//! tracked read, a write and an untracked read do to the signals of a session. The interpreter and the JIT both call
//! these functions, so the two backends cannot differ on them. Each backend supplies its own `Host`: the code that runs
//! the thunks of the signals (the interpreter, or the JIT through its context), and the frames of a panic in them.

use crate::interp::{Panic, SessionState};
use crate::signal::{self, EqFn, Host, NodeId, Signals};
use crate::Owned;
use kachel_diag::Span;
use std::rc::Rc;

/// The equality that cuts off a memo or a binding whose new value equals the old one.
pub fn value_eq() -> EqFn<Owned> {
    Rc::new(|a: &Owned, b: &Owned| a == b)
}

/// `state x = value`: a new cell holding `value`. The caller logs it as made (`SessionState::log_made`), with its
/// declaration. Gives the handle of the cell, as a value of `Ty::Signal`.
pub fn new_state(signals: &Signals<Owned, Panic>, value: Owned) -> NodeId {
    signals.cell(value)
}

/// `derived x = value`: a memo of the closure `thunk`, computed now by `host` as a computation of `owner` (the scope
/// that owns it). A failure of the thunk is kept as the outcome of the memo, and read as a panic. Gives the handle of
/// the memo.
pub fn new_derived(
    signals: &Signals<Owned, Panic>,
    owner: usize,
    host: &mut dyn Host<Owned, Panic>,
    thunk: Owned,
    span: Span,
) -> NodeId {
    signals.memo(host, span, Some(value_eq()), move |_sig, cx| cx.run_thunk_in(owner, &thunk, span))
}

/// A tracked read of the signal `id`: a computation that reads it depends on it (`Signals::read`). A stale memo is
/// brought up to date first, through `host`.
pub fn read(signals: &Signals<Owned, Panic>, host: &mut dyn Host<Owned, Panic>, id: NodeId) -> Result<Owned, Panic> {
    signals.read(host, id)
}

/// An untracked read of the signal `id`: as `read`, without becoming a dependency (`Signals::read_untracked`).
pub fn read_untracked(signals: &Signals<Owned, Panic>, host: &mut dyn Host<Owned, Panic>, id: NodeId) -> Result<Owned, Panic> {
    signals.read_untracked(host, id)
}

/// `state x = value` written by a statement (`Stmt::WriteState`): the cell `id` gets `value`. A write inside a binding or
/// a `derived` value is E0510. Gives the code and the message of that panic; the backend reports it at `span`, in its
/// current function.
pub fn write_state(signals: &Signals<Owned, Panic>, id: NodeId, value: Owned, name: &str, span: Span) -> Result<(), (&'static str, String)> {
    if let Err(forbidden) = signal::forbid_in_computation(&format!("state {name}"), span) {
        let at = forbidden.origin.start;
        return Err((
            "E0510",
            format!("state `{name}` is written in a binding or derived value, computed at {}:{}", at.line, at.col),
        ));
    }
    signals.write(id, value);
    Ok(())
}

impl SessionState {
    /// A handle to the signal runtime of the session (the runtime is shared: a clone reaches the same signals).
    pub fn signals(&self) -> Signals<Owned, Panic> {
        self.signals.clone()
    }

    /// The scope that owns the signals made now (see `replace_owner`).
    pub fn owner(&self) -> usize {
        self.owner
    }

    /// Logs a signal made by program code, with its declaration if it is a `state` or `derived` value, so that the UI
    /// can take the signals a closure made and its scope can release them.
    pub fn log_made(&mut self, id: NodeId, declared: Option<crate::Declared>) {
        self.made.push((id, declared));
    }
}
