//! The fake D-Bus of `--fake dbus=FILE` (ADR 0102, point 4): the services of the file answer the calls, and each call
//! is logged as a line of `--fake-log` (point 5), when it is sent. The file is checked as a whole when it is read
//! (E0513): a name that is not valid, a method with no answer, and an answer whose values are not well formed are
//! refused there.  A file looks like this, with the values as `json.encode` tags enums: `{"services": {"org.example.A":
//! {"bus": "session", "objects": {"/a": {"org.example.Iface": {"methods": {"Echo": {"answer": [{"Str": "x"}],
//! "after_ms": 20}}}}}}}}`. A method has exactly one of `answer`, `error` (`{"name": .., "message": ..}`, the message
//! is optional) and `hangs: true`, which never answers; `after_ms` delays an answer or an error on the loop's clock.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use super::value::{self, Value};
use super::{Backend, Outcome, Reply, Request, SERVICE_UNKNOWN, UNKNOWN_INTERFACE, UNKNOWN_METHOD, UNKNOWN_OBJECT};

/// The bus a service of the file is on (`bus`, `session` by default).
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bus {
    #[default]
    Session,
    System,
}

impl Bus {
    /// The name of the bus, as the log and the messages write it.
    fn name(self) -> &'static str {
        match self {
            Bus::Session => "session",
            Bus::System => "system",
        }
    }
}

/// The file of `--fake dbus=FILE`: its services by name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFile {
    #[serde(default)]
    pub services: BTreeMap<String, Service>,
}

/// A service of the file: its bus, and its objects by path, each with its interfaces by name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    #[serde(default)]
    pub bus: Bus,
    #[serde(default)]
    pub objects: BTreeMap<String, BTreeMap<String, Interface>>,
}

/// An interface of an object: its methods by name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interface {
    #[serde(default)]
    pub methods: BTreeMap<String, Method>,
}

/// A method of the file: what it does, and after how many ms (`after_ms`, 0 for at once).
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "MethodEntry")]
pub struct Method {
    pub after_ms: i64,
    pub behaviour: Behaviour,
}

/// What a method does: it answers with values, it fails with an error, or it hangs and never answers.
#[derive(Debug, Clone)]
pub enum Behaviour {
    Answer(Vec<Value>),
    Error { name: String, message: String },
    Hangs,
}

/// The entry of a method as the file writes it; `Method` is made from it, and only a valid combination is kept.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MethodEntry {
    answer: Option<Vec<Value>>,
    error: Option<ErrorEntry>,
    hangs: Option<bool>,
    after_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ErrorEntry {
    name: String,
    #[serde(default)]
    message: String,
}

impl TryFrom<MethodEntry> for Method {
    type Error = String;

    fn try_from(entry: MethodEntry) -> Result<Method, String> {
        let behaviour = match (entry.answer, entry.error, entry.hangs) {
            (Some(values), None, None) => Behaviour::Answer(values),
            (None, Some(error), None) if !error.name.is_empty() => {
                Behaviour::Error { name: error.name, message: error.message }
            }
            (None, Some(_), None) => return Err("an `error` needs a `name`".to_string()),
            (None, None, Some(true)) => Behaviour::Hangs,
            _ => return Err("a method needs exactly one of `answer`, `error` and `hangs: true`".to_string()),
        };
        if matches!(behaviour, Behaviour::Hangs) && entry.after_ms.is_some() {
            return Err("a method that hangs never answers: it has no `after_ms`".to_string());
        }
        let after_ms = entry.after_ms.unwrap_or(0);
        if after_ms < 0 {
            return Err(format!("`after_ms` is {after_ms}: it is not negative"));
        }
        Ok(Method { after_ms, behaviour })
    }
}

/// Reads the contents of a fake D-Bus file. The error is the message of E0513.
pub fn parse_fake_dbus(text: &str) -> Result<FakeFile, String> {
    let file: FakeFile = serde_json::from_str(text).map_err(|e| format!("the fake D-Bus file is not valid: {e}"))?;
    for (service, found) in &file.services {
        // The service's name is checked as a bus name; the object, interface and method of the file are checked as they
        // are called, and here as they are written.
        super::value::check_names(service, "/", "org.example.Iface", "Echo")
            .map_err(|why| format!("the fake D-Bus file: {why}"))?;
        for (path, interfaces) in &found.objects {
            for (interface, body) in interfaces {
                for (method, entry) in &body.methods {
                    super::value::check_names(service, path, interface, method)
                        .map_err(|why| format!("the fake D-Bus file: {why}"))?;
                    if let Behaviour::Answer(values) = &entry.behaviour {
                        value::answer_check(values).map_err(|why| format!("the answer of `{method}`: {why}"))?;
                    }
                }
            }
        }
    }
    Ok(file)
}

/// The `--fake dbus=FILE` of a run, and the `--fake-log FILE` its calls are written to, if one is given. `recorded`
/// holds the lines that an earlier generation of the run recorded (ADR 0053, point 1), which the fake log goes on from.
pub struct FakeDbus {
    pub file: FakeFile,
    pub log: Option<PathBuf>,
    pub recorded: Vec<String>,
}

/// The fake backend: it answers the calls from its file, and logs each call and each line beside them.
pub struct FakeBus {
    file: FakeFile,
    log: Option<PathBuf>,
    /// The same lines, kept for the inspector (`fake.log`, ADR 0031).
    recorded: RefCell<Vec<String>>,
}

impl FakeBus {
    /// The backend of a fake, which goes on from the lines it recorded.
    pub fn new(fake: FakeDbus) -> FakeBus {
        FakeBus { file: fake.file, log: fake.log, recorded: RefCell::new(fake.recorded) }
    }
}

impl Backend for FakeBus {
    fn call(&mut self, _id: u64, request: &Request) -> Outcome {
        self.record_line(&call_line(request));
        match self.lookup(request) {
            Err(reply) => Outcome::Now(reply),
            Ok(method) => match &method.behaviour {
                Behaviour::Hangs => Outcome::Later,
                Behaviour::Answer(values) => {
                    let reply = Reply { name: String::new(), message: String::new(), values: values.clone() };
                    answered(reply, method.after_ms)
                }
                Behaviour::Error { name, message } => answered(Reply::error(name, message), method.after_ms),
            },
        }
    }

    fn record_line(&self, line: &str) {
        self.recorded.borrow_mut().push(line.to_string());
        if let Some(path) = &self.log {
            crate::fs::append_log(path, line);
        }
    }

    fn fake_log(&self) -> Option<Vec<String>> {
        Some(self.recorded.borrow().clone())
    }

    fn fake_parts(&self) -> Option<FakeDbus> {
        Some(FakeDbus { file: self.file.clone(), log: self.log.clone(), recorded: self.recorded.borrow().clone() })
    }
}

impl FakeBus {
    /// The method that the call names, or the error that the file gives for a name it does not have.
    fn lookup(&self, request: &Request) -> Result<&Method, Reply> {
        let bus = if request.bus == 0 { Bus::Session } else { Bus::System };
        let Some(service) = self.file.services.get(&request.service).filter(|service| service.bus == bus) else {
            let message = format!("no service `{}` on the {} bus", request.service, bus.name());
            return Err(Reply::error(SERVICE_UNKNOWN, &message));
        };
        let Some(interfaces) = service.objects.get(&request.path) else {
            let message = format!("no object at `{}` in `{}`", request.path, request.service);
            return Err(Reply::error(UNKNOWN_OBJECT, &message));
        };
        let Some(body) = interfaces.get(&request.interface) else {
            let message = format!("no interface `{}` at `{}`", request.interface, request.path);
            return Err(Reply::error(UNKNOWN_INTERFACE, &message));
        };
        let Some(method) = body.methods.get(&request.method) else {
            let message = format!("no method `{}` in `{}`", request.method, request.interface);
            return Err(Reply::error(UNKNOWN_METHOD, &message));
        };
        Ok(method)
    }
}

/// The outcome of an answer that comes at once, or after `after_ms` on the loop's clock.
fn answered(reply: Reply, after_ms: i64) -> Outcome {
    if after_ms > 0 {
        Outcome::After(after_ms, reply)
    } else {
        Outcome::Now(reply)
    }
}

/// The line of `--fake-log` for a call: `{"DbusCall": {"bus": .., "service": .., "path": .., "interface": .., "method":
/// .., "args": [VALUE...]}}`.
fn call_line(request: &Request) -> String {
    let bus = if request.bus == 0 { Bus::Session } else { Bus::System };
    serde_json::json!({"DbusCall": {
        "bus": bus.name(),
        "service": request.service,
        "path": request.path,
        "interface": request.interface,
        "method": request.method,
        "args": request.args,
    }})
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_method_has_exactly_one_behaviour() {
        assert!(parse_fake_dbus(&file_with(r#"{"answer": []}"#)).is_ok());
        assert!(parse_fake_dbus(&file_with(r#"{"hangs": true}"#)).is_ok());
        assert!(parse_fake_dbus(&file_with(r#"{"error": {"name": "org.example.E"}}"#)).is_ok());
        for entry in [r#"{}"#, r#"{"answer": [], "hangs": true}"#, r#"{"hangs": false}"#] {
            let why = parse_fake_dbus(&file_with(entry)).expect_err("one behaviour is needed");
            assert!(why.contains("exactly one"), "{entry}: {why}");
        }
        let why = parse_fake_dbus(&file_with(r#"{"hangs": true, "after_ms": 5}"#)).expect_err("hangs has no delay");
        assert!(why.contains("no `after_ms`"), "{why}");
        let why = parse_fake_dbus(&file_with(r#"{"answer": [], "after_ms": -1}"#)).expect_err("no negative delay");
        assert!(why.contains("not negative"), "{why}");
    }

    #[test]
    fn a_name_of_the_file_is_checked_and_so_is_an_answer() {
        let bad_name = r#"{"services": {"example": {"objects": {}}}}"#;
        assert!(parse_fake_dbus(bad_name).expect_err("a bus name is dotted").contains("bus name"));
        let bad_answer = file_with(r#"{"answer": [{"Array": ["i", [{"Str": "x"}]]}]}"#);
        assert!(parse_fake_dbus(&bad_answer).expect_err("the answer is checked").contains("element 1"));
        let unknown_field = r#"{"services": {}, "extra": 1}"#;
        assert!(parse_fake_dbus(unknown_field).is_err(), "an unknown key is refused");
    }

    /// A file with `Echo` on `org.example.A`, at `/a` in `org.example.Iface`, with the method entry given.
    fn file_with(method: &str) -> String {
        let head = r#"{"services": {"org.example.A": {"objects": {"/a": {"org.example.Iface": {"methods": {"Echo": "#;
        format!("{head}{method}{}", "}".repeat(7))
    }
}
