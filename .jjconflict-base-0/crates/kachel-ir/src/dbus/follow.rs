//! The protocol of the watches of the real bus (ADR 0102, #263 part B), as a state machine without I/O. `real.rs` feeds it
//! what the bus says (`Input`) and does what it asks (`Out`): the matches, the owners of names, the reads of properties,
//! the names on the bus. Every request has a number that is unique for the whole process (`Follow::next`), and an owner
//! has a generation that changes with each change of owner, so an answer to a request that is no longer wanted finds
//! nothing. The order of the requests is the order of `Out`, and the I/O sends them in that order.

use std::collections::{BTreeMap, BTreeSet};

use super::value::Value;
use super::watch::{Update, Watch};

const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// A request that the bus must get.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// `AddMatch` with this rule, on the bus.
    AddMatch(String),
    /// `RemoveMatch` with this rule, on the bus.
    RemoveMatch(String),
    /// `GetNameOwner` of `service`; its answer carries `gen`.
    GetNameOwner { service: String, gen: u64 },
    /// `Get` of a property, sent to `owner` (a unique name); its answer carries `watch` and `num`.
    Get { watch: u64, num: u64, owner: String, path: String, interface: String, name: String },
    /// `ListNames`; its answer carries `watch` and `num`.
    ListNames { watch: u64, num: u64 },
}

/// What the bus answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// The owner of `service` (None: there is none). `gen` is the generation the request had.
    Owner { service: String, gen: u64, owner: Option<String> },
    /// The value of a `Get` (the variant taken off), or None when the read failed.
    Property { watch: u64, num: u64, value: Option<Value> },
    /// The names of `ListNames`, unique names included.
    Names { watch: u64, num: u64, names: Vec<String> },
}

/// A signal that came from the bus, as plain data.
#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    /// The unique name of the sender (`org.freedesktop.DBus` for the bus itself).
    pub sender: String,
    pub path: String,
    pub interface: String,
    pub name: String,
    pub args: Vec<Value>,
}

/// What the I/O tells the state machine.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// A watch starts, under its number.
    Watch(u64, Watch),
    /// The watch with this number ends.
    Unwatch(u64),
    /// A connection is made: the matches and the reads of all open watches are made again.
    Connected,
    /// The connection is lost: the values are absent, and nothing is sent until `Connected`.
    Lost,
    Signal(Signal),
    Answer(Answer),
}

/// What the state machine asks for, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Send(Call),
    /// The watch `id` has a new value (or a new signal).
    Emit(u64, Update),
}

/// The protocol of the open watches of one bus.
#[derive(Default)]
pub struct Follow {
    /// The last number given to a request or a generation.
    next: u64,
    connected: bool,
    watches: BTreeMap<u64, Entry>,
    /// The matches on the bus, by their rule text, with the number of open watches that use each.
    rules: BTreeMap<String, usize>,
    /// The owners of the names that an open watch uses.
    owners: BTreeMap<String, Owner>,
}

/// An open watch: what it watches, its matches, and its state.
struct Entry {
    watch: Watch,
    rules: Vec<String>,
    state: State,
}

enum State {
    /// A property: the read that is open, if any.
    Property {
        read: Option<Read>,
    },
    /// The names: the list once it is read (None before), the number of the open `ListNames`, and the changes that
    /// came before its answer, in order.
    Names {
        list: Option<BTreeSet<String>>,
        asked: Option<u64>,
        changes: Vec<(String, String)>,
    },
    Signal,
}

/// A read of a property that is open: its number, and the generation of the owner it was sent to.
#[derive(Clone, Copy)]
struct Read {
    num: u64,
    gen: u64,
}

/// The owner of a name: `known` is None while `GetNameOwner` is open. `Some(None)` means no owner.
/// The signals for the handlers of `on_signal` that come meanwhile are `waiting`, by watch and sender: they are passed on
/// when the owner turns out to be their sender.
struct Owner {
    gen: u64,
    known: Option<Option<String>>,
    waiting: Vec<(u64, String, Update)>,
}

impl Follow {
    pub fn new() -> Follow {
        Follow::default()
    }

    /// The next number of a request or a generation.
    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Feeds one input and returns what must happen because of it.
    pub fn step(&mut self, input: Input) -> Vec<Out> {
        let mut out = Vec::new();
        match input {
            Input::Watch(id, watch) => self.begin(id, watch, &mut out),
            Input::Unwatch(id) => self.end(id, &mut out),
            Input::Connected => self.connect(&mut out),
            Input::Lost => self.lose(&mut out),
            Input::Signal(signal) => self.signal(signal, &mut out),
            Input::Answer(answer) => self.answer(answer, &mut out),
        }
        out
    }

    /// Opens the watch `id`: its matches are counted (and sent when connected), then its reads start.
    fn begin(&mut self, id: u64, watch: Watch, out: &mut Vec<Out>) {
        // An owner watch is kept by the bus thread itself (`real.rs`, the names of its state): it has no match here.
        if let Watch::Owns { .. } = watch {
            return;
        }
        let rules = rules_of(&watch);
        for rule in &rules {
            let count = self.rules.entry(rule.clone()).or_insert(0);
            *count += 1;
            if *count == 1 && self.connected {
                out.push(Out::Send(Call::AddMatch(rule.clone())));
            }
        }
        let state = match watch {
            Watch::Property { .. } => State::Property { read: None },
            Watch::Names { .. } => State::Names { list: None, asked: None, changes: Vec::new() },
            Watch::Signal { .. } => State::Signal,
            Watch::Owns { .. } => unreachable!("an owner watch is returned above"),
        };
        self.watches.insert(id, Entry { watch, rules, state });
        if self.connected {
            self.ask(id, out);
        }
    }

    /// Ends the watch `id`: its matches end with the last watch that uses them, and the owner of a name that no watch
    /// uses is forgotten. An answer to the watch that comes later finds nothing.
    fn end(&mut self, id: u64, out: &mut Vec<Out>) {
        let Some(entry) = self.watches.remove(&id) else {
            return;
        };
        for rule in &entry.rules {
            let count = self.rules.get_mut(rule).expect("a rule of an open watch is counted");
            *count -= 1;
            if *count == 0 {
                self.rules.remove(rule);
                if self.connected {
                    out.push(Out::Send(Call::RemoveMatch(rule.clone())));
                }
            }
        }
        if let Some(service) = service_of(&entry.watch) {
            if !self.watches.values().any(|other| service_of(&other.watch) == Some(service)) {
                self.owners.remove(service);
            }
        }
    }

    /// The connection is made: the matches of the open watches are sent, and each watch asks again (its owner, its read,
    /// or the names). The matches come first, so that a change of owner after the read is not missed.
    fn connect(&mut self, out: &mut Vec<Out>) {
        if self.connected {
            return;
        }
        self.connected = true;
        for rule in self.rules.keys() {
            out.push(Out::Send(Call::AddMatch(rule.clone())));
        }
        let ids: Vec<u64> = self.watches.keys().copied().collect();
        for id in ids {
            self.ask(id, out);
        }
    }

    /// The connection is lost: the owners are forgotten, every value is absent, and the names are empty. The watches stay
    /// open; their matches are made again by `connect`.
    fn lose(&mut self, out: &mut Vec<Out>) {
        if !self.connected {
            return;
        }
        self.connected = false;
        self.owners.clear();
        for (id, entry) in self.watches.iter_mut() {
            match &mut entry.state {
                State::Property { read } => {
                    *read = None;
                    out.push(Out::Emit(*id, Update::Property(None)));
                }
                State::Names { list, asked, changes } => {
                    *list = None;
                    *asked = None;
                    changes.clear();
                    out.push(Out::Emit(*id, Update::Names(Vec::new())));
                }
                State::Signal => {}
            }
        }
    }

    /// Starts what the watch `id` needs from the bus: its names (`ListNames`), or the owner of its service and then its
    /// read. Nothing is sent while the connection is lost.
    fn ask(&mut self, id: u64, out: &mut Vec<Out>) {
        let Some(entry) = self.watches.get(&id) else {
            return;
        };
        if let State::Names { asked, list, .. } = &entry.state {
            if asked.is_none() && list.is_none() {
                let num = self.number();
                if let Some(Entry { state: State::Names { asked, .. }, .. }) = self.watches.get_mut(&id) {
                    *asked = Some(num);
                }
                out.push(Out::Send(Call::ListNames { watch: id, num }));
            }
            return;
        }
        if let Some(service) = service_of(&entry.watch).map(str::to_string) {
            self.want_owner(&service, out);
            self.read(id, out);
        }
    }

    /// Makes sure the owner of `service` is known or asked. A unique name is its own owner.
    fn want_owner(&mut self, service: &str, out: &mut Vec<Out>) {
        if self.owners.contains_key(service) {
            return;
        }
        let gen = self.number();
        if service.starts_with(':') {
            self.owners.insert(
                service.to_string(),
                Owner { gen, known: Some(Some(service.to_string())), waiting: Vec::new() },
            );
        } else {
            self.owners.insert(service.to_string(), Owner { gen, known: None, waiting: Vec::new() });
            out.push(Out::Send(Call::GetNameOwner { service: service.to_string(), gen }));
        }
    }

    /// Starts the read of the property of watch `id`, when its owner is known: `Get` goes to the owner. A read that is
    /// open is superseded: its answer is dropped.
    fn read(&mut self, id: u64, out: &mut Vec<Out>) {
        let Some(entry) = self.watches.get(&id) else {
            return;
        };
        let Watch::Property { service, path, interface, name, .. } = &entry.watch else {
            return;
        };
        let Some(Owner { gen, known: Some(Some(owner)), .. }) = self.owners.get(service) else {
            return;
        };
        let (gen, owner) = (*gen, owner.clone());
        let call = (path.clone(), interface.clone(), name.clone());
        let num = self.number();
        if let Some(Entry { state: State::Property { read }, .. }) = self.watches.get_mut(&id) {
            *read = Some(Read { num, gen });
        }
        let (path, interface, name) = call;
        out.push(Out::Send(Call::Get { watch: id, num, owner, path, interface, name }));
    }

    /// A signal from the bus: a change of owner first (it applies to every watch of the name), then each watch that the
    /// signal concerns, in the order of the watches.
    fn signal(&mut self, signal: Signal, out: &mut Vec<Out>) {
        let owner_change = owner_change_of(&signal);
        if let Some((name, new)) = &owner_change {
            // What waits for the owner came before this change, so its sender is compared with the old owner.
            if let Some(Value::Str(old)) = signal.args.get(1) {
                self.pass_on(name, old, &mut *out);
            }
            self.change_owner(name, new);
        }
        let ids: Vec<u64> = self.watches.keys().copied().collect();
        for id in ids {
            let Some(entry) = self.watches.get(&id) else {
                continue;
            };
            match entry.watch {
                Watch::Property { .. } => self.signal_property(id, &signal, owner_change.as_ref(), out),
                Watch::Names { .. } => self.signal_names(id, owner_change.as_ref(), out),
                Watch::Signal { .. } => self.signal_plain(id, &signal, out),
                Watch::Owns { .. } => {}
            }
        }
    }

    /// The signal as it concerns the property of watch `id`: the change of its owner, or a `PropertiesChanged` of its
    /// owner with its name (a value is the change, an invalidated name is read again).
    fn signal_property(
        &mut self,
        id: u64,
        signal: &Signal,
        owner_change: Option<&(String, String)>,
        out: &mut Vec<Out>,
    ) {
        let Some(entry) = self.watches.get(&id) else {
            return;
        };
        let Watch::Property { service, path, interface, name, .. } = &entry.watch else {
            return;
        };
        let (service, path, interface, name) = (service.clone(), path.clone(), interface.clone(), name.clone());
        if let Some((changed, new)) = owner_change {
            if *changed == service {
                self.set_read(id, None);
                if new.is_empty() {
                    out.push(Out::Emit(id, Update::Property(None)));
                } else {
                    self.read(id, out);
                }
            }
            return;
        }
        if !from_owner(self, &service, &signal.sender) || signal.path != path {
            return;
        }
        if signal.interface != PROPERTIES || signal.name != "PropertiesChanged" {
            return;
        }
        if !matches!(signal.args.first(), Some(Value::Str(text)) if *text == interface) {
            return;
        }
        if let Some(value) = changed_of(signal.args.get(1), &name) {
            self.set_read(id, None);
            out.push(Out::Emit(id, Update::Property(Some(value))));
        } else if invalidated_of(signal.args.get(2), &name) {
            self.read(id, out);
        }
    }

    /// The owner change as it concerns the names of watch `id`: it is applied to the list, or kept for its answer.
    fn signal_names(&mut self, id: u64, owner_change: Option<&(String, String)>, out: &mut Vec<Out>) {
        let Some((name, new)) = owner_change else {
            return;
        };
        let Some(Entry { state: State::Names { list, changes, .. }, .. }) = self.watches.get_mut(&id) else {
            return;
        };
        match list {
            Some(set) => {
                apply(set, name, new);
                out.push(Out::Emit(id, Update::Names(set.iter().cloned().collect())));
            }
            None => changes.push((name.clone(), new.clone())),
        }
    }

    /// The signal as it concerns the handler of watch `id`: it is passed on when it matches the watch's sender, path,
    /// interface and name (an empty part matches anything).
    fn signal_plain(&mut self, id: u64, signal: &Signal, out: &mut Vec<Out>) {
        let Some(entry) = self.watches.get(&id) else {
            return;
        };
        let Watch::Signal { service, path, interface, name, .. } = &entry.watch else {
            return;
        };
        let matched = (path.is_empty() || *path == signal.path)
            && (interface.is_empty() || *interface == signal.interface)
            && (name.is_empty() || *name == signal.name);
        if !matched {
            return;
        }
        let update = Update::Signal {
            sender: signal.sender.clone(),
            path: signal.path.clone(),
            interface: signal.interface.clone(),
            name: signal.name.clone(),
            args: signal.args.clone(),
        };
        if service.is_empty() || from_owner(self, service, &signal.sender) {
            out.push(Out::Emit(id, update));
            return;
        }
        let service = service.clone();
        if let Some(Owner { known: None, waiting, .. }) = self.owners.get_mut(&service) {
            waiting.push((id, signal.sender.clone(), update));
        }
    }

    /// Sets the open read of the property of watch `id` (None: no read is open).
    fn set_read(&mut self, id: u64, read: Option<Read>) {
        if let Some(Entry { state: State::Property { read: open }, .. }) = self.watches.get_mut(&id) {
            *open = read;
        }
    }

    /// Passes on the signals that waited for the owner of `name`: those that `owner` sent, to the watches still open.
    fn pass_on(&mut self, name: &str, owner: &str, out: &mut Vec<Out>) {
        let Some(entry) = self.owners.get_mut(name) else {
            return;
        };
        for (id, sender, update) in std::mem::take(&mut entry.waiting) {
            if sender == owner && self.watches.contains_key(&id) {
                out.push(Out::Emit(id, update));
            }
        }
    }

    /// The owner of `name` changed to `new` (empty: none). Its generation changes, so an answer about the old owner is
    /// dropped. Only a name that a watch uses has an owner to change.
    fn change_owner(&mut self, name: &str, new: &str) {
        if !self.owners.contains_key(name) {
            return;
        }
        let gen = self.number();
        let known = if new.is_empty() { None } else { Some(new.to_string()) };
        self.owners.insert(name.to_string(), Owner { gen, known: Some(known), waiting: Vec::new() });
    }

    /// An answer of the bus. An answer whose request is no longer wanted is dropped.
    fn answer(&mut self, answer: Answer, out: &mut Vec<Out>) {
        match answer {
            Answer::Owner { service, gen, owner } => {
                let Some(entry) = self.owners.get_mut(&service) else {
                    return;
                };
                if entry.gen != gen || entry.known.is_some() {
                    return;
                }
                entry.known = Some(owner.clone());
                self.pass_on(&service, owner.as_deref().unwrap_or(""), out);
                let ids: Vec<u64> = self
                    .watches
                    .iter()
                    .filter(|(_, e)| matches!(&e.watch, Watch::Property { service: s, .. } if *s == service))
                    .map(|(id, _)| *id)
                    .collect();
                for id in ids {
                    self.read(id, out);
                }
            }
            Answer::Property { watch, num, value } => {
                let Some(entry) = self.watches.get_mut(&watch) else {
                    return;
                };
                let (Watch::Property { service, .. }, State::Property { read }) = (&entry.watch, &mut entry.state)
                else {
                    return;
                };
                match *read {
                    Some(open) if open.num == num => {}
                    _ => return,
                }
                let gen = read.map(|open| open.gen);
                *read = None;
                let current = self.owners.get(service.as_str()).map(|owner| owner.gen);
                if current != gen {
                    return;
                }
                out.push(Out::Emit(watch, Update::Property(value)));
            }
            Answer::Names { watch, num, names } => {
                let Some(entry) = self.watches.get_mut(&watch) else {
                    return;
                };
                let State::Names { list, asked, changes } = &mut entry.state else {
                    return;
                };
                if *asked != Some(num) {
                    return;
                }
                *asked = None;
                let mut set: BTreeSet<String> = names.into_iter().filter(|n| !n.starts_with(':')).collect();
                for (name, new) in changes.drain(..) {
                    apply(&mut set, &name, &new);
                }
                out.push(Out::Emit(watch, Update::Names(set.iter().cloned().collect())));
                *list = Some(set);
            }
        }
    }
}

/// The rules of the matches of a watch, as the bus takes them. A watch that uses a name also matches the change of that
/// name's owner (`NameOwnerChanged`).
pub fn rules_of(watch: &Watch) -> Vec<String> {
    match watch {
        Watch::Property { service, path, interface, .. } => vec![
            format!(
                "type='signal',sender='{service}',path='{path}',interface='{PROPERTIES}',\
                 member='PropertiesChanged',arg0='{interface}'"
            ),
            owner_rule(service),
        ],
        Watch::Names { .. } => {
            vec![format!("type='signal',sender='{BUS}',path='{BUS_PATH}',interface='{BUS}',member='NameOwnerChanged'")]
        }
        // An owner watch has no match: the bus thread follows the names of its own (`state.rs`).
        Watch::Owns { .. } => Vec::new(),
        Watch::Signal { service, path, interface, name, .. } => {
            let mut parts = vec!["type='signal'".to_string()];
            if !service.is_empty() {
                parts.push(format!("sender='{service}'"));
            }
            if !path.is_empty() {
                parts.push(format!("path='{path}'"));
            }
            if !interface.is_empty() {
                parts.push(format!("interface='{interface}'"));
            }
            if !name.is_empty() {
                parts.push(format!("member='{name}'"));
            }
            let mut rules = vec![parts.join(",")];
            if !service.is_empty() {
                rules.push(owner_rule(service));
            }
            rules
        }
    }
}

/// The rule of the changes of the owner of `service`.
fn owner_rule(service: &str) -> String {
    format!(
        "type='signal',sender='{BUS}',path='{BUS_PATH}',interface='{BUS}',member='NameOwnerChanged',arg0='{service}'"
    )
}

/// The name a watch uses for its owner, if it has one.
fn service_of(watch: &Watch) -> Option<&str> {
    match watch {
        Watch::Property { service, .. } => Some(service),
        Watch::Signal { service, .. } if !service.is_empty() => Some(service),
        _ => None,
    }
}

/// The name and the new owner of a `NameOwnerChanged` signal of the bus.
fn owner_change_of(signal: &Signal) -> Option<(String, String)> {
    if signal.sender != BUS || signal.interface != BUS || signal.name != "NameOwnerChanged" {
        return None;
    }
    match signal.args.as_slice() {
        [Value::Str(name), Value::Str(_), Value::Str(new)] => Some((name.clone(), new.clone())),
        _ => None,
    }
}

/// Whether `sender` is the owner of `service` as far as it is known. A unique name is its own owner. A name whose owner
/// is not known yet (its `GetNameOwner` is open) is nobody's.
fn from_owner(follow: &Follow, service: &str, sender: &str) -> bool {
    if service.starts_with(':') {
        return service == sender;
    }
    matches!(follow.owners.get(service), Some(Owner { known: Some(Some(owner)), .. }) if owner == sender)
}

/// The value of `name` in the changed dict of a `PropertiesChanged`: the variant taken off.
fn changed_of(dict: Option<&Value>, name: &str) -> Option<Value> {
    let Some(Value::Dict(_, _, entries)) = dict else {
        return None;
    };
    entries.iter().find_map(|(key, value)| match (key, value) {
        (Value::Str(key), Value::Variant(inner)) if key == name => Some((**inner).clone()),
        _ => None,
    })
}

/// Whether `name` is in the invalidated names of a `PropertiesChanged`.
fn invalidated_of(names: Option<&Value>, name: &str) -> bool {
    match names {
        Some(Value::Array(_, items)) => items.iter().any(|item| matches!(item, Value::Str(text) if text == name)),
        _ => false,
    }
}

/// Applies the owner change of `name` to a set of names: a unique name is not in the list.
fn apply(set: &mut BTreeSet<String>, name: &str, new: &str) {
    if name.starts_with(':') {
        return;
    }
    if new.is_empty() {
        set.remove(name);
    } else {
        set.insert(name.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE: &str = "org.example.A";
    const OWNER: &str = ":1.5";
    const NEW_OWNER: &str = ":1.9";

    fn property(name: &str) -> Watch {
        Watch::Property {
            bus: 0,
            service: SERVICE.into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: name.into(),
        }
    }

    fn names() -> Watch {
        Watch::Names { bus: 0 }
    }

    fn on_signal(service: &str, name: &str) -> Watch {
        Watch::Signal {
            bus: 0,
            service: service.into(),
            path: String::new(),
            interface: String::new(),
            name: name.into(),
        }
    }

    fn owner_changed(name: &str, old: &str, new: &str) -> Input {
        Input::Signal(Signal {
            sender: BUS.into(),
            path: BUS_PATH.into(),
            interface: BUS.into(),
            name: "NameOwnerChanged".into(),
            args: vec![Value::Str(name.into()), Value::Str(old.into()), Value::Str(new.into())],
        })
    }

    fn changed(sender: &str, name: &str, value: Option<Value>, invalidated: &[&str]) -> Input {
        let entries = match value {
            Some(v) => vec![(Value::Str(name.into()), Value::Variant(Box::new(v)))],
            None => Vec::new(),
        };
        Input::Signal(Signal {
            sender: sender.into(),
            path: "/a".into(),
            interface: PROPERTIES.into(),
            name: "PropertiesChanged".into(),
            args: vec![
                Value::Str("org.example.Iface".into()),
                Value::Dict("s".into(), "v".into(), entries),
                Value::Array("s".into(), invalidated.iter().map(|s| Value::Str((*s).into())).collect()),
            ],
        })
    }

    fn owner_answer(gen: u64, owner: Option<&str>) -> Input {
        Input::Answer(Answer::Owner { service: SERVICE.into(), gen, owner: owner.map(str::to_string) })
    }

    fn read_answer(num: u64, value: Option<Value>) -> Input {
        Input::Answer(Answer::Property { watch: 1, num, value })
    }

    /// The sends of `out`, without the emits.
    fn sends(out: &[Out]) -> Vec<Call> {
        out.iter()
            .filter_map(|o| match o {
                Out::Send(call) => Some(call.clone()),
                Out::Emit(..) => None,
            })
            .collect()
    }

    fn emits(out: &[Out]) -> Vec<(u64, Update)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Emit(id, update) => Some((*id, update.clone())),
                Out::Send(_) => None,
            })
            .collect()
    }

    /// The generation of the `GetNameOwner` that `out` sends.
    fn owner_gen(out: &[Out]) -> u64 {
        match sends(out).iter().find_map(|c| match c {
            Call::GetNameOwner { gen, .. } => Some(*gen),
            _ => None,
        }) {
            Some(gen) => gen,
            None => panic!("a GetNameOwner was expected: {out:?}"),
        }
    }

    fn get_num(out: &[Out]) -> u64 {
        match sends(out).iter().find_map(|c| match c {
            Call::Get { num, .. } => Some(*num),
            _ => None,
        }) {
            Some(num) => num,
            None => panic!("a Get was expected: {out:?}"),
        }
    }

    /// A connected follow with the property watch 1, whose owner is `OWNER` and whose value is read once: the read is
    /// answered with `value`.
    fn connected_with_value(value: &str) -> Follow {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let out = follow.step(Input::Watch(1, property("Title")));
        let gen = owner_gen(&out);
        let out = follow.step(owner_answer(gen, Some(OWNER)));
        let num = get_num(&out);
        let out = follow.step(read_answer(num, Some(Value::Str(value.into()))));
        assert_eq!(emits(&out), vec![(1, Update::Property(Some(Value::Str(value.into()))))]);
        follow
    }

    #[test]
    fn a_property_is_read_from_its_owner_after_the_matches_and_the_owner() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let out = follow.step(Input::Watch(1, property("Title")));
        let rule = rules_of(&property("Title"));
        assert_eq!(
            sends(&out),
            vec![
                Call::AddMatch(rule[0].clone()),
                Call::AddMatch(rule[1].clone()),
                Call::GetNameOwner { service: SERVICE.into(), gen: owner_gen(&out) },
            ],
            "the matches come first, then the owner: no Get before the owner is known"
        );
        assert!(emits(&out).is_empty(), "nothing is emitted before the read");
    }

    #[test]
    fn a_service_without_an_owner_is_never_read() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let out = follow.step(Input::Watch(1, property("Title")));
        let gen = owner_gen(&out);
        let out = follow.step(owner_answer(gen, None));
        assert!(sends(&out).is_empty(), "no owner, no Get: a Get would start the service");
        assert!(emits(&out).is_empty());
    }

    #[test]
    fn a_change_with_a_value_is_the_value_and_an_error_of_the_read_is_none() {
        let mut follow = connected_with_value("a");
        let out = follow.step(changed(OWNER, "Title", Some(Value::Str("b".into())), &[]));
        assert_eq!(emits(&out), vec![(1, Update::Property(Some(Value::Str("b".into()))))]);
        let out = follow.step(changed(OWNER, "Title", None, &["Title"]));
        let num = get_num(&out);
        let out = follow.step(read_answer(num, None));
        assert_eq!(emits(&out), vec![(1, Update::Property(None))], "a read that fails is none");
    }

    #[test]
    fn an_invalidated_name_is_read_again_and_twice_only_the_last_read_counts() {
        let mut follow = connected_with_value("a");
        let first = follow.step(changed(OWNER, "Title", None, &["Title"]));
        let first_num = get_num(&first);
        let second = follow.step(changed(OWNER, "Title", None, &["Title"]));
        let second_num = get_num(&second);
        assert_ne!(first_num, second_num, "each read has its own number");
        assert!(emits(&follow.step(read_answer(first_num, Some(Value::Str("old".into()))))).is_empty());
        assert_eq!(
            emits(&follow.step(read_answer(second_num, Some(Value::Str("new".into()))))),
            vec![(1, Update::Property(Some(Value::Str("new".into()))))]
        );
    }

    #[test]
    fn a_change_with_a_value_while_a_read_is_open_drops_the_read() {
        let mut follow = connected_with_value("a");
        let out = follow.step(changed(OWNER, "Title", None, &["Title"]));
        let num = get_num(&out);
        let out = follow.step(changed(OWNER, "Title", Some(Value::Str("b".into())), &[]));
        assert_eq!(emits(&out), vec![(1, Update::Property(Some(Value::Str("b".into()))))]);
        assert!(emits(&follow.step(read_answer(num, Some(Value::Str("stale".into()))))).is_empty());
    }

    #[test]
    fn an_owner_that_changes_while_a_read_is_open_drops_the_read_and_reads_the_new_owner() {
        let mut follow = connected_with_value("a");
        let out = follow.step(changed(OWNER, "Title", None, &["Title"]));
        let old_num = get_num(&out);
        let out = follow.step(owner_changed(SERVICE, OWNER, NEW_OWNER));
        let new_num = get_num(&out);
        assert_ne!(old_num, new_num);
        assert!(emits(&follow.step(read_answer(old_num, Some(Value::Str("old owner".into()))))).is_empty());
        assert_eq!(
            emits(&follow.step(read_answer(new_num, Some(Value::Str("new owner".into()))))),
            vec![(1, Update::Property(Some(Value::Str("new owner".into()))))]
        );
    }

    #[test]
    fn a_service_that_goes_is_none_and_one_that_returns_is_read_again() {
        let mut follow = connected_with_value("a");
        let out = follow.step(owner_changed(SERVICE, OWNER, ""));
        assert_eq!(emits(&out), vec![(1, Update::Property(None))]);
        assert!(sends(&out).is_empty(), "a service that is gone is not read");
        let out = follow.step(owner_changed(SERVICE, "", NEW_OWNER));
        let num = get_num(&out);
        assert_eq!(emits(&follow.step(read_answer(num, Some(Value::Str("back".into()))))).len(), 1);
    }

    #[test]
    fn a_change_from_another_sender_is_not_the_property() {
        let mut follow = connected_with_value("a");
        let out = follow.step(changed(":1.77", "Title", Some(Value::Str("x".into())), &[]));
        assert!(emits(&out).is_empty(), "only the owner's change counts");
    }

    #[test]
    fn an_answer_about_an_owner_of_an_earlier_generation_is_dropped() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let out = follow.step(Input::Watch(1, property("Title")));
        let old_gen = owner_gen(&out);
        follow.step(owner_changed(SERVICE, "", NEW_OWNER));
        let out = follow.step(owner_answer(old_gen, None));
        assert!(sends(&out).is_empty(), "the old answer is no answer of the new owner");
    }

    #[test]
    fn two_watches_of_one_match_count_it_and_the_match_ends_with_the_last() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        follow.step(Input::Watch(1, property("Title")));
        let out = follow.step(Input::Watch(2, property("Title")));
        assert!(!sends(&out).iter().any(|c| matches!(c, Call::AddMatch(_))), "the same match is not made twice");
        let out = follow.step(Input::Unwatch(1));
        assert!(sends(&out).is_empty(), "the second watch still uses the matches");
        let out = follow.step(Input::Unwatch(2));
        let removed: Vec<Call> = sends(&out).into_iter().filter(|c| matches!(c, Call::RemoveMatch(_))).collect();
        assert_eq!(removed.len(), 2, "both matches end with the last watch");
    }

    #[test]
    fn an_answer_after_an_unwatch_is_dropped() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let out = follow.step(Input::Watch(1, property("Title")));
        let gen = owner_gen(&out);
        follow.step(Input::Unwatch(1));
        assert!(follow.step(owner_answer(gen, Some(OWNER))).is_empty(), "the watch is gone");
        assert!(follow.step(read_answer(1, Some(Value::Str("x".into())))).is_empty());
    }

    #[test]
    fn a_lost_connection_is_none_and_the_next_connection_reads_again() {
        let mut follow = connected_with_value("a");
        let out = follow.step(Input::Lost);
        assert_eq!(emits(&out), vec![(1, Update::Property(None))], "the value is gone with the bus");
        assert!(sends(&out).is_empty());
        let out = follow.step(Input::Connected);
        let rules: Vec<Call> = sends(&out).into_iter().filter(|c| matches!(c, Call::AddMatch(_))).collect();
        assert_eq!(rules.len(), 2, "the matches are made again");
        let gen = owner_gen(&out);
        let out = follow.step(owner_answer(gen, Some(NEW_OWNER)));
        let num = get_num(&out);
        assert_eq!(
            emits(&follow.step(read_answer(num, Some(Value::Str("again".into()))))),
            vec![(1, Update::Property(Some(Value::Str("again".into()))))]
        );
    }

    #[test]
    fn an_answer_of_the_lost_connection_is_dropped_after_the_next_one_is_made() {
        let mut follow = connected_with_value("a");
        let out = follow.step(changed(OWNER, "Title", None, &["Title"]));
        let old_num = get_num(&out);
        follow.step(Input::Lost);
        follow.step(Input::Connected);
        assert!(emits(&follow.step(read_answer(old_num, Some(Value::Str("old".into()))))).is_empty());
    }

    #[test]
    fn a_watch_made_while_the_connection_is_lost_asks_when_it_is_made() {
        let mut follow = Follow::new();
        let out = follow.step(Input::Watch(1, property("Title")));
        assert!(sends(&out).is_empty(), "nothing is sent without a connection");
        let out = follow.step(Input::Connected);
        assert!(sends(&out).iter().any(|c| matches!(c, Call::GetNameOwner { .. })));
    }

    #[test]
    fn names_changed_before_the_answer_of_list_names_are_applied_to_it() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let out = follow.step(Input::Watch(3, names()));
        let num = match sends(&out).as_slice() {
            [Call::AddMatch(_), Call::ListNames { num, .. }] => *num,
            other => panic!("the match and then ListNames: {other:?}"),
        };
        assert!(emits(&follow.step(owner_changed("org.example.B", "", ":1.4"))).is_empty(), "held until the list");
        let out = follow.step(owner_changed("org.example.C", "", ":1.6"));
        assert!(emits(&out).is_empty());
        let out = follow.step(Input::Answer(Answer::Names {
            watch: 3,
            num,
            names: vec!["org.example.A".into(), ":1.1".into(), "org.example.C".into()],
        }));
        assert_eq!(
            emits(&out),
            vec![(3, Update::Names(vec!["org.example.A".into(), "org.example.B".into(), "org.example.C".into()]))],
            "the names of the answer, then the changes in their order, without unique names"
        );
        let out = follow.step(owner_changed("org.example.A", ":1.1", ""));
        assert_eq!(emits(&out), vec![(3, Update::Names(vec!["org.example.B".into(), "org.example.C".into()]))]);
    }

    #[test]
    fn an_answer_of_list_names_that_is_not_wanted_is_dropped() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let out = follow.step(Input::Watch(3, names()));
        let num = match sends(&out).last() {
            Some(Call::ListNames { num, .. }) => *num,
            other => panic!("ListNames was expected: {other:?}"),
        };
        follow.step(Input::Lost);
        let out = follow.step(Input::Answer(Answer::Names { watch: 3, num, names: vec!["x".into()] }));
        assert!(emits(&out).is_empty(), "the list of a lost connection is no answer");
        assert_eq!(emits(&follow.step(Input::Lost)), Vec::new(), "a lost connection is said once");
    }

    #[test]
    fn a_signal_goes_to_each_handler_once_and_only_when_its_sender_is_the_owner() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let out = follow.step(Input::Watch(4, on_signal(SERVICE, "Ping")));
        let gen = owner_gen(&out);
        follow.step(owner_answer(gen, Some(OWNER)));
        follow.step(Input::Watch(5, on_signal("", "")));
        let ping = |sender: &str| {
            Input::Signal(Signal {
                sender: sender.into(),
                path: "/a".into(),
                interface: "org.example.Iface".into(),
                name: "Ping".into(),
                args: vec![Value::Int32(1)],
            })
        };
        let out = follow.step(ping(OWNER));
        let ids: Vec<u64> = emits(&out).iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec![4, 5], "each handler once, in the order of the watches");
        let out = follow.step(ping(":1.77"));
        let ids: Vec<u64> = emits(&out).iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec![5], "another sender reaches only the handler without a sender");
    }

    #[test]
    fn a_signal_that_comes_before_the_owner_is_known_waits_for_it() {
        let ping = |sender: &str| {
            Input::Signal(Signal {
                sender: sender.into(),
                path: "/a".into(),
                interface: "org.example.Iface".into(),
                name: "Ping".into(),
                args: Vec::new(),
            })
        };
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let gen = owner_gen(&follow.step(Input::Watch(4, on_signal(SERVICE, "Ping"))));
        assert!(emits(&follow.step(ping(OWNER))).is_empty(), "the owner is not known yet");
        assert!(emits(&follow.step(ping(":1.77"))).is_empty());
        assert_eq!(emits(&follow.step(owner_answer(gen, Some(OWNER)))).len(), 1, "only the signal of the owner");
        assert_eq!(emits(&follow.step(ping(OWNER))).len(), 1, "the next one is passed on at once, and nothing twice");

        // The owner changes before the answer: the signal that waited is the old owner's.
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        follow.step(Input::Watch(4, on_signal(SERVICE, "Ping")));
        follow.step(ping(OWNER));
        assert_eq!(emits(&follow.step(owner_changed(SERVICE, OWNER, NEW_OWNER))).len(), 1);
    }

    #[test]
    fn a_signal_is_matched_by_its_path_and_name() {
        let mut follow = Follow::new();
        follow.step(Input::Connected);
        let watch = Watch::Signal {
            bus: 0,
            service: String::new(),
            path: "/b".into(),
            interface: String::new(),
            name: "Ping".into(),
        };
        follow.step(Input::Watch(6, watch));
        let out = follow.step(Input::Signal(Signal {
            sender: OWNER.into(),
            path: "/a".into(),
            interface: "x".into(),
            name: "Ping".into(),
            args: Vec::new(),
        }));
        assert!(emits(&out).is_empty(), "another path does not match");
    }
}
