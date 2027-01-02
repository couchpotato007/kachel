//! The fake D-Bus of `--fake dbus=FILE` (ADR 0102, point 4): the services of the file answer the calls, and each call
//! is logged as a line of `--fake-log` (point 5), when it is sent. The file is checked as a whole when it is read
//! (E0513): a name that is not valid, a method with no answer, and an answer whose values are not well formed are
//! refused there.  A file looks like this, with the values as `json.encode` tags enums: `{"services": {"org.example.A":
//! {"bus": "session", "objects": {"/a": {"org.example.Iface": {"methods": {"Echo": {"answer": [{"Str": "x"}],
//! "after_ms": 20}}}}}}}}`. A method has exactly one of `answer`, `error` (`{"name": .., "message": ..}`, the message
//! is optional) and `hangs: true`, which never answers; `after_ms` delays an answer or an error on the loop's clock.
//!
//! A service may have `"running": false` (not on the bus at the start), and an interface `"properties": {"Name": VALUE}`.
//! The file's `"events"` are the script of the services (#263): each `{"after_ms": N, ...}` has exactly one of `"signal":
//! {service, path, interface, name, args}`, `"set": {service, path, interface, name, value}` (the property changes and the
//! change is announced with its value), `"start": "SERVICE"` and `"stop": "SERVICE"`. An event of a service that is not
//! running does nothing. The sender of a signal is the unique name `:1.N`, N being the place of its service in the sorted
//! services of the file, from 1. The watches of the program get their updates from here; the calls, watches and their
//! log lines are the same as the real bus gives (`Watch`).
//!
//! A `"call"` event is another program's call to the shell (#265): `{service, path, interface, method, args, sender}`,
//! with `interface` and `args` optional and `sender` `:1.100`. The shell answers it when it owns `service`, else with
//! `ServiceUnknown`. The names the shell asks for (`own`) are owned, or waited for when a running service of the file
//! has them; a waited name is taken when that service stops. A name carried over a reload that the new main does not
//! own again is released (`DbusRelease`). The log lines of the shell are `DbusOwn`, `DbusServe`, `DbusReply`,
//! `DbusEmit` and `DbusRelease`, beside the calls and watches.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::json;

use super::serve::PROPERTIES;
use super::value::{self, Value};
use super::watch::{Update, Watch};
use super::{
    Backend, Descriptor, Outcome, Reply, Request, SERVICE_UNKNOWN, UNKNOWN_INTERFACE, UNKNOWN_METHOD, UNKNOWN_OBJECT,
    UNKNOWN_PROPERTY,
};

/// The state of a well-known name that the shell asked for (`own`): owned, or waited for in the queue of the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameState {
    Owned,
    Waiting,
}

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

    /// The number of the bus, as the calls and watches carry it: 0 for the session bus, 1 for the system bus.
    fn number(self) -> u64 {
        match self {
            Bus::Session => 0,
            Bus::System => 1,
        }
    }

    /// The bus with the number `bus` (0 for the session bus, else the system bus).
    fn of(bus: u64) -> Bus {
        if bus == 0 {
            Bus::Session
        } else {
            Bus::System
        }
    }
}

/// The file of `--fake dbus=FILE`: its services by name, and its script.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeFile {
    #[serde(default)]
    pub services: BTreeMap<String, Service>,
    /// The scripted events, each at its time on the loop's clock (#263).
    #[serde(default)]
    pub events: Vec<FakeEvent>,
    /// The pictures of `kachel/media` by address (#274): the file, relative to the fake file, that the address answers
    /// with at once; or `{"fail": REASON}`, a load that fails with the reason (a warning, W0024). An address that is
    /// not here stays loading.
    #[serde(default)]
    pub covers: BTreeMap<String, FakeCover>,
}

/// The answer of the fake to a cover: a file, relative to the fake file, or a failure with its reason.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum FakeCover {
    File(PathBuf),
    Fail { fail: String },
}

/// A service of the file: its bus, whether it is on the bus (`running`, yes by default), and its objects by path, each with
/// its interfaces by name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    #[serde(default)]
    pub bus: Bus,
    #[serde(default = "running_at_start")]
    pub running: bool,
    #[serde(default)]
    pub objects: BTreeMap<String, BTreeMap<String, Interface>>,
}

fn running_at_start() -> bool {
    true
}

/// An interface of an object: its methods by name, and its properties by name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interface {
    #[serde(default)]
    pub methods: BTreeMap<String, Method>,
    #[serde(default)]
    pub properties: BTreeMap<String, Value>,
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

/// An event of the script: it happens `after_ms` after the start of the run, on the loop's clock (#263).
#[derive(Debug, Clone)]
pub struct FakeEvent {
    pub after_ms: i64,
    pub what: FakeWhat,
}

/// What a scripted event does.
#[derive(Debug, Clone)]
pub enum FakeWhat {
    /// A signal of a running service, with its arguments.
    Signal { service: String, path: String, interface: String, name: String, args: Vec<Value> },
    /// A property of a running service changes, and the change is announced with the value.
    Set { service: String, path: String, interface: String, name: String, value: Value },
    /// A service comes onto the bus.
    Start(String),
    /// A service leaves the bus; its property values stay for its return.
    Stop(String),
    /// Another program calls the shell: the shell answers if it owns `service`, else `ServiceUnknown` (#265). On the
    /// system bus (#297) the call names no service and reaches the served object of that bus; a service given there is
    /// `ServiceUnknown` too. `service` is empty when the call names none.
    Call {
        bus: Bus,
        service: String,
        path: String,
        interface: String,
        method: String,
        args: Vec<Value>,
        sender: String,
    },
    /// The picture of `url` arrives now, as the file `file` (#274): a cover that is late, after its title changed.
    Cover { url: String, file: PathBuf },
}

fn default_sender() -> String {
    ":1.100".to_string()
}

/// The entry of a call of another program in the script (#265).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallEntry {
    #[serde(default)]
    bus: Bus,
    #[serde(default)]
    service: String,
    path: String,
    #[serde(default)]
    interface: String,
    method: String,
    #[serde(default)]
    args: Vec<Value>,
    #[serde(default = "default_sender")]
    sender: String,
}

/// The entry of an event as the file writes it: exactly one of its four keys is given.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventEntry {
    after_ms: i64,
    signal: Option<SignalEntry>,
    set: Option<SetEntry>,
    start: Option<String>,
    stop: Option<String>,
    call: Option<CallEntry>,
    cover: Option<CoverEntry>,
}

/// The entry of a late picture of `kachel/media` (#274).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoverEntry {
    url: String,
    file: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignalEntry {
    service: String,
    path: String,
    interface: String,
    name: String,
    #[serde(default)]
    args: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetEntry {
    service: String,
    path: String,
    interface: String,
    name: String,
    value: Value,
}

impl<'de> Deserialize<'de> for FakeEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<FakeEvent, D::Error> {
        let entry = EventEntry::deserialize(deserializer)?;
        FakeEvent::try_from(entry).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<EventEntry> for FakeEvent {
    type Error = String;

    fn try_from(mut entry: EventEntry) -> Result<FakeEvent, String> {
        if let Some(c) = entry.cover.take() {
            if entry.signal.is_some() || entry.set.is_some() || entry.start.is_some() || entry.stop.is_some() {
                return Err("an entry of `events` with `cover` has no other key".to_string());
            }
            if entry.call.is_some() {
                return Err("an entry of `events` with `cover` has no other key".to_string());
            }
            if entry.after_ms < 0 {
                return Err(format!("`after_ms` is {}: it is not negative", entry.after_ms));
            }
            return Ok(FakeEvent { after_ms: entry.after_ms, what: FakeWhat::Cover { url: c.url, file: c.file } });
        }
        let what = match (entry.signal, entry.set, entry.start, entry.stop, entry.call) {
            (Some(s), None, None, None, None) => FakeWhat::Signal {
                service: s.service,
                path: s.path,
                interface: s.interface,
                name: s.name,
                args: s.args,
            },
            (None, Some(s), None, None, None) => {
                FakeWhat::Set { service: s.service, path: s.path, interface: s.interface, name: s.name, value: s.value }
            }
            (None, None, Some(service), None, None) => FakeWhat::Start(service),
            (None, None, None, Some(service), None) => FakeWhat::Stop(service),
            (None, None, None, None, Some(c)) => FakeWhat::Call {
                bus: c.bus,
                service: c.service,
                path: c.path,
                interface: c.interface,
                method: c.method,
                args: c.args,
                sender: c.sender,
            },
            _ => {
                return Err("an entry of `events` needs exactly one of `signal`, `set`, `start`, `stop`, `call` and \
                 `cover`"
                    .to_string())
            }
        };
        if let FakeWhat::Call { bus: Bus::Session, service, method, .. } = &what {
            if service.is_empty() {
                return Err(format!("the call of `{method}` names no `service`: a call on the session bus needs one"));
            }
        }
        if entry.after_ms < 0 {
            return Err(format!("`after_ms` is {}: it is not negative", entry.after_ms));
        }
        Ok(FakeEvent { after_ms: entry.after_ms, what })
    }
}

/// Makes the pictures of the file (`covers`, and the late ones of `events`) full paths: they are relative to the
/// directory of the file (#274).
pub fn resolve_fake_dbus_paths(file: &mut FakeFile, dir: &std::path::Path) {
    for cover in file.covers.values_mut() {
        if let FakeCover::File(path) = cover {
            *path = dir.join(&*path);
        }
    }
    for event in &mut file.events {
        if let FakeWhat::Cover { file: path, .. } = &mut event.what {
            *path = dir.join(&*path);
        }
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
                for (name, value) in &body.properties {
                    super::value::check_names(service, path, interface, name)
                        .map_err(|why| format!("the fake D-Bus file: {why}"))?;
                    value::answer_check(std::slice::from_ref(value))
                        .map_err(|why| format!("the value of the property `{name}`: {why}"))?;
                }
            }
        }
    }
    for event in &file.events {
        check_event(&file, event)?;
    }
    Ok(file)
}

/// The check of an event of the script: its names and values are well formed, its service is in the file, and a set
/// changes a property the file declares.
fn check_event(file: &FakeFile, event: &FakeEvent) -> Result<(), String> {
    let known = |service: &str| {
        if file.services.contains_key(service) {
            Ok(())
        } else {
            Err(format!("the fake D-Bus file: the event names `{service}`, which is not a service of the file"))
        }
    };
    match &event.what {
        FakeWhat::Signal { service, path, interface, name, args } => {
            value::check_names(service, path, interface, name).map_err(|why| format!("the fake D-Bus file: {why}"))?;
            value::answer_check(args).map_err(|why| format!("the arguments of the signal `{name}`: {why}"))?;
            known(service)
        }
        FakeWhat::Set { service, path, interface, name, value } => {
            value::check_names(service, path, interface, name).map_err(|why| format!("the fake D-Bus file: {why}"))?;
            value::answer_check(std::slice::from_ref(value)).map_err(|why| format!("the value of `{name}`: {why}"))?;
            known(service)?;
            let declared = file
                .services
                .get(service)
                .and_then(|s| s.objects.get(path))
                .and_then(|i| i.get(interface))
                .is_some_and(|body| body.properties.contains_key(name));
            if declared {
                Ok(())
            } else {
                Err(format!("the fake D-Bus file: `{service}` has no property `{name}` at `{path}` in `{interface}`"))
            }
        }
        FakeWhat::Start(service) | FakeWhat::Stop(service) => known(service),
        FakeWhat::Cover { .. } => Ok(()),
        FakeWhat::Call { bus, service, path, interface, method, args, sender } => {
            let fail = |why: String| format!("the fake D-Bus file: the call of `{method}`: {why}");
            if *bus == Bus::Session || !service.is_empty() {
                value::check_bus_name(service).map_err(fail)?;
            }
            value::check_path(path).map_err(fail)?;
            if !interface.is_empty() {
                value::check_interface_name(interface).map_err(fail)?;
            }
            value::check_member_name(method, "method").map_err(fail)?;
            // A unique name (`:1.N`) is a bus name too: `check_names` accepts it, as it does the services of the file.
            value::check_names(sender, "/", "org.example.Iface", method).map_err(fail)?;
            value::answer_check(args).map_err(|why| format!("the arguments of the call of `{method}`: {why}"))
        }
    }
}

/// The `--fake dbus=FILE` of a run, and the `--fake-log FILE` its calls are written to, if one is given. `recorded`
/// holds the lines that an earlier generation of the run recorded (ADR 0053, point 1), which the fake log goes on from.
pub struct FakeDbus {
    pub file: FakeFile,
    pub log: Option<PathBuf>,
    pub recorded: Vec<String>,
    /// The names the shell asked for in the earlier generation, with their state (#265).
    pub names: BTreeMap<String, NameState>,
}

/// The fake backend: it answers the calls from its file, keeps the state of its services (what is on the bus, and the
/// properties), and logs each call and each line beside them.
pub struct FakeBus {
    file: FakeFile,
    log: Option<PathBuf>,
    /// The same lines, kept for the inspector (`fake.log`, ADR 0031).
    recorded: RefCell<Vec<String>>,
    /// The open watches by id, and how many of them each watch has: the match begins with the first and ends with the last.
    watches: BTreeMap<u64, Watch>,
    users: BTreeMap<Watch, usize>,
    /// The names the shell asked for, owned or waited for (#265).
    names: BTreeMap<String, NameState>,
    /// The names carried over from the earlier generation that this one has not asked for yet: `ready` releases them.
    carried: BTreeSet<String>,
}

impl FakeBus {
    /// The backend of a fake, which goes on from the lines it recorded. The file's events are not the backend's: the loop
    /// schedules them.
    pub fn new(fake: FakeDbus) -> FakeBus {
        FakeBus {
            file: fake.file,
            log: fake.log,
            recorded: RefCell::new(fake.recorded),
            watches: BTreeMap::new(),
            users: BTreeMap::new(),
            carried: fake.names.keys().cloned().collect(),
            names: fake.names,
        }
    }
}

impl Backend for FakeBus {
    fn call(&mut self, _id: u64, request: &Request) -> Outcome {
        self.record_line(&call_line(request));
        match self.lookup(request) {
            Err(reply) => Outcome::Now(self.properties_answer(request).unwrap_or(reply)),
            Ok(method) => match &method.behaviour {
                Behaviour::Hangs => Outcome::Later,
                Behaviour::Answer(values) => {
                    let (values, descriptors) = fake_descriptors(values);
                    let reply = Reply { name: String::new(), message: String::new(), values, descriptors };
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
        Some(FakeDbus {
            file: self.file.clone(),
            log: self.log.clone(),
            recorded: self.recorded.borrow().clone(),
            names: self.names.clone(),
        })
    }

    fn connected(&self) -> bool {
        true
    }

    fn watch(&mut self, id: u64, watch: &Watch) -> Option<Update> {
        let users = self.users.entry(watch.clone()).or_insert(0);
        *users += 1;
        let first = *users == 1;
        self.watches.insert(id, watch.clone());
        if first {
            self.record_line(&watch_line("DbusWatch", watch));
        }
        self.current(watch)
    }

    fn unwatch(&mut self, id: u64) {
        let Some(watch) = self.watches.remove(&id) else {
            return;
        };
        let users = self.users.get_mut(&watch).expect("an open watch is counted");
        *users -= 1;
        if *users == 0 {
            self.users.remove(&watch);
            self.record_line(&watch_line("DbusUnwatch", &watch));
        }
    }

    fn happen(&mut self, event: &FakeEvent) -> Vec<(u64, Update)> {
        self.happen_now(&event.what)
    }

    fn own(&mut self, name: &str) -> Vec<(u64, Update)> {
        if self.names.contains_key(name) {
            self.carried.remove(name);
            return Vec::new();
        }
        let waiting = self.file.services.get(name).is_some_and(|s| s.bus == Bus::Session && s.running);
        let state = if waiting { NameState::Waiting } else { NameState::Owned };
        self.names.insert(name.to_string(), state);
        self.record_line(&own_line(name, state));
        if waiting {
            crate::logged_eprintln!(
                "warning[W0022]: dbus: the name `{name}` belongs to another program; \
                 the shell takes it over when it is free"
            );
            return Vec::new();
        }
        let mut updates = self.owns_updates(name);
        updates.extend(self.names_updates());
        updates
    }

    fn owns_name(&self, name: &str) -> bool {
        self.names.get(name) == Some(&NameState::Owned)
    }

    fn ready(&mut self) -> Vec<(u64, Update)> {
        let carried = std::mem::take(&mut self.carried);
        let mut updates = Vec::new();
        for name in carried {
            self.names.remove(&name);
            self.record_line(&json!({"DbusRelease": {"name": name}}).to_string());
            updates.extend(self.owns_updates(&name));
        }
        if !updates.is_empty() {
            updates.extend(self.names_updates());
        }
        updates
    }

    fn emit(&mut self, bus: u64, path: &str, interface: &str, name: &str, args: &[Value]) {
        let mut body = json!({"path": path, "interface": interface, "name": name, "args": args});
        insert_bus(&mut body, bus);
        self.record_line(&json!({"DbusEmit": body}).to_string());
    }
}

impl FakeBus {
    /// `Get` and `GetAll` of the properties interface, when the file does not declare them: a real service answers them
    /// from its properties, so the fake does too, with their current values (`set` events included). None for any other
    /// call, or when the service or its object is not on the bus.
    fn properties_answer(&self, request: &Request) -> Option<Reply> {
        if request.interface != "org.freedesktop.DBus.Properties" {
            return None;
        }
        let bus = Bus::of(request.bus);
        let object = self
            .file
            .services
            .get(&request.service)
            .filter(|s| s.bus == bus && s.running)?
            .objects
            .get(&request.path)?;
        let no_interface = |iface: &str| {
            let message = format!("no interface `{iface}` at `{}`", request.path);
            Reply::error(UNKNOWN_INTERFACE, &message)
        };
        match (request.method.as_str(), request.args.as_slice()) {
            ("Get", [Value::Str(iface), Value::Str(name)]) => Some(match object.get(iface) {
                None => no_interface(iface),
                Some(body) => match body.properties.get(name) {
                    Some(value) => Reply {
                        name: String::new(),
                        message: String::new(),
                        values: vec![Value::Variant(Box::new(value.clone()))],
                        descriptors: Vec::new(),
                    },
                    None => Reply::error(UNKNOWN_PROPERTY, &format!("no property `{name}` in `{iface}`")),
                },
            }),
            ("GetAll", [Value::Str(iface)]) => Some(match object.get(iface) {
                None => no_interface(iface),
                Some(body) => {
                    let entries = body
                        .properties
                        .iter()
                        .map(|(name, value)| (Value::Str(name.clone()), Value::Variant(Box::new(value.clone()))))
                        .collect();
                    Reply {
                        name: String::new(),
                        message: String::new(),
                        values: vec![Value::Dict("s".into(), "v".into(), entries)],
                        descriptors: Vec::new(),
                    }
                }
            }),
            _ => None,
        }
    }

    /// The method that the call names, or the error that the file gives for a name it does not have. A service that is not
    /// running is not on the bus: its name is unknown.
    fn lookup(&self, request: &Request) -> Result<&Method, Reply> {
        let bus = Bus::of(request.bus);
        let Some(service) = self.file.services.get(&request.service).filter(|s| s.bus == bus && s.running) else {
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

    /// The unique name of the service `service`: `:1.N`, N being its place in the sorted services of the file, from 1.
    fn sender_of(&self, service: &str) -> String {
        let place = self.file.services.keys().position(|name| name == service).map_or(0, |i| i + 1);
        format!(":1.{place}")
    }

    /// The well-known names on the bus `bus`, sorted: those of the running services, and on the session bus those the
    /// shell owns (a waited name is not on the bus yet).
    fn running_names(&self, bus: u64) -> Vec<String> {
        let kind = Bus::of(bus);
        let mut names: BTreeSet<String> = self
            .file
            .services
            .iter()
            .filter(|(_, s)| s.bus == kind && s.running)
            .map(|(name, _)| name.clone())
            .collect();
        if kind == Bus::Session {
            names.extend(self.names.iter().filter(|(_, s)| **s == NameState::Owned).map(|(name, _)| name.clone()));
        }
        names.into_iter().collect()
    }

    /// The update of the watch `Owns` of `name`, whether the shell owns it now.
    fn owns_updates(&self, name: &str) -> Vec<(u64, Update)> {
        let owned = self.owns_name(name);
        self.watches
            .iter()
            .filter(|(_, watch)| matches!(watch, Watch::Owns { name: n } if n == name))
            .map(|(id, _)| (*id, Update::Owns(owned)))
            .collect()
    }

    /// The update of each watch of the names of the session bus.
    fn names_updates(&self) -> Vec<(u64, Update)> {
        let names = self.running_names(0);
        self.watches
            .iter()
            .filter(|(_, watch)| matches!(watch, Watch::Names { bus: 0 }))
            .map(|(id, _)| (*id, Update::Names(names.clone())))
            .collect()
    }

    /// The value of a property now: None if its service is not running on the bus `bus`, or it has no such property.
    fn property_of(&self, bus: u64, service: &str, path: &str, interface: &str, name: &str) -> Option<Value> {
        let found = self.file.services.get(service).filter(|s| s.bus == Bus::of(bus) && s.running)?;
        found.objects.get(path)?.get(interface)?.properties.get(name).cloned()
    }

    /// What a watch says now: a property's value, the names of its bus. A signal is no state, so it has none.
    fn current(&self, watch: &Watch) -> Option<Update> {
        match watch {
            Watch::Property { bus, service, path, interface, name } => {
                Some(Update::Property(self.property_of(*bus, service, path, interface, name)))
            }
            Watch::Names { bus } => Some(Update::Names(self.running_names(*bus))),
            Watch::Owns { name } => Some(Update::Owns(self.owns_name(name))),
            Watch::Signal { .. } => None,
        }
    }

    /// The updates that an event of the script causes now, by watch id. A stopped service's event does nothing.
    fn happen_now(&mut self, what: &FakeWhat) -> Vec<(u64, Update)> {
        match what {
            FakeWhat::Start(service) | FakeWhat::Stop(service) => {
                let running = matches!(what, FakeWhat::Start(_));
                let Some(found) = self.file.services.get_mut(service) else {
                    return Vec::new();
                };
                found.running = running;
                let bus = found.bus.number();
                let mut updates = Vec::new();
                // A name the shell waits for is taken when its service leaves the bus (#265).
                if !running && bus == 0 && self.names.get(service) == Some(&NameState::Waiting) {
                    self.names.insert(service.clone(), NameState::Owned);
                    self.record_line(&own_line(service, NameState::Owned));
                    updates.extend(self.owns_updates(service));
                }
                let affected: Vec<(u64, Watch)> = self
                    .watches
                    .iter()
                    .filter(|(_, watch)| match watch {
                        Watch::Property { bus: b, service: s, .. } => *b == bus && s == service,
                        Watch::Names { bus: b } => *b == bus,
                        Watch::Signal { .. } | Watch::Owns { .. } => false,
                    })
                    .map(|(id, watch)| (*id, watch.clone()))
                    .collect();
                updates.extend(affected.into_iter().filter_map(|(id, watch)| self.current(&watch).map(|u| (id, u))));
                updates
            }
            FakeWhat::Set { service, path, interface, name, value } => {
                let Some(found) = self.file.services.get_mut(service).filter(|s| s.running) else {
                    return Vec::new();
                };
                let bus = found.bus.number();
                if let Some(body) = found.objects.get_mut(path).and_then(|i| i.get_mut(interface)) {
                    body.properties.insert(name.clone(), value.clone());
                }
                let affected: Vec<(u64, Watch)> = self
                    .watches
                    .iter()
                    .filter(|(_, watch)| {
                        matches!(watch, Watch::Property { bus: b, service: s, path: p, interface: i, name: n }
                        if *b == bus && s == service && p == path && i == interface && n == name)
                    })
                    .map(|(id, watch)| (*id, watch.clone()))
                    .collect();
                let mut updates: Vec<(u64, Update)> =
                    affected.into_iter().filter_map(|(id, watch)| self.current(&watch).map(|u| (id, u))).collect();
                // A real service announces the change with a signal, which a program can watch itself (#426).
                updates.extend(self.happen_now(&FakeWhat::Signal {
                    service: service.clone(),
                    path: path.clone(),
                    interface: PROPERTIES.into(),
                    name: "PropertiesChanged".into(),
                    args: vec![
                        Value::Str(interface.clone()),
                        Value::Dict(
                            "s".into(),
                            "v".into(),
                            vec![(Value::Str(name.clone()), Value::Variant(Box::new(value.clone())))],
                        ),
                        Value::Array("s".into(), Vec::new()),
                    ],
                }));
                updates
            }
            FakeWhat::Call { .. } | FakeWhat::Cover { .. } => Vec::new(),
            FakeWhat::Signal { service, path, interface, name, args } => {
                let Some(found) = self.file.services.get(service).filter(|s| s.running) else {
                    return Vec::new();
                };
                let bus = found.bus.number();
                let sender = self.sender_of(service);
                let update = |_: &Watch| Update::Signal {
                    sender: sender.clone(),
                    path: path.clone(),
                    interface: interface.clone(),
                    name: name.clone(),
                    args: args.clone(),
                };
                self.watches
                    .iter()
                    .filter(|(_, watch)| match watch {
                        Watch::Signal { bus: b, service: s, path: p, interface: i, name: n } => {
                            *b == bus
                                && (s.is_empty() || s == service)
                                && (p.is_empty() || p == path)
                                && (i.is_empty() || i == interface)
                                && (n.is_empty() || n == name)
                        }
                        _ => false,
                    })
                    .map(|(id, watch)| (*id, update(watch)))
                    .collect()
            }
        }
    }
}

/// The values of an answer of the file, and its descriptors: each `Fd` of the file is a descriptor of the fake (`Fake`), and
/// the number in the file means nothing (ADR 0116). The value names the descriptor by its place in the answer.
fn fake_descriptors(values: &[Value]) -> (Vec<Value>, Vec<Descriptor>) {
    let mut values = values.to_vec();
    let mut count: i64 = 0;
    for value in &mut values {
        value::each_fd(value, &mut |k| {
            count += 1;
            *k = count;
        });
    }
    (values, vec![Descriptor::Fake; count as usize])
}

/// The line of `--fake-log` for a descriptor that a program holds (`tag` is `DbusHoldFd`) or releases (`DbusReleaseFd`): the
/// call that brought it, with the fields of `DbusCall` and no arguments (ADR 0116).
pub fn descriptor_line(tag: &str, call: &Request) -> String {
    let bus = Bus::of(call.bus);
    serde_json::json!({tag: {
        "bus": bus.name(),
        "service": call.service,
        "path": call.path,
        "interface": call.interface,
        "method": call.method,
    }})
    .to_string()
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
    let bus = Bus::of(request.bus);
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

/// The line of `--fake-log` for an own of the shell: the name, and whether it is owned or waited for (#265).
fn own_line(name: &str, state: NameState) -> String {
    let state = if state == NameState::Owned { "owned" } else { "waiting" };
    json!({"DbusOwn": {"name": name, "state": state}}).to_string()
}

/// The line of `--fake-log` for a served interface at `path` on the bus `bus` (0 session, 1 system): a line of the system bus
/// starts with `"bus":"System"` (#297).
pub fn serve_line_on(bus: u64, path: &str, interface: &str) -> String {
    let mut body = json!({"path": path, "interface": interface});
    insert_bus(&mut body, bus);
    json!({"DbusServe": body}).to_string()
}

/// The field `"bus":"System"` first in a log body, for a line of the system bus (#297); the session bus has none.
fn insert_bus(body: &mut serde_json::Value, bus: u64) {
    if bus == 0 {
        return;
    }
    let mut with_bus = serde_json::Map::new();
    with_bus.insert("bus".to_string(), json!("System"));
    for (key, value) in body.as_object().cloned().unwrap_or_default() {
        with_bus.insert(key, value);
    }
    *body = serde_json::Value::Object(with_bus);
}

/// The line of `--fake-log` for the reply that the shell sends to a call of another program (#265): its sender, object,
/// interface and method, and the values of the answer or its error.
#[cfg(test)]
pub fn reply_line(sender: &str, path: &str, interface: &str, method: &str, reply: &Reply) -> String {
    reply_line_on(0, "DbusReply", sender, path, interface, method, reply)
}

/// As `reply_line`, for the bus `bus` (#297), and with the tag `tag`: `DbusReply` for the answer, or `DbusOpen` for a call
/// that a handler left open (the same fields, and no values or error).
pub fn reply_line_on(
    bus: u64,
    tag: &str,
    sender: &str,
    path: &str,
    interface: &str,
    method: &str,
    reply: &Reply,
) -> String {
    let mut body = json!({"sender": sender, "path": path, "interface": interface, "method": method});
    if reply.name.is_empty() {
        body["values"] = json!(reply.values);
    } else {
        body["error"] = json!({"name": reply.name, "message": reply.message});
    }
    insert_bus(&mut body, bus);
    json!({tag: body}).to_string()
}

/// The line of `--fake-log` for a call that a handler of a later answer left open (#297): the same fields as `DbusReply`,
/// without the answer.
pub fn open_line_on(bus: u64, sender: &str, path: &str, interface: &str, method: &str) -> String {
    let mut body = json!({"sender": sender, "path": path, "interface": interface, "method": method});
    insert_bus(&mut body, bus);
    json!({"DbusOpen": body}).to_string()
}

/// The line of `--fake-log` for a watch that begins (`tag` `DbusWatch`) or ends (`DbusUnwatch`): `{"DbusWatch": {"kind":
/// "property"|"names"|"signal", "bus": .., ...}}`, with the names of the watch.
fn watch_line(tag: &str, watch: &Watch) -> String {
    let body = match watch {
        Watch::Property { bus, service, path, interface, name } => serde_json::json!({
            "kind": "property",
            "bus": Bus::of(*bus).name(),
            "service": service,
            "path": path,
            "interface": interface,
            "name": name,
        }),
        Watch::Names { bus } => serde_json::json!({"kind": "names", "bus": Bus::of(*bus).name()}),
        Watch::Owns { name } => serde_json::json!({"kind": "owns", "name": name}),
        Watch::Signal { bus, service, path, interface, name } => serde_json::json!({
            "kind": "signal",
            "bus": Bus::of(*bus).name(),
            "service": service,
            "path": path,
            "interface": interface,
            "name": name,
        }),
    };
    format!("{{\"{tag}\": {body}}}")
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

    /// A file with two services: `org.example.A` (on the session bus, with a property `Title` = "x") and
    /// `org.example.B` (on the system bus, not running at the start), each at `/a` in `org.example.Iface`, plus `events`.
    fn script(events: &str) -> String {
        format!(
            r#"{{"services": {{
                "org.example.A": {{"objects": {{"/a": {{"org.example.Iface": {{"properties": {{"Title": {{"Str": "x"}}}}}}}}}}}},
                "org.example.B": {{"bus": "system", "running": false,
                    "objects": {{"/a": {{"org.example.Iface": {{"properties": {{"Level": {{"Int32": 4}}}}}}}}}}}}
            }}, "events": [{events}]}}"#
        )
    }

    #[test]
    fn a_service_is_running_unless_the_file_says_it_is_not() {
        let file = parse_fake_dbus(&script("")).expect("a valid script");
        assert!(file.services["org.example.A"].running);
        assert!(!file.services["org.example.B"].running);
    }

    #[test]
    fn an_event_has_exactly_one_of_its_four_keys() {
        let set = r#"{"after_ms": 1, "set": {"service": "org.example.A", "path": "/a", "interface": "org.example.Iface",
                      "name": "Title", "value": {"Str": "y"}}}"#;
        assert!(parse_fake_dbus(&script(set)).is_ok());
        let both = r#"{"after_ms": 1, "start": "org.example.A", "stop": "org.example.A"}"#;
        let why = parse_fake_dbus(&script(both)).expect_err("two keys are refused");
        assert!(why.contains("exactly one"), "{why}");
        let none = r#"{"after_ms": 1}"#;
        assert!(parse_fake_dbus(&script(none)).expect_err("no key is refused").contains("exactly one"));
        let late = r#"{"after_ms": -5, "start": "org.example.A"}"#;
        assert!(parse_fake_dbus(&script(late)).expect_err("a negative time").contains("not negative"));
    }

    #[test]
    fn an_event_names_a_service_of_the_file_and_a_declared_property() {
        let stranger = r#"{"after_ms": 1, "stop": "org.example.Nope"}"#;
        assert!(parse_fake_dbus(&script(stranger)).expect_err("an unknown service").contains("not a service"));
        let undeclared = r#"{"after_ms": 1, "set": {"service": "org.example.A", "path": "/a",
                             "interface": "org.example.Iface", "name": "Other", "value": {"Bool": true}}}"#;
        let why = parse_fake_dbus(&script(undeclared)).expect_err("an undeclared property");
        assert!(why.contains("has no property `Other`"), "{why}");
        let bad_name = r#"{"after_ms": 1, "signal": {"service": "org.example.A", "path": "/a",
                           "interface": "org.example.Iface", "name": "1Bad"}}"#;
        assert!(parse_fake_dbus(&script(bad_name)).is_err(), "a signal name is a member name");
    }

    #[test]
    fn a_property_of_the_file_has_a_valid_name_and_value() {
        let bad = r#"{"services": {"org.example.A": {"objects": {"/a": {"org.example.Iface": {"properties": {
                      "Title": {"Array": ["i", [{"Str": "x"}]]}}}}}}}}"#;
        let why = parse_fake_dbus(bad).expect_err("the value is checked");
        assert!(why.contains("element 1"), "{why}");
    }

    fn fake_of(text: &str) -> FakeBus {
        FakeBus::new(FakeDbus {
            file: parse_fake_dbus(text).expect("a valid script"),
            log: None,
            recorded: Vec::new(),
            names: BTreeMap::new(),
        })
    }

    fn property(bus: u64, service: &str, name: &str) -> Watch {
        Watch::Property {
            bus,
            service: service.to_string(),
            path: "/a".to_string(),
            interface: "org.example.Iface".to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn a_property_is_read_now_and_absent_for_a_service_that_is_not_running() {
        let mut bus = fake_of(&script(""));
        assert_eq!(
            bus.watch(1, &property(0, "org.example.A", "Title")),
            Some(Update::Property(Some(Value::Str("x".into()))))
        );
        assert_eq!(
            bus.watch(2, &property(1, "org.example.B", "Level")),
            Some(Update::Property(None)),
            "not running: none"
        );
        assert_eq!(
            bus.watch(3, &property(0, "org.example.A", "Gone")),
            Some(Update::Property(None)),
            "no such property"
        );
    }

    #[test]
    fn a_set_changes_the_property_and_announces_it_and_an_equal_set_is_one_update() {
        let mut bus = fake_of(&script(""));
        bus.watch(1, &property(0, "org.example.A", "Title"));
        let set = FakeWhat::Set {
            service: "org.example.A".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Title".into(),
            value: Value::Str("y".into()),
        };
        assert_eq!(bus.happen_now(&set), vec![(1, Update::Property(Some(Value::Str("y".into()))))]);
        assert_eq!(
            bus.current(&property(0, "org.example.A", "Title")),
            Some(Update::Property(Some(Value::Str("y".into()))))
        );
    }

    /// A program that watches `PropertiesChanged` itself, as `kachel/media` does, sees a `set` too (#426).
    #[test]
    fn a_set_sends_the_signal_of_the_change_to_those_who_watch_it() {
        let mut bus = fake_of(&script(""));
        let watch = |interface: &str| Watch::Signal {
            bus: 0,
            service: "org.example.A".into(),
            path: "/a".into(),
            interface: interface.into(),
            name: "PropertiesChanged".into(),
        };
        bus.watch(1, &watch(PROPERTIES));
        bus.watch(2, &watch("org.example.Iface"));
        let updates = bus.happen_now(&FakeWhat::Set {
            service: "org.example.A".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Title".into(),
            value: Value::Str("y".into()),
        });
        let [(1, Update::Signal { path, interface, name, args, .. })] = updates.as_slice() else {
            panic!("one signal for the watch of the properties, not {updates:?}");
        };
        assert_eq!((path.as_str(), interface.as_str(), name.as_str()), ("/a", PROPERTIES, "PropertiesChanged"));
        let changed = vec![(Value::Str("Title".into()), Value::Variant(Box::new(Value::Str("y".into()))))];
        assert_eq!(
            args,
            &vec![
                Value::Str("org.example.Iface".into()),
                Value::Dict("s".into(), "v".into(), changed),
                Value::Array("s".into(), Vec::new()),
            ]
        );
    }

    #[test]
    fn a_stopped_service_keeps_its_properties_and_a_signal_or_set_of_it_does_nothing() {
        let mut bus = fake_of(&script(""));
        bus.watch(1, &property(0, "org.example.A", "Title"));
        let stop = FakeWhat::Stop("org.example.A".into());
        assert_eq!(bus.happen_now(&stop), vec![(1, Update::Property(None))], "the property goes with the service");
        let set = FakeWhat::Set {
            service: "org.example.A".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Title".into(),
            value: Value::Str("z".into()),
        };
        assert!(bus.happen_now(&set).is_empty(), "a set of a stopped service does nothing");
        assert_eq!(
            bus.happen_now(&FakeWhat::Start("org.example.A".into())),
            vec![(1, Update::Property(Some(Value::Str("x".into()))))]
        );
    }

    #[test]
    fn the_names_of_a_bus_are_the_running_services_sorted() {
        let mut bus = fake_of(&script(""));
        assert_eq!(bus.watch(1, &Watch::Names { bus: 1 }), Some(Update::Names(Vec::new())), "B is not running");
        assert_eq!(
            bus.happen_now(&FakeWhat::Start("org.example.B".into())),
            vec![(1, Update::Names(vec!["org.example.B".into()]))]
        );
        assert_eq!(bus.watch(2, &Watch::Names { bus: 0 }), Some(Update::Names(vec!["org.example.A".into()])));
    }

    #[test]
    fn a_signal_goes_to_the_matches_with_its_sender_and_an_empty_name_matches_anything() {
        let mut bus = fake_of(&script(""));
        let exact = Watch::Signal {
            bus: 0,
            service: "org.example.A".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Ping".into(),
        };
        let anything = Watch::Signal {
            bus: 0,
            service: String::new(),
            path: String::new(),
            interface: String::new(),
            name: String::new(),
        };
        let elsewhere = Watch::Signal {
            bus: 0,
            service: "org.example.A".into(),
            path: "/b".into(),
            interface: String::new(),
            name: String::new(),
        };
        bus.watch(1, &exact);
        bus.watch(2, &anything);
        bus.watch(3, &elsewhere);
        let signal = FakeWhat::Signal {
            service: "org.example.A".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Ping".into(),
            args: vec![Value::Int32(1)],
        };
        let sent = Update::Signal {
            sender: ":1.1".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Ping".into(),
            args: vec![Value::Int32(1)],
        };
        assert_eq!(bus.happen_now(&signal), vec![(1, sent.clone()), (2, sent)]);
    }

    #[test]
    fn a_signal_of_a_stopped_service_is_not_sent() {
        let mut bus = fake_of(&script(""));
        let anything = Watch::Signal {
            bus: 1,
            service: String::new(),
            path: String::new(),
            interface: String::new(),
            name: String::new(),
        };
        bus.watch(1, &anything);
        let signal = FakeWhat::Signal {
            service: "org.example.B".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Ping".into(),
            args: Vec::new(),
        };
        assert!(bus.happen_now(&signal).is_empty());
    }

    #[test]
    fn a_match_begins_with_its_first_user_and_ends_with_its_last() {
        let mut bus = fake_of(&script(""));
        bus.watch(1, &property(0, "org.example.A", "Title"));
        bus.watch(2, &property(0, "org.example.A", "Title"));
        bus.unwatch(1);
        assert_eq!(bus.recorded.borrow().iter().filter(|l| l.contains("DbusUnwatch")).count(), 0, "one user is left");
        bus.unwatch(2);
        let log = bus.recorded.borrow().clone();
        assert_eq!(log.iter().filter(|l| l.starts_with(r#"{"DbusWatch""#)).count(), 1, "one match began: {log:?}");
        assert_eq!(log.iter().filter(|l| l.starts_with(r#"{"DbusUnwatch""#)).count(), 1, "one match ended: {log:?}");
    }

    /// A file with `org.example.A` running (session) and `org.example.B` not running, both with `/a` and `Echo`.
    fn names_file() -> String {
        r#"{"services": {
            "org.example.A": {"objects": {"/a": {"org.example.Iface": {"methods": {"Echo": {"answer": []}}}}}},
            "org.example.B": {"running": false,
                "objects": {"/a": {"org.example.Iface": {"methods": {"Echo": {"answer": []}}}}}}
        }, "events": []}"#
            .to_string()
    }

    fn own_lines(bus: &FakeBus) -> Vec<String> {
        bus.recorded.borrow().iter().filter(|l| l.starts_with(r#"{"DbusOwn""#)).cloned().collect()
    }

    #[test]
    fn a_name_of_a_running_service_is_waited_for_and_a_free_one_is_owned() {
        let mut bus = fake_of(&names_file());
        bus.own("org.example.A");
        bus.own("org.example.B");
        bus.own("org.example.B");
        assert_eq!(
            own_lines(&bus),
            vec![
                r#"{"DbusOwn":{"name":"org.example.A","state":"waiting"}}"#.to_string(),
                r#"{"DbusOwn":{"name":"org.example.B","state":"owned"}}"#.to_string(),
            ],
            "a name is asked for once"
        );
        assert!(!bus.owns_name("org.example.A"), "the first owner keeps the name");
        assert!(bus.owns_name("org.example.B"));
        assert_eq!(bus.watch(1, &Watch::Owns { name: "org.example.A".into() }), Some(Update::Owns(false)));
        assert_eq!(
            bus.watch(2, &Watch::Names { bus: 0 }),
            Some(Update::Names(vec!["org.example.A".into(), "org.example.B".into()])),
            "the names the shell owns are listed"
        );
    }

    #[test]
    fn a_waited_name_is_taken_when_its_service_stops_and_a_later_start_does_nothing() {
        let mut bus = fake_of(&names_file());
        bus.own("org.example.A");
        bus.watch(1, &Watch::Owns { name: "org.example.A".into() });
        let stop = FakeWhat::Stop("org.example.A".into());
        assert_eq!(bus.happen_now(&stop), vec![(1, Update::Owns(true))]);
        assert!(bus.owns_name("org.example.A"));
        assert_eq!(
            own_lines(&bus).last().map(String::as_str),
            Some(r#"{"DbusOwn":{"name":"org.example.A","state":"owned"}}"#)
        );
        assert!(
            bus.happen_now(&FakeWhat::Start("org.example.A".into())).is_empty(),
            "the owner of the name is the shell now"
        );
        assert!(bus.owns_name("org.example.A"));
    }

    #[test]
    fn ready_releases_the_carried_names_that_the_new_main_did_not_own_again() {
        let names = BTreeMap::from([
            ("org.example.A".to_string(), NameState::Waiting),
            ("org.example.B".to_string(), NameState::Owned),
        ]);
        let file = parse_fake_dbus(&names_file()).expect("a valid script");
        let mut bus = FakeBus::new(FakeDbus { file, log: None, recorded: Vec::new(), names });
        bus.own("org.example.B");
        bus.watch(1, &Watch::Owns { name: "org.example.A".into() });
        let updates = bus.ready();
        assert_eq!(updates, vec![(1, Update::Owns(false))], "A is not owned again: it is released");
        assert!(bus.recorded.borrow().iter().any(|l| l == r#"{"DbusRelease":{"name":"org.example.A"}}"#));
        assert!(bus.owns_name("org.example.B"), "a name owned again is kept");
    }

    #[test]
    fn a_call_on_the_system_bus_names_no_service_and_its_lines_say_so() {
        let file = parse_fake_dbus(
            r#"{"services": {}, "events": [
                {"after_ms": 5, "call": {"bus": "system", "path": "/org/example/Agent",
                    "interface": "org.example.Agent", "method": "Confirm", "args": [{"Str": "x"}]}},
                {"after_ms": 6, "call": {"bus": "system", "service": "org.example.A", "path": "/a", "method": "M"}}]}"#,
        )
        .expect("a call on the system bus may name no service");
        let FakeWhat::Call { bus, service, .. } = &file.events[0].what else { panic!("a call event") };
        assert_eq!((*bus, service.as_str()), (Bus::System, ""), "the call reaches the shell's system bus");
        let FakeWhat::Call { bus, service, .. } = &file.events[1].what else { panic!("a call event") };
        assert_eq!((*bus, service.as_str()), (Bus::System, "org.example.A"), "a service given there is kept");
        let line = reply_line_on(1, "DbusOpen", ":1.100", "/a", "", "M", &Reply::error(SERVICE_UNKNOWN, "no owner"));
        assert!(line.starts_with(r#"{"DbusOpen":{"bus":"System","sender":":1.100","path":"/a""#), "{line}");
        let served = serve_line_on(1, "/a", "org.example.Iface");
        assert_eq!(served, r#"{"DbusServe":{"bus":"System","path":"/a","interface":"org.example.Iface"}}"#);
        assert_eq!(
            serve_line_on(0, "/a", "org.example.Iface"),
            r#"{"DbusServe":{"path":"/a","interface":"org.example.Iface"}}"#
        );
    }

    #[test]
    fn a_call_on_the_session_bus_names_its_service() {
        let text = r#"{"services": {}, "events": [{"after_ms": 5, "call": {"path": "/a", "method": "M"}}]}"#;
        let error = parse_fake_dbus(text).expect_err("a session call needs its service");
        assert!(error.contains("names no `service`"), "{error}");
    }

    #[test]
    fn a_call_to_a_name_the_shell_does_not_own_is_refused_by_the_reply_line() {
        let line = reply_line(":1.100", "/a", "", "Echo", &Reply::error(SERVICE_UNKNOWN, "no owner"));
        assert_eq!(
            line,
            concat!(
                r##"{"DbusReply":{"sender":":1.100","path":"/a","interface":"","method":"Echo","##,
                r##""error":{"name":"org.freedesktop.DBus.Error.ServiceUnknown","message":"no owner"}}}"##
            )
        );
    }

    #[test]
    fn a_call_event_has_the_names_it_needs_and_its_defaults() {
        let call = r#"{"after_ms": 1, "call": {"service": "org.example.A", "path": "/a", "method": "Echo"}}"#;
        let file = parse_fake_dbus(&script(call)).expect("the interface and the arguments may be missing");
        let FakeWhat::Call { interface, args, sender, .. } = &file.events[0].what else { panic!("a call event") };
        assert_eq!((interface.as_str(), args.len(), sender.as_str()), ("", 0, ":1.100"));
        let bad = r#"{"after_ms": 1, "call": {"service": "example", "path": "/a", "method": "Echo"}}"#;
        assert!(parse_fake_dbus(&script(bad)).is_err(), "a bus name is dotted");
        let stray =
            r#"{"after_ms": 1, "call": {"service": "org.example.A", "path": "/a", "method": "Echo", "extra": 1}}"#;
        assert!(parse_fake_dbus(&script(stray)).is_err(), "an unknown key is refused");
    }

    /// A file whose `/a` has `org.example.Iface` with the properties `Title` and `Level`, and `/b` has a `GetAll` of its own
    /// (a declared method wins over the properties).
    fn props_script() -> String {
        r#"{"services": {"org.example.A": {"objects": {
            "/a": {"org.example.Iface": {"properties": {"Title": {"Str": "x"}, "Level": {"Int32": 4}}},
                   "org.freedesktop.DBus.Properties": {"methods": {}}},
            "/b": {"org.example.Iface": {"properties": {"Title": {"Str": "y"}}},
                   "org.freedesktop.DBus.Properties": {"methods": {"GetAll": {"answer": [{"Str": "own"}]}}}}
        }}}}"#
            .to_string()
    }

    /// A call of `method` with `args` on `path` of `org.example.A`, on the properties interface.
    fn props_call(path: &str, method: &str, args: Vec<Value>) -> Request {
        Request {
            bus: 0,
            service: "org.example.A".into(),
            path: path.into(),
            interface: "org.freedesktop.DBus.Properties".into(),
            method: method.into(),
            args,
        }
    }

    /// The answer of a call that is answered at once.
    fn now(bus: &mut FakeBus, request: &Request) -> Reply {
        match bus.call(0, request) {
            Outcome::Now(reply) => reply,
            other => panic!("the call is answered at once: {other:?}"),
        }
    }

    #[test]
    fn get_and_getall_answer_from_the_declared_properties_like_a_real_service() {
        let mut bus = fake_of(&props_script());
        let title = props_call("/a", "Get", vec![Value::Str("org.example.Iface".into()), Value::Str("Title".into())]);
        assert_eq!(now(&mut bus, &title).values, vec![Value::Variant(Box::new(Value::Str("x".into())))]);
        let all = props_call("/a", "GetAll", vec![Value::Str("org.example.Iface".into())]);
        let dict = Value::Dict(
            "s".into(),
            "v".into(),
            vec![
                (Value::Str("Level".into()), Value::Variant(Box::new(Value::Int32(4)))),
                (Value::Str("Title".into()), Value::Variant(Box::new(Value::Str("x".into())))),
            ],
        );
        assert_eq!(now(&mut bus, &all).values, vec![dict], "GetAll is one a{{sv}}, the properties sorted by name");
    }

    #[test]
    fn a_property_or_an_interface_that_is_not_declared_is_the_error_of_a_real_service() {
        let mut bus = fake_of(&props_script());
        let gone = props_call("/a", "Get", vec![Value::Str("org.example.Iface".into()), Value::Str("Gone".into())]);
        assert_eq!(now(&mut bus, &gone).name, UNKNOWN_PROPERTY);
        let nothing = props_call("/a", "GetAll", vec![Value::Str("org.example.Nope".into())]);
        assert_eq!(now(&mut bus, &nothing).name, UNKNOWN_INTERFACE);
    }

    #[test]
    fn a_declared_getall_wins_over_the_properties() {
        let mut bus = fake_of(&props_script());
        let all = props_call("/b", "GetAll", vec![Value::Str("org.example.Iface".into())]);
        assert_eq!(now(&mut bus, &all).values, vec![Value::Str("own".into())]);
    }

    #[test]
    fn a_set_is_seen_by_the_next_get_all() {
        let mut bus = fake_of(&props_script());
        let set = FakeWhat::Set {
            service: "org.example.A".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Title".into(),
            value: Value::Str("z".into()),
        };
        bus.happen_now(&set);
        let title = props_call("/a", "Get", vec![Value::Str("org.example.Iface".into()), Value::Str("Title".into())]);
        assert_eq!(now(&mut bus, &title).values, vec![Value::Variant(Box::new(Value::Str("z".into())))]);
    }
}
