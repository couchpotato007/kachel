//! The D-Bus service of `kachel/dbus` (ADR 0102, #262): the calls that programs make, each open until its answer or its
//! limit, and the backend that sends them. A call is checked before the backend sees it (`value::check_call`), so every
//! backend refuses the same. Each call is answered exactly once: by its answer, or by its limit, whichever comes first;
//! a later answer is dropped.

pub mod fake;
pub mod follow;
pub mod hint;
pub(crate) mod nmcli;
pub mod real;
pub mod serve;
pub mod state;
pub mod value;
pub mod watch;

use crate::dbus::value::Value;
use crate::event::Action;
use crate::EnumDef;
use kachel_diag::Span;
use kachel_rt::Owned;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub use fake::{FakeBus, FakeDbus, FakeEvent};
pub use real::RealBus;
pub use watch::{Update, Watch};

/// The standard D-Bus names of the errors that the shell makes itself (ADR 0102).
pub const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
pub const NO_REPLY: &str = "org.freedesktop.DBus.Error.NoReply";
pub const DISCONNECTED: &str = "org.freedesktop.DBus.Error.Disconnected";
pub const INCONSISTENT_MESSAGE: &str = "org.freedesktop.DBus.Error.InconsistentMessage";
/// The shell keeps at most `state::OPEN_CALLS` calls of a bus that are not answered; one more is refused with this error.
pub const LIMITS_EXCEEDED: &str = "org.freedesktop.DBus.Error.LimitsExceeded";
/// The errors of the fake file: a name, an object, an interface or a method that it does not have.
pub const SERVICE_UNKNOWN: &str = "org.freedesktop.DBus.Error.ServiceUnknown";
pub const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
pub const UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
pub const UNKNOWN_PROPERTY: &str = "org.freedesktop.DBus.Error.UnknownProperty";
pub const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";

/// The message of a call that has no bus: both options that give one are named.
pub const NO_BUS: &str = "no D-Bus connection: run with `--real dbus` or with `--fake dbus=FILE`";

/// A call that passed its checks, as a backend sends it.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// 0 for the session bus, 1 for the system bus.
    pub bus: u64,
    pub service: String,
    pub path: String,
    pub interface: String,
    pub method: String,
    pub args: Vec<Value>,
}

/// A descriptor that a call answered with (ADR 0116). A program cannot read, write or send it: it can only hold
/// it, or release it. `Real` is a duplicate of the descriptor of the message, close-on-exec, so that a child process does
/// not inherit it. `Fake` is the descriptor of a fake file, which has no number in this process.
#[derive(Debug, Clone)]
pub enum Descriptor {
    Real(Arc<OwnedFd>),
    Fake,
}

impl PartialEq for Descriptor {
    fn eq(&self, other: &Descriptor) -> bool {
        match (self, other) {
            (Descriptor::Real(a), Descriptor::Real(b)) => Arc::ptr_eq(a, b),
            (Descriptor::Fake, Descriptor::Fake) => true,
            _ => false,
        }
    }
}

/// The answer of a call: the error name (empty if the call succeeded), its message, and the values of the answer. A
/// value `Fd(k)` with k >= 1 is `descriptors[k - 1]`; `Fd(0)` is no descriptor.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub name: String,
    pub message: String,
    pub values: Vec<Value>,
    pub descriptors: Vec<Descriptor>,
}

impl Reply {
    /// An error with no values.
    pub fn error(name: &str, message: &str) -> Reply {
        Reply { name: name.to_string(), message: message.to_string(), values: Vec::new(), descriptors: Vec::new() }
    }
}

/// The descriptors of an answer that its callback may hold (ADR 0116): the call that brought them, the call's
/// request without its arguments (for the log), and each descriptor with its number.
#[derive(Debug, Clone)]
pub struct Lent {
    pub call: u64,
    pub request: Request,
    pub descriptors: Vec<(u64, Descriptor)>,
}

/// The numbers of the descriptors of answers: a number is never given twice for the whole process, and 0 is no descriptor.
static NEXT_DESCRIPTOR: AtomicU64 = AtomicU64::new(1);

/// Gives each descriptor of `reply` its number, and writes the number into the values in place of the `Fd(k)` that named
/// it. The descriptors are moved out of the reply.
pub fn number_descriptors(reply: &mut Reply) -> Vec<(u64, Descriptor)> {
    let numbered: Vec<(u64, Descriptor)> = std::mem::take(&mut reply.descriptors)
        .into_iter()
        .map(|descriptor| (NEXT_DESCRIPTOR.fetch_add(1, Ordering::Relaxed), descriptor))
        .collect();
    let numbers: Vec<i64> = numbered.iter().map(|(number, _)| *number as i64).collect();
    for value in &mut reply.values {
        value::each_fd(value, &mut |k| {
            *k = k
                .checked_sub(1)
                .and_then(|k| usize::try_from(k).ok())
                .and_then(|i| numbers.get(i))
                .copied()
                .unwrap_or(0)
        });
    }
    numbered
}

/// What a backend does with a call it was sent: it answers now, or after a time on the loop's clock (a fake with
/// `after_ms`), or it answers later by its own channel, or never (a fake that hangs; the limit answers it).
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Now(Reply),
    After(i64, Reply),
    Later,
}

/// The connection to the buses. `call` starts the call `id`; the service turns the outcome into its answer.
pub trait Backend {
    fn call(&mut self, id: u64, request: &Request) -> Outcome;
    /// Records a line that is not a call, such as an answer to an activation token (ADR 0103): the fake logs it beside
    /// its calls. The other backends record nothing.
    fn record_line(&self, _line: &str) {}
    /// The lines of the fake's log, for `fake.log` of the inspector (ADR 0031). None without a fake.
    fn fake_log(&self) -> Option<Vec<String>> {
        None
    }
    /// The fake of this backend, with its log, for the next generation of a reloaded run (ADR 0053, point 1). None
    /// without a fake.
    fn fake_parts(&self) -> Option<FakeDbus> {
        None
    }
    /// Whether the backend is connected to a bus (or is a fake): without one, the sources and matches are not made.
    fn connected(&self) -> bool {
        false
    }
    /// Starts the watch `id`, and returns the update the backend knows at once (a property's value, the names). The
    /// backend sends later updates through the loop (`Action::DbusUpdate`); a fake sends them as `happen` returns them.
    fn watch(&mut self, _id: u64, _watch: &Watch) -> Option<Update> {
        None
    }
    /// Ends the watch `id`: the match it made ends with the last watch that uses it.
    fn unwatch(&mut self, _id: u64) {}
    /// A scripted event of the fake has come (`--fake dbus=FILE`, `events`): the updates it causes, by watch id.
    fn happen(&mut self, _event: &FakeEvent) -> Vec<(u64, Update)> {
        Vec::new()
    }
    /// Asks for the well-known name `name` on the session bus, for `own` (ADR 0102, #265): the backend keeps it when it
    /// is free and waits for it otherwise. Its owner changes come as the watch `Owns`. The updates that the name causes
    /// (its `Owns` and the names of the bus), which the loop delivers.
    fn own(&mut self, _name: &str) -> Vec<(u64, Update)> {
        Vec::new()
    }
    /// Sends the answer `reply` to the call `token` of the bus `bus` (0 session, 1 system) that the backend passed on as
    /// `Action::DbusCalled` (#265). Each token is answered once; a token means something only with its bus (#297).
    fn reply(&mut self, _bus: u64, _token: u64, _reply: Reply) {}
    /// Sends the signal `name` of the served object `path` and `interface` with `args` on the bus `bus`, for `emit` and
    /// for the `PropertiesChanged` of `set_property` (#265, #297).
    fn emit(&mut self, _bus: u64, _path: &str, _interface: &str, _name: &str, _args: &[Value]) {}
    /// Makes the connection of the bus `bus` for the objects it serves, so that its calls arrive (#297). Only the system
    /// bus needs it here: the session bus connects with its names, as before.
    fn serve_on(&mut self, _bus: u64) {}
    /// Whether the shell owns the well-known name `name` now (#265): a call of another program to a name it does not
    /// own is answered `ServiceUnknown` by the fake.
    fn owns_name(&self, _name: &str) -> bool {
        false
    }
    /// Main has returned without a panic: the objects and names that the program asked for may be served now. The names
    /// that the new main did not ask for are released here; the updates that this causes come back (#265).
    fn ready(&mut self) -> Vec<(u64, Update)> {
        Vec::new()
    }
}

/// The backend of a run without a bus: every call is `Disconnected` (ADR 0102, point 6), and no watch is made.
pub struct NoBus;

impl Backend for NoBus {
    fn call(&mut self, _id: u64, _request: &Request) -> Outcome {
        Outcome::Now(Reply::error(DISCONNECTED, NO_BUS))
    }
}

/// An open call: its callback, where it was called, the declaration of `dbus.Value` its answer is built with, and the
/// request it was sent with (without its arguments), for the log of a held descriptor.
struct Open {
    callback: Owned,
    span: Span,
    value: EnumDef,
    call: Request,
}

/// The numbers of the calls, for the whole process: a number is never given twice, so an answer of an earlier
/// generation of a reloaded run cannot reach a call of a later one.
static NEXT_CALL: AtomicU64 = AtomicU64::new(0);

/// The open calls of a session, by number, with their backend.
pub struct Calls {
    open: BTreeMap<u64, Open>,
    backend: Box<dyn Backend>,
    /// The buses whose "no bus" warning is written already (once per run and bus).
    no_bus_warned: BTreeSet<u64>,
}

impl Calls {
    /// No open call, and `backend` to send the calls to.
    pub fn new(backend: Box<dyn Backend>) -> Calls {
        Calls { open: BTreeMap::new(), backend, no_bus_warned: BTreeSet::new() }
    }

    /// The number of the next call or watch: one for the whole process, so an answer or update of an earlier generation of
    /// a reloaded run finds nothing.
    pub fn next_id() -> u64 {
        NEXT_CALL.fetch_add(1, Ordering::Relaxed)
    }

    /// Whether the backend is connected to a bus (see `Backend::connected`).
    pub fn connected(&self) -> bool {
        self.backend.connected()
    }

    /// Writes the warning that no bus is there, once per process, and says so when it does (W0021). `kachel test` starts
    /// a session per test, and each would say the same (#413, as #409 for W0002).
    pub fn warn_no_bus(&mut self, _bus: u64) {
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            crate::logged_eprintln!("warning[W0021]: dbus: {NO_BUS}");
        });
    }

    /// Writes the warning that the real bus `bus` cannot be reached, once per bus of the run, with the error of its
    /// connection (W0021).
    pub fn warn_unreachable(&mut self, bus: u64, message: &str) {
        if self.no_bus_warned.insert(bus) {
            crate::logged_eprintln!("warning[W0021]: dbus: {message}");
        }
    }

    /// Starts the watch `id` on the backend (see `Backend::watch`).
    pub fn watch(&mut self, id: u64, watch: &Watch) -> Option<Update> {
        self.backend.watch(id, watch)
    }

    /// Ends the watch `id` on the backend (see `Backend::unwatch`).
    pub fn unwatch(&mut self, id: u64) {
        self.backend.unwatch(id);
    }

    /// Asks the backend for the name `name`; the updates it causes come back (see `Backend::own`).
    pub fn own(&mut self, name: &str) -> Vec<(u64, Update)> {
        self.backend.own(name)
    }

    /// Sends the answer of the call `token` of the bus `bus` (see `Backend::reply`).
    pub fn reply(&mut self, bus: u64, token: u64, reply: Reply) {
        self.backend.reply(bus, token, reply);
    }

    /// Sends a signal of a served object of the bus `bus` (see `Backend::emit`).
    pub fn emit(&mut self, bus: u64, path: &str, interface: &str, name: &str, args: &[Value]) {
        self.backend.emit(bus, path, interface, name, args);
    }

    /// Makes the connection of the bus `bus` for its served objects (see `Backend::serve_on`).
    pub fn serve_on(&mut self, bus: u64) {
        self.backend.serve_on(bus);
    }

    /// Whether the shell owns the name `name` now (see `Backend::owns_name`).
    pub fn owns_name(&self, name: &str) -> bool {
        self.backend.owns_name(name)
    }
    /// Main has returned; the updates that it causes come back (see `Backend::ready`).
    pub fn ready(&mut self) -> Vec<(u64, Update)> {
        self.backend.ready()
    }

    /// The updates that a scripted event of the fake causes (see `Backend::happen`).
    pub fn happen(&mut self, event: &FakeEvent) -> Vec<(u64, Update)> {
        self.backend.happen(event)
    }

    /// Opens a call with its callback, and returns its number. Its limit is a timer that answers `NoReply`
    /// (`Action::DbusLimit`).
    pub fn open(&mut self, callback: Owned, span: Span, value: &EnumDef, call: Request) -> u64 {
        let id = Calls::next_id();
        self.open.insert(id, Open { callback, span, value: value.clone(), call: Request { args: Vec::new(), ..call } });
        id
    }

    /// Sends the open call `id` to the backend, and returns what the backend does with it.
    pub fn send(&mut self, id: u64, request: &Request) -> Outcome {
        self.backend.call(id, request)
    }

    /// Records a line beside the calls of the fake, if there is one.
    pub fn record_line(&self, line: &str) {
        self.backend.record_line(line);
    }

    /// The lines of the fake's log, for `fake.log` (see `Backend::fake_log`).
    pub fn fake_log(&self) -> Option<Vec<String>> {
        self.backend.fake_log()
    }

    /// The fake with its log, for the next generation (see `Backend::fake_parts`).
    pub fn fake_parts(&self) -> Option<FakeDbus> {
        self.backend.fake_parts()
    }

    /// The action that calls the callback of the open call `id` with `reply`, and closes the call. None when the call
    /// is not open (it was answered already, or its limit passed): the answer is dropped. An answer whose values are
    /// not well formed is an error of the call (`INCONSISTENT_MESSAGE`).
    pub fn answer(&mut self, id: u64, reply: Reply) -> Option<Action> {
        let open = self.open.remove(&id)?;
        let mut reply = checked(reply);
        let descriptors = number_descriptors(&mut reply);
        let args = vec![
            Owned::new(vec![kachel_rt::str_new(&reply.name)], kachel_rt::type_info(&kachel_sema::Ty::Str)),
            Owned::new(vec![kachel_rt::str_new(&reply.message)], kachel_rt::type_info(&kachel_sema::Ty::Str)),
            value::array(&reply.values, &open.value),
        ];
        let lent = (!descriptors.is_empty()).then(|| Lent { call: id, request: open.call, descriptors });
        Some(Action::Reply { callback: open.callback, args, span: open.span, lent })
    }
}

/// The reply as it may reach the program: a successful one whose values do not make a well-formed message is refused.
fn checked(reply: Reply) -> Reply {
    if !reply.name.is_empty() {
        return reply;
    }
    match value::answer_check(&reply.values) {
        Ok(()) => reply,
        Err(why) => Reply::error(INCONSISTENT_MESSAGE, &format!("the answer is not well formed: {why}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kachel_diag::Pos;
    use kachel_sema::Ty;

    /// A backend that answers later: it keeps the calls, and the test answers them.
    struct Later;

    impl Backend for Later {
        fn call(&mut self, _id: u64, _request: &Request) -> Outcome {
            Outcome::Later
        }
    }

    /// A backend that answers each call with the reply it is given.
    struct Answers(Reply);

    impl Backend for Answers {
        fn call(&mut self, _id: u64, _request: &Request) -> Outcome {
            Outcome::Now(self.0.clone())
        }
    }

    fn span() -> Span {
        let at = Pos { line: 1, col: 1 };
        Span { start: at, end: at }
    }

    fn callback() -> Owned {
        Owned::new(Vec::new(), kachel_rt::type_info(&Ty::Unit))
    }

    /// The declaration of `dbus.Value` with no variants: a call's answer is built with it, here an empty list.
    fn value_def() -> EnumDef {
        EnumDef {
            name: "Value".to_string(),
            id: 7071,
            prelude: false,
            package: "kachel/dbus".to_string(),
            params: Vec::new(),
            variants: Vec::new(),
        }
    }

    fn request() -> Request {
        Request {
            bus: 0,
            service: "org.example.A".to_string(),
            path: "/a".to_string(),
            interface: "org.example.Iface".to_string(),
            method: "Echo".to_string(),
            args: Vec::new(),
        }
    }

    #[test]
    fn the_session_without_a_bus_answers_disconnected_with_no_values() {
        let mut calls = Calls::new(Box::new(NoBus));
        let id = calls.open(callback(), span(), &value_def(), request());
        let Outcome::Now(reply) = calls.send(id, &request()) else {
            panic!("no bus answers now");
        };
        assert_eq!(reply, Reply::error(DISCONNECTED, NO_BUS));
        assert!(calls.answer(id, reply.clone()).is_some(), "the call is answered once");
        assert!(calls.answer(id, reply).is_none(), "a second answer is dropped");
    }

    #[test]
    fn two_open_calls_are_answered_each_by_its_own_number() {
        let mut calls = Calls::new(Box::new(Later));
        let first = calls.open(callback(), span(), &value_def(), request());
        let second = calls.open(callback(), span(), &value_def(), request());
        assert_ne!(first, second);
        assert_eq!(calls.send(first, &request()), Outcome::Later, "the answer comes later");
        assert!(calls.answer(second, Reply::error(NO_REPLY, "later")).is_some());
        assert!(calls.answer(first, Reply::error(NO_REPLY, "later")).is_some());
    }

    #[test]
    fn a_late_answer_after_the_limit_is_dropped() {
        let mut calls = Calls::new(Box::new(Later));
        let id = calls.open(callback(), span(), &value_def(), request());
        // The limit answers first (`Action::DbusLimit`), then the backend's answer comes too late.
        assert!(calls.answer(id, Reply::error(NO_REPLY, "the call did not answer within its limit")).is_some());
        assert!(calls
            .answer(
                id,
                Reply { name: String::new(), message: String::new(), values: Vec::new(), descriptors: Vec::new() }
            )
            .is_none());
    }

    #[test]
    fn an_answer_that_is_not_well_formed_is_an_error_of_the_call() {
        // An answer whose values nest too deep, or whose array holds another type, is refused, not built.
        let mut deep = Value::Int32(1);
        for _ in 0..65 {
            deep = Value::Variant(Box::new(deep));
        }
        let mismatched = Value::Array("i".to_string(), vec![Value::Str("x".to_string())]);
        for values in [vec![deep], vec![mismatched]] {
            let reply = Reply { name: String::new(), message: String::new(), values, descriptors: Vec::new() };
            let mut calls = Calls::new(Box::new(Answers(reply.clone())));
            let id = calls.open(callback(), span(), &value_def(), request());
            let Outcome::Now(sent) = calls.send(id, &request()) else {
                panic!("the backend answers now");
            };
            assert_eq!(checked(sent.clone()).name, INCONSISTENT_MESSAGE, "the answer is refused");
            assert!(calls.answer(id, sent).is_some(), "the call is still answered, with the error");
        }
    }

    #[test]
    fn a_well_formed_answer_is_passed_on() {
        let reply = Reply {
            name: String::new(),
            message: String::new(),
            values: vec![Value::Int32(7)],
            descriptors: Vec::new(),
        };
        assert_eq!(checked(reply.clone()), reply);
    }

    /// A descriptor of the test: the null device, duplicated as an answer's descriptor is (`Real`).
    fn real_descriptor() -> Descriptor {
        let file = std::fs::File::open("/dev/null").expect("the null device opens");
        Descriptor::Real(std::sync::Arc::new(std::os::fd::OwnedFd::from(file)))
    }

    #[test]
    fn the_descriptors_of_an_answer_are_numbered_wherever_they_are_nested() {
        // `Fd(k)` names the k-th descriptor of the answer; each one gets a number never given before, in the values too.
        let mut reply = Reply {
            name: String::new(),
            message: String::new(),
            values: vec![
                Value::Struct(vec![Value::Fd(1)]),
                Value::Variant(Box::new(Value::Array("h".to_string(), vec![Value::Fd(2)]))),
                Value::Dict("s".to_string(), "h".to_string(), vec![(Value::Str("k".to_string()), Value::Fd(2))]),
            ],
            descriptors: vec![Descriptor::Fake, real_descriptor()],
        };
        let numbered = number_descriptors(&mut reply);
        let numbers: Vec<u64> = numbered.iter().map(|(n, _)| *n).collect();
        assert_eq!(numbers.len(), 2, "each descriptor is numbered");
        assert!(numbers[0] >= 1 && numbers[0] != numbers[1], "the numbers are not 0 and not equal");
        assert_eq!(reply.values[0], Value::Struct(vec![Value::Fd(numbers[0] as i64)]));
        assert_eq!(
            reply.values[1],
            Value::Variant(Box::new(Value::Array("h".to_string(), vec![Value::Fd(numbers[1] as i64)])))
        );
        assert_eq!(
            reply.values[2],
            Value::Dict(
                "s".to_string(),
                "h".to_string(),
                vec![(Value::Str("k".to_string()), Value::Fd(numbers[1] as i64))]
            )
        );
        assert!(reply.descriptors.is_empty(), "the descriptors are moved into the numbering");
        // A second answer gets numbers that the first did not.
        let mut again = Reply {
            name: String::new(),
            message: String::new(),
            values: vec![Value::Fd(1)],
            descriptors: vec![Descriptor::Fake],
        };
        let next = number_descriptors(&mut again);
        assert!(next[0].0 > numbers[1], "a number is never given twice in the process");
    }

    #[test]
    fn a_late_answer_closes_its_descriptors() {
        let mut calls = Calls::new(Box::new(Later));
        let id = calls.open(callback(), span(), &value_def(), request());
        let descriptor = real_descriptor();
        let Descriptor::Real(fd) = &descriptor else { panic!("a real descriptor") };
        let weak = std::sync::Arc::downgrade(fd);
        let reply = Reply {
            name: String::new(),
            message: String::new(),
            values: vec![Value::Fd(1)],
            descriptors: vec![descriptor],
        };
        // The limit answers first, so the answer that comes later is dropped together with its descriptor.
        assert!(calls.answer(id, Reply::error(NO_REPLY, "limit")).is_some());
        assert!(calls.answer(id, reply).is_none());
        assert!(weak.upgrade().is_none(), "the descriptor of a dropped answer is closed");
    }
}
