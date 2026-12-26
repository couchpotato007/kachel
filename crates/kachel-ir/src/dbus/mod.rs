//! The D-Bus service of `kachel/dbus` (ADR 0102, #262): the calls that programs make, each open until its answer or its
//! limit, and the backend that sends them. A call is checked before the backend sees it (`value::check_call`), so every
//! backend refuses the same. Each call is answered exactly once: by its answer, or by its limit, whichever comes first;
//! a later answer is dropped.

pub mod fake;
pub mod value;

use crate::dbus::value::Value;
use crate::event::Action;
use crate::EnumDef;
use kachel_diag::Span;
use kachel_rt::Owned;
use std::collections::BTreeMap;

pub use fake::{FakeBus, FakeDbus};

/// The standard D-Bus names of the errors that the shell makes itself (ADR 0102).
pub const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
pub const NO_REPLY: &str = "org.freedesktop.DBus.Error.NoReply";
pub const DISCONNECTED: &str = "org.freedesktop.DBus.Error.Disconnected";
pub const INCONSISTENT_MESSAGE: &str = "org.freedesktop.DBus.Error.InconsistentMessage";
/// The errors of the fake file: a name, an object, an interface or a method that it does not have.
pub const SERVICE_UNKNOWN: &str = "org.freedesktop.DBus.Error.ServiceUnknown";
pub const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
pub const UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
pub const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";

/// The message of a call that has no bus: both options that give one are named.
pub const NO_BUS: &str = "no D-Bus connection: run with `--real dbus` or with `--fake dbus=FILE`";
/// The message of a call under `--real dbus`: the option is checked, but this build has no connection to the bus yet.
pub const NOT_CONNECTED: &str = "`--real dbus` has no connection to the D-Bus bus in this build";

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

/// The answer of a call: the error name (empty if the call succeeded), its message, and the values of the answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub name: String,
    pub message: String,
    pub values: Vec<Value>,
}

impl Reply {
    /// An error with no values.
    pub fn error(name: &str, message: &str) -> Reply {
        Reply { name: name.to_string(), message: message.to_string(), values: Vec::new() }
    }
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
}

/// The backend of a run without a bus: every call is `Disconnected` (ADR 0102, point 6).
pub struct NoBus;

impl Backend for NoBus {
    fn call(&mut self, _id: u64, _request: &Request) -> Outcome {
        Outcome::Now(Reply::error(DISCONNECTED, NO_BUS))
    }
}

/// The backend of `--real dbus` in this build: every call is `Disconnected`, with the message that says so.
pub struct NotConnected;

impl Backend for NotConnected {
    fn call(&mut self, _id: u64, _request: &Request) -> Outcome {
        Outcome::Now(Reply::error(DISCONNECTED, NOT_CONNECTED))
    }
}

/// An open call: its callback, where it was called, and the declaration of `dbus.Value` its answer is built with.
struct Open {
    callback: Owned,
    span: Span,
    value: EnumDef,
}

/// The open calls of a session, by number, with their backend.
pub struct Calls {
    next: u64,
    open: BTreeMap<u64, Open>,
    backend: Box<dyn Backend>,
}

impl Calls {
    /// No open call, and `backend` to send the calls to.
    pub fn new(backend: Box<dyn Backend>) -> Calls {
        Calls { next: 0, open: BTreeMap::new(), backend }
    }

    /// Opens a call with its callback, and returns its number. Its limit is a timer that answers `NoReply`
    /// (`Action::DbusLimit`).
    pub fn open(&mut self, callback: Owned, span: Span, value: &EnumDef) -> u64 {
        let id = self.next;
        self.next += 1;
        self.open.insert(id, Open { callback, span, value: value.clone() });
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
        let reply = checked(reply);
        let args = vec![
            Owned::new(vec![kachel_rt::str_new(&reply.name)], kachel_rt::type_info(&kachel_sema::Ty::Str)),
            Owned::new(vec![kachel_rt::str_new(&reply.message)], kachel_rt::type_info(&kachel_sema::Ty::Str)),
            value::array(&reply.values, &open.value),
        ];
        Some(Action::Reply { callback: open.callback, args, span: open.span })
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
        let id = calls.open(callback(), span(), &value_def());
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
        let first = calls.open(callback(), span(), &value_def());
        let second = calls.open(callback(), span(), &value_def());
        assert_ne!(first, second);
        assert_eq!(calls.send(first, &request()), Outcome::Later, "the answer comes later");
        assert!(calls.answer(second, Reply::error(NO_REPLY, "later")).is_some());
        assert!(calls.answer(first, Reply::error(NO_REPLY, "later")).is_some());
    }

    #[test]
    fn a_late_answer_after_the_limit_is_dropped() {
        let mut calls = Calls::new(Box::new(Later));
        let id = calls.open(callback(), span(), &value_def());
        // The limit answers first (`Action::DbusLimit`), then the backend's answer comes too late.
        assert!(calls.answer(id, Reply::error(NO_REPLY, "the call did not answer within its limit")).is_some());
        assert!(calls.answer(id, Reply { name: String::new(), message: String::new(), values: Vec::new() }).is_none());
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
            let reply = Reply { name: String::new(), message: String::new(), values };
            let mut calls = Calls::new(Box::new(Answers(reply.clone())));
            let id = calls.open(callback(), span(), &value_def());
            let Outcome::Now(sent) = calls.send(id, &request()) else {
                panic!("the backend answers now");
            };
            assert_eq!(checked(sent.clone()).name, INCONSISTENT_MESSAGE, "the answer is refused");
            assert!(calls.answer(id, sent).is_some(), "the call is still answered, with the error");
        }
    }

    #[test]
    fn a_well_formed_answer_is_passed_on() {
        let reply = Reply { name: String::new(), message: String::new(), values: vec![Value::Int32(7)] };
        assert_eq!(checked(reply.clone()), reply);
    }
}
