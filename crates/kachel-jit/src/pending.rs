//! The compile of a running shell on a thread (ADR 0110, #277): a `Pending` compiles a program in the background while the
//! shell goes on with the interpreter, and the shell takes the result when it is ready.

use crate::{Compiled, JitCache, JitError};
use kachel_diag::span_of;
use kachel_ir::{monomorphize_all_lets, FnId, Panic, Program};
use std::any::Any;
use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

thread_local! {
    /// The cancel flag of the compile that runs on this thread (see `cancelled`).
    static CANCEL: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// Whether the compile on this thread was cancelled. The compile looks at it between two functions.
pub(crate) fn cancelled() -> bool {
    CANCEL.with(|c| c.borrow().as_ref().is_some_and(|flag| flag.load(Ordering::SeqCst)))
}

/// Lowers the priority of the calling thread to nice 10. Only this thread is lowered: the id is its own thread id.
pub(crate) fn lower_priority() {
    // SAFETY: `gettid` takes no arguments and cannot fail; `setpriority` on a thread id changes that thread only.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
}

/// What a compile on a thread gives back.
pub enum Outcome {
    Compiled(Compiled),
    /// The compile was cancelled, by `Pending::cancel` or by dropping the `Pending`; nothing of it is used.
    Cancelled,
    /// The compile was refused, or its thread panicked (E0026, an internal error).
    Failed(JitError),
}

/// The result of a `Pending`: its outcome, and the cache of the compile, which comes back in every case (a fresh one
/// after a panic). `live` is the number of live objects the thread made; `take` adds them to the taking thread.
pub struct Finished {
    pub outcome: Outcome,
    pub cache: JitCache,
    live: usize,
}

/// What the thread hands back to the thread that started it.
struct Carried<T>(T);

// SAFETY: a `Carried` value is moved into the compile thread at the start, and it is used there only: the compile thread
// is the only one that touches its contents until it ends. The starting thread gets the contents back from `join`, which
// waits for the end of the thread, so no two threads use them at once. The contents are the `JitCache` (whose `Rc`s
// nothing else refers to, as it is created for this compile and moved whole) and the `Finished` of the compile (whose `Rc`s
// are clones of the cache's, and come back with it). The other values that cross are `Arc<Program>` (`Send` and `Sync`),
// the entries (plain numbers) and the `wake` callback (`Send`). The thread-locals of the compile (the type table, the
// instance table, the closure list) are not read by the starting thread, and a `Pending` takes no value from them.
unsafe impl<T> Send for Carried<T> {}

/// A compile on a thread (ADR 0110, #277). Dropping it cancels the compile and waits for the thread.
pub struct Pending {
    handle: Option<JoinHandle<Carried<Finished>>>,
    cancel: Arc<AtomicBool>,
}

/// `start` with the cancel flag given: a flag that is set already cancels the compile before its first function.
pub(crate) fn spawn(
    program: Arc<Program>,
    entries: Vec<FnId>,
    cache: JitCache,
    wake: Box<dyn Fn() + Send>,
    cancel: Arc<AtomicBool>,
) -> Pending {
    let flag = Arc::clone(&cancel);
    let work = Carried((program, entries, cache, wake));
    let handle = std::thread::Builder::new()
        .stack_size(crate::PROGRAM_STACK)
        .spawn(move || {
            // The whole `Carried` is moved, not its fields: edition 2021 would capture the fields, which are not `Send`.
            let work = work;
            let Carried((program, entries, cache, wake)) = work;
            CANCEL.with(|c| *c.borrow_mut() = Some(Arc::clone(&flag)));
            lower_priority();
            let mut cache = cache;
            let outcome = match catch_unwind(AssertUnwindSafe(|| compile_here(&program, &entries, &mut cache))) {
                Ok(outcome) => outcome,
                Err(payload) => {
                    cache = JitCache::default();
                    Outcome::Failed(panic_error(payload))
                }
            };
            let live = kachel_rt::give_up_live();
            CANCEL.with(|c| *c.borrow_mut() = None);
            wake();
            Carried(Finished { outcome, cache, live })
        })
        .expect("the compile thread starts");
    Pending { handle: Some(handle), cancel }
}

/// The compile itself, on the thread: the initializers and the entries are compiled (see `monomorphize_all_lets`).
fn compile_here(program: &Program, entries: &[FnId], cache: &mut JitCache) -> Outcome {
    let mono = monomorphize_all_lets(program, entries);
    match Compiled::compile_session_with_table(&mono, cache) {
        Ok(compiled) => Outcome::Compiled(compiled),
        Err(JitError::Cancelled) => Outcome::Cancelled,
        Err(error) => Outcome::Failed(error),
    }
}

/// The error of a panic of the compile thread: an internal error with the code E0026, as the JIT's own bugs are reported.
fn panic_error(payload: Box<dyn Any + Send>) -> JitError {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".to_string());
    JitError::Panic(Panic {
        code: "E0026",
        message: format!("the compile of a running shell panicked: {text}"),
        file: String::new(),
        span: span_of("", 0..0),
        stack: Vec::new(),
    })
}

/// Joins the thread and takes over the live objects it made.
fn join(handle: JoinHandle<Carried<Finished>>) -> Finished {
    match handle.join() {
        Ok(Carried(finished)) => {
            kachel_rt::take_over_live(finished.live);
            finished
        }
        Err(payload) => {
            Finished { outcome: Outcome::Failed(panic_error(payload)), cache: JitCache::default(), live: 0 }
        }
    }
}

impl Pending {
    /// Starts the compile of `entries` of `program` on a thread, with `cache`. `wake` runs on the thread when the compile is
    /// over, so that the shell's loop looks at `ready` (a thread-safe wake, e.g. the one of its workers).
    pub fn start(program: Arc<Program>, entries: Vec<FnId>, cache: JitCache, wake: Box<dyn Fn() + Send>) -> Pending {
        spawn(program, entries, cache, wake, Arc::new(AtomicBool::new(false)))
    }

    /// Whether the compile is over: its result can be taken without waiting.
    pub fn ready(&self) -> bool {
        self.handle.as_ref().is_some_and(|handle| handle.is_finished())
    }

    /// Asks the compile to stop before its next function. The result is then `Outcome::Cancelled`.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Waits for the compile and returns its result.
    pub fn take(mut self) -> Finished {
        let handle = self.handle.take().expect("a pending compile has its thread until it is taken");
        join(handle)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.cancel.store(true, Ordering::SeqCst);
            drop(join(handle));
        }
    }
}
