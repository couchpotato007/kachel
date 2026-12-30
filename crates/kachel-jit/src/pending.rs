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
    /// The compile was refused, or its thread panicked or could not start (E0026, an internal error).
    Failed(JitError),
}

/// The result of a `Pending`: its outcome, and the cache of the compile, which comes back in every case (a fresh one
/// after a panic). `live` is the number of live objects the thread made; `take` adds them to the taking thread.
pub struct Finished {
    pub outcome: Outcome,
    pub cache: JitCache,
    live: usize,
}

/// A value that crosses to or from the compile thread. Only the types named by the `unsafe impl`s below cross, and each
/// impl states why its type may.
struct Carried<T>(T);

impl<T> Carried<T> {
    /// Takes the value out. A method, not the field: edition 2021 would capture the field alone in a closure.
    fn into_inner(self) -> T {
        self.0
    }
}

// SAFETY: a `JitCache` is moved into the compile thread at the start and comes back with the result; nothing else holds
// it meanwhile. `spawn` is given only a cache that no `Compiled` shares (`start` checks it: the `Rc`s have a count of 1),
// so no `Rc` is shared with another thread. The starting thread reads the cache only after `join`, which waits for the
// end of the compile thread. The thread-locals of the compile (the type table, the instance table, the closure list,
// `CANCEL`) are never read by the starting thread: what comes back is the outcome, the cache and the number `live`.
unsafe impl Send for Carried<JitCache> {}

// SAFETY: a `Finished` is made on the compile thread and moved to the starting thread by `join`, after the thread has
// ended. Its `Compiled` and cache hold `Rc`s that were created for this compile; the thread has ended, so none is used
// concurrently, and the `Rc` counts are changed only by the thread that owns the value at that moment.
unsafe impl Send for Carried<Finished> {}

/// A compile on a thread (ADR 0110, #277). Dropping it cancels the compile and waits for the thread.
pub struct Pending {
    work: Option<Work>,
    cancel: Arc<AtomicBool>,
    /// Set by the thread before it calls `wake`, and by the guard `Done` when the thread unwinds. `ready` reads it.
    done: Arc<AtomicBool>,
}

/// What a `Pending` waits for: the thread, or a result that was known when it was made (the thread could not start).
enum Work {
    Thread(JoinHandle<Carried<Finished>>),
    Unstarted(Box<Finished>),
}

/// Sets `done` when it is dropped, so that `ready` is true also when the thread unwinds before it set `done` itself.
struct Done(Arc<AtomicBool>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// `start` with the cancel flag and the stack size given: a flag that is set already cancels the compile before its first
/// function. A thread that cannot start gives an `Outcome::Failed` result, and `ready` is true at once. `awaited`: the caller
/// waits for the result, so the thread keeps the priority of the caller.
pub(crate) fn spawn(
    program: Arc<Program>,
    entries: Vec<FnId>,
    cache: JitCache,
    wake: Box<dyn Fn() + Send>,
    cancel: Arc<AtomicBool>,
    stack: usize,
    awaited: bool,
) -> Pending {
    let flag = Arc::clone(&cancel);
    let done = Arc::new(AtomicBool::new(false));
    let thread_done = Arc::clone(&done);
    let work = Carried(cache);
    let handle = std::thread::Builder::new().stack_size(stack).spawn(move || {
        let guard = Done(thread_done);
        let mut cache = work.into_inner();
        CANCEL.with(|c| *c.borrow_mut() = Some(Arc::clone(&flag)));
        if !awaited {
            lower_priority();
        }
        let outcome = match catch_unwind(AssertUnwindSafe(|| compile_here(&program, &entries, &mut cache))) {
            Ok(outcome) => outcome,
            Err(payload) => {
                cache = JitCache::default();
                Outcome::Failed(panic_error(payload))
            }
        };
        let live = kachel_rt::give_up_live();
        CANCEL.with(|c| *c.borrow_mut() = None);
        // `done` is set before `wake`, so that a loop that wakes at once sees `ready`.
        guard.0.store(true, Ordering::Release);
        wake();
        Carried(Finished { outcome, cache, live })
    });
    match handle {
        Ok(handle) => Pending { work: Some(Work::Thread(handle)), cancel, done },
        Err(error) => {
            let text = format!("the compile of a running shell could not start its thread: {error}");
            let finished =
                Finished { outcome: Outcome::Failed(internal_error(text)), cache: JitCache::default(), live: 0 };
            done.store(true, Ordering::Release);
            Pending { work: Some(Work::Unstarted(Box::new(finished))), cancel, done }
        }
    }
}

/// The compile itself, on the thread: the initializers and the entries are compiled (see `monomorphize_all_lets`).
fn compile_here(program: &Program, entries: &[FnId], cache: &mut JitCache) -> Outcome {
    // The test-only fault `KACHEL_JIT_FAULT=panic_compile` (see `Compiled::compile_in`): the compile panics, as a bug would.
    if std::env::var("KACHEL_JIT_FAULT").is_ok_and(|fault| fault == "panic_compile") {
        panic!("KACHEL_JIT_FAULT=panic_compile: the compile panics on purpose");
    }
    let mono = monomorphize_all_lets(program, entries);
    match Compiled::compile_session_with_table(&mono, cache) {
        Ok(compiled) => Outcome::Compiled(compiled),
        Err(JitError::Cancelled) => Outcome::Cancelled,
        Err(error) => Outcome::Failed(error),
    }
}

/// An internal error with the code E0026, as the JIT's own bugs are reported.
pub(crate) fn internal_panic(message: String) -> Panic {
    Panic { code: "E0026", message, file: String::new(), span: span_of("", 0..0), stack: Vec::new() }
}

fn internal_error(message: String) -> JitError {
    JitError::Panic(internal_panic(message))
}

/// The error of a panic of the compile thread.
fn panic_error(payload: Box<dyn Any + Send>) -> JitError {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".to_string());
    internal_error(format!("the compile of a running shell panicked: {text}"))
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

/// The result of a `Pending` whose work was taken twice: not reachable through the API, reported as an internal error.
fn taken_twice() -> Finished {
    Finished {
        outcome: Outcome::Failed(internal_error("a pending compile was taken twice".to_string())),
        cache: JitCache::default(),
        live: 0,
    }
}

impl Pending {
    /// Starts the compile of `entries` of `program` on a thread, with `cache`. `wake` runs on the thread when the compile is
    /// over, so that the shell's loop looks at `ready` (a thread-safe wake, e.g. the one of its workers).
    ///
    /// Only an unshared cache may be given: a cache of an earlier generation whose `Compiled` is still alive shares its `Rc`s
    /// with that program, and the thread would change counts that the starting thread reads. Dropping the `Compiled` first
    /// makes the cache unshared.
    ///
    /// A shared cache is refused at once (`Outcome::Failed`, E0026, in every build), and it comes back with the result.
    pub fn start(program: Arc<Program>, entries: Vec<FnId>, cache: JitCache, wake: Box<dyn Fn() + Send>) -> Pending {
        Pending::start_with(program, entries, cache, wake, false)
    }

    /// `start` for a caller that waits for the result: the thread keeps the caller's priority. At nice 10 the caller would
    /// wait ten times as long beside busy processes (the first answer of the sample bar took 60 s beside five of them).
    pub fn start_awaited(
        program: Arc<Program>,
        entries: Vec<FnId>,
        cache: JitCache,
        wake: Box<dyn Fn() + Send>,
    ) -> Pending {
        Pending::start_with(program, entries, cache, wake, true)
    }

    fn start_with(
        program: Arc<Program>,
        entries: Vec<FnId>,
        cache: JitCache,
        wake: Box<dyn Fn() + Send>,
        awaited: bool,
    ) -> Pending {
        if !cache.is_unshared() {
            let text = "a shared cache may not go to a compile on a thread".to_string();
            let finished = Finished { outcome: Outcome::Failed(internal_error(text)), cache, live: 0 };
            return Pending {
                work: Some(Work::Unstarted(Box::new(finished))),
                cancel: Arc::new(AtomicBool::new(false)),
                done: Arc::new(AtomicBool::new(true)),
            };
        }
        spawn(program, entries, cache, wake, Arc::new(AtomicBool::new(false)), crate::PROGRAM_STACK, awaited)
    }

    /// Whether the compile is over: its result can be taken without waiting. The wake runs after this is set.
    pub fn ready(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    /// Asks the compile to stop before its next function. The result is then `Outcome::Cancelled`.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Waits for the compile and returns its result.
    pub fn take(mut self) -> Finished {
        match self.work.take() {
            Some(Work::Thread(handle)) => join(handle),
            Some(Work::Unstarted(finished)) => *finished,
            None => taken_twice(),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(Work::Thread(handle)) = self.work.take() {
            self.cancel.store(true, Ordering::SeqCst);
            drop(join(handle));
        }
    }
}
