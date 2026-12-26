//! The sources and matches of `kachel/dbus` (ADR 0102, #263): what a program watches on a bus (a property, the names, a
//! signal), what the backend tells about them, and where the news goes. The backend keeps the protocol and says the
//! value of a source; this file keeps the programs' side: a source's cell, the callbacks of `on_signal`, and the rule
//! that an equal value is no change.

use std::collections::BTreeMap;

use kachel_diag::Span;
use kachel_rt::{type_info, Owned};
use kachel_sema::Ty;

use super::value::{self, Value};
use crate::signal::NodeId;
use crate::EnumDef;

/// What a program watches. The bus is 0 for the session bus and 1 for the system bus. An empty name in a signal match
/// matches anything.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Watch {
    /// A property of an interface of an object of a service: the source `property`.
    Property { bus: u64, service: String, path: String, interface: String, name: String },
    /// The well-known names on a bus: the source `names`.
    Names { bus: u64 },
    /// The signals that match: `on_signal`.
    Signal { bus: u64, service: String, path: String, interface: String, name: String },
    /// Whether this shell owns the well-known name `name` on the session bus: the source `owns` (#265).
    Owns { name: String },
}

impl Watch {
    /// The bus of the watch.
    pub fn bus(&self) -> u64 {
        match self {
            Watch::Property { bus, .. } | Watch::Names { bus } | Watch::Signal { bus, .. } => *bus,
            Watch::Owns { .. } => 0,
        }
    }
}

/// What the backend tells about a watch. A property's value is None when there is none (the service is not on the bus,
/// or it has no such property). A signal is the one that came, with the unique name of its sender.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Property(Option<Value>),
    Names(Vec<String>),
    Signal {
        sender: String,
        path: String,
        interface: String,
        name: String,
        args: Vec<Value>,
    },
    /// Whether this shell owns the name of a `Watch::Owns` now.
    Owns(bool),
}

/// Where the news of a watch goes: a source's cell, or the handler of `on_signal` with the place it was called at.
#[derive(Clone)]
pub enum Target {
    Cell(NodeId),
    Callback { callback: Owned, span: Span },
}

/// A watch that is open: its target, the declaration of `dbus.Value` its values are built with, and the last value it
/// sent (for a property or the names: a value that comes again is no change).
pub struct Watched {
    pub watch: Watch,
    pub target: Target,
    pub value: EnumDef,
    last: Option<Update>,
}

impl Watched {
    /// A watch with `last` as the value its cell holds (None if it holds none, or for a signal).
    pub fn new(watch: Watch, target: Target, value: &EnumDef, last: Option<Update>) -> Watched {
        Watched { watch, target, value: value.clone(), last }
    }
}

/// What the loop does with an update: a cell is written, a handler is scheduled, or nothing.
pub enum Delivery {
    Write { cell: NodeId, value: Owned },
    Call { callback: Owned, args: Vec<Owned>, span: Span },
    Nothing,
}

/// The open watches of a session, by their id. The id is the number of the call that opened the watch, so an update of
/// an earlier generation finds nothing.
#[derive(Default)]
pub struct Watches {
    by_id: BTreeMap<u64, Watched>,
}

impl Watches {
    /// Opens the watch `id`.
    pub fn insert(&mut self, id: u64, watched: Watched) {
        self.by_id.insert(id, watched);
    }

    /// Whether no watch is open.
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Closes the watches whose cell is one of `cells`, and gives their ids back: the caller ends their matches on the
    /// bus.
    pub fn release_cells(&mut self, cells: &[NodeId]) -> Vec<u64> {
        let ids: Vec<u64> = self
            .by_id
            .iter()
            .filter(|(_, watched)| matches!(watched.target, Target::Cell(cell) if cells.contains(&cell)))
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            self.by_id.remove(id);
        }
        ids
    }

    /// The delivery of `update` to the watch `id`. An update of a watch that is not open is dropped. A value that is
    /// not well formed is no value (a property is None, a signal is dropped), and a property or the names that are
    /// equal to the last value sent are no change.
    pub fn deliver(&mut self, id: u64, update: Update) -> Delivery {
        let Some(watched) = self.by_id.get_mut(&id) else {
            return Delivery::Nothing;
        };
        match (&watched.watch, update) {
            (Watch::Property { .. }, Update::Property(value)) => {
                let value = value.filter(|v| value::answer_check(std::slice::from_ref(v)).is_ok());
                let update = Update::Property(value);
                if watched.last.as_ref() == Some(&update) {
                    return Delivery::Nothing;
                }
                let Update::Property(value) = &update else { unreachable!("built above") };
                let values: Vec<Value> = value.iter().cloned().collect();
                let cell = cell_of(watched);
                let value = value::array(&values, &watched.value);
                watched.last = Some(update);
                Delivery::Write { cell, value }
            }
            (Watch::Names { .. }, Update::Names(names)) => {
                let update = Update::Names(names);
                if watched.last.as_ref() == Some(&update) {
                    return Delivery::Nothing;
                }
                let Update::Names(names) = &update else { unreachable!("built above") };
                let value = value::string_array(names);
                let cell = cell_of(watched);
                watched.last = Some(update);
                Delivery::Write { cell, value }
            }
            (Watch::Signal { .. }, Update::Signal { sender, path, interface, name, args }) => {
                if value::answer_check(&args).is_err() {
                    return Delivery::Nothing;
                }
                let Target::Callback { callback, span } = &watched.target else {
                    return Delivery::Nothing;
                };
                let args = vec![
                    str_arg(&sender),
                    str_arg(&path),
                    str_arg(&interface),
                    str_arg(&name),
                    value::array(&args, &watched.value),
                ];
                Delivery::Call { callback: callback.clone(), args, span: *span }
            }
            (Watch::Owns { .. }, Update::Owns(owned)) => {
                let update = Update::Owns(owned);
                if watched.last.as_ref() == Some(&update) {
                    return Delivery::Nothing;
                }
                let Update::Owns(owned) = &update else { unreachable!("built above") };
                let value = owns_value(*owned);
                let cell = cell_of(watched);
                watched.last = Some(update);
                Delivery::Write { cell, value }
            }
            _ => Delivery::Nothing,
        }
    }
}

/// The value of a `bool` source: the word 1 or 0.
pub fn owns_value(owned: bool) -> Owned {
    Owned::new(vec![u64::from(owned)], type_info(&Ty::Bool))
}

/// The value a cell of an `owns` source starts with: the last update, or false while there is none.
pub fn owns_initial(last: Option<&Update>) -> Owned {
    owns_value(matches!(last, Some(Update::Owns(true))))
}

/// The cell of a watch that has one. A watch of a signal has none, and its updates never reach here.
fn cell_of(watched: &Watched) -> NodeId {
    match watched.target {
        Target::Cell(cell) => cell,
        Target::Callback { .. } => unreachable!("only a source has a cell"),
    }
}

/// A `string` argument of a handler.
fn str_arg(s: &str) -> Owned {
    Owned::new(vec![kachel_rt::str_new(s)], type_info(&Ty::Str))
}

/// The value a cell of a watch starts with: `last`, what `last_of` keeps of the first update, or none (an empty list).
pub fn initial(last: Option<&Update>, value: &EnumDef) -> Owned {
    match last {
        Some(Update::Names(names)) => value::string_array(names),
        Some(Update::Property(v)) => {
            let values: Vec<Value> = v.iter().cloned().collect();
            value::array(&values, value)
        }
        _ => value::array(&[], value),
    }
}

/// The value a watch that is open keeps as its last one: the update the backend knows at once, if it is a property or
/// the names, else none.
pub fn last_of(update: Option<Update>) -> Option<Update> {
    match update {
        Some(Update::Property(v)) => {
            Some(Update::Property(v.filter(|v| value::answer_check(std::slice::from_ref(v)).is_ok())))
        }
        Some(Update::Names(names)) => Some(Update::Names(names)),
        Some(Update::Owns(owned)) => Some(Update::Owns(owned)),
        _ => None,
    }
}

/// Checks the names of a watch before it is sent: a property needs its four names, a match its non-empty names.
pub fn check(watch: &Watch) -> Result<(), String> {
    match watch {
        Watch::Property { service, path, interface, name, .. } => {
            // The object's names are checked as a call's are; the property's name is a member of its own kind.
            value::check_names(service, path, interface, "Get")?;
            value::check_property_name(name)
        }
        Watch::Names { .. } => Ok(()),
        Watch::Signal { service, path, interface, name, .. } => value::check_match(service, path, interface, name),
        Watch::Owns { name } => value::check_bus_name(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbus::value::tests::installed;
    use kachel_diag::Pos;

    /// The declaration of `dbus.Value`, installed for this thread: the values here are built with it.
    fn value_def() -> EnumDef {
        installed()
    }

    fn span() -> Span {
        let at = Pos { line: 1, col: 1 };
        Span { start: at, end: at }
    }

    fn cell(word: u64) -> NodeId {
        NodeId::from_word(word)
    }

    fn property(name: &str) -> Watch {
        Watch::Property {
            bus: 0,
            service: "org.example.A".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: name.into(),
        }
    }

    fn signal() -> Watch {
        Watch::Signal {
            bus: 0,
            service: String::new(),
            path: String::new(),
            interface: String::new(),
            name: String::new(),
        }
    }

    fn callback() -> Owned {
        Owned::new(Vec::new(), type_info(&Ty::Unit))
    }

    #[test]
    fn an_owner_source_is_written_only_when_it_changes_and_starts_false() {
        let owns = Watch::Owns { name: "org.example.A".into() };
        assert_eq!(owns_initial(None).words(), &[0], "false while there is no update");
        let mut watches = Watches::default();
        watches.insert(1, Watched::new(owns, Target::Cell(cell(5)), &value_def(), None));
        let Delivery::Write { cell: written, value } = watches.deliver(1, Update::Owns(true)) else {
            panic!("the first owner is written");
        };
        assert_eq!((written, value.words()), (cell(5), &[1][..]));
        assert!(matches!(watches.deliver(1, Update::Owns(true)), Delivery::Nothing), "an equal value is no change");
        let Delivery::Write { value, .. } = watches.deliver(1, Update::Owns(false)) else {
            panic!("the name is lost");
        };
        assert_eq!(value.words(), &[0]);
    }

    #[test]
    fn a_name_that_is_asked_for_is_checked_as_a_bus_name() {
        assert!(check(&Watch::Owns { name: "org.example.A".into() }).is_ok());
        assert!(check(&Watch::Owns { name: "example".into() }).is_err(), "a single element");
        assert!(check(&Watch::Owns { name: ":1.5".into() }).is_err(), "a unique name");
    }

    #[test]
    fn a_value_that_comes_again_is_no_change() {
        let mut watches = Watches::default();
        watches.insert(1, Watched::new(property("Title"), Target::Cell(cell(5)), &value_def(), None));
        let title = Update::Property(Some(Value::Str("x".into())));
        assert!(matches!(watches.deliver(1, title.clone()), Delivery::Write { .. }), "the first value is written");
        assert!(matches!(watches.deliver(1, title), Delivery::Nothing), "an equal value is no change");
        let other = Update::Property(Some(Value::Str("y".into())));
        assert!(matches!(watches.deliver(1, other), Delivery::Write { .. }), "a new value is written");
        assert!(matches!(watches.deliver(1, Update::Property(None)), Delivery::Write { .. }), "none is a change too");
        assert!(matches!(watches.deliver(1, Update::Property(None)), Delivery::Nothing));
    }

    #[test]
    fn a_value_that_is_not_well_formed_is_none() {
        let mut watches = Watches::default();
        watches.insert(1, Watched::new(property("Title"), Target::Cell(cell(5)), &value_def(), None));
        let good = Update::Property(Some(Value::Str("x".into())));
        assert!(matches!(watches.deliver(1, good), Delivery::Write { .. }));
        // An array of `i` that holds a string: the service's answer is refused, and the source is none, not a panic.
        let bad = Value::Array("i".into(), vec![Value::Str("x".into())]);
        assert!(matches!(watches.deliver(1, Update::Property(Some(bad.clone()))), Delivery::Write { .. }));
        assert!(matches!(watches.deliver(1, Update::Property(Some(bad))), Delivery::Nothing), "none, then none again");
    }

    #[test]
    fn names_that_come_again_are_no_change() {
        let mut watches = Watches::default();
        watches.insert(1, Watched::new(Watch::Names { bus: 0 }, Target::Cell(cell(6)), &value_def(), None));
        let names = Update::Names(vec!["org.example.A".into()]);
        assert!(matches!(watches.deliver(1, names.clone()), Delivery::Write { .. }));
        assert!(matches!(watches.deliver(1, names), Delivery::Nothing));
        assert!(matches!(watches.deliver(1, Update::Names(Vec::new())), Delivery::Write { .. }));
    }

    #[test]
    fn a_signal_calls_its_handler_with_its_arguments_and_one_that_is_not_well_formed_is_dropped() {
        let mut watches = Watches::default();
        let target = Target::Callback { callback: callback(), span: span() };
        watches.insert(2, Watched::new(signal(), target, &value_def(), None));
        let sent = Update::Signal {
            sender: ":1.1".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Ping".into(),
            args: vec![Value::Int32(1)],
        };
        match watches.deliver(2, sent) {
            Delivery::Call { args, .. } => assert_eq!(args.len(), 5, "sender, path, interface, name and the arguments"),
            _ => panic!("the handler is called"),
        }
        let bad = Update::Signal {
            sender: ":1.1".into(),
            path: "/a".into(),
            interface: "org.example.Iface".into(),
            name: "Ping".into(),
            args: vec![Value::Array("i".into(), vec![Value::Str("x".into())])],
        };
        assert!(matches!(watches.deliver(2, bad), Delivery::Nothing), "a signal that is not well formed is dropped");
    }

    #[test]
    fn an_update_of_a_watch_that_is_not_open_is_dropped() {
        let mut watches = Watches::default();
        assert!(matches!(watches.deliver(9, Update::Names(Vec::new())), Delivery::Nothing));
    }

    #[test]
    fn releasing_a_cell_closes_its_watches_and_gives_their_ids_back() {
        let mut watches = Watches::default();
        watches.insert(1, Watched::new(property("Title"), Target::Cell(cell(5)), &value_def(), None));
        watches.insert(2, Watched::new(property("Other"), Target::Cell(cell(6)), &value_def(), None));
        watches.insert(
            3,
            Watched::new(signal(), Target::Callback { callback: callback(), span: span() }, &value_def(), None),
        );
        assert_eq!(watches.release_cells(&[cell(5)]), vec![1]);
        assert!(matches!(watches.deliver(1, Update::Property(None)), Delivery::Nothing), "a closed watch is dropped");
        assert!(!watches.is_empty(), "the other watches stay open");
        assert_eq!(watches.release_cells(&[cell(6)]), vec![2]);
    }

    #[test]
    fn a_name_is_checked_before_it_is_sent() {
        assert!(check(&property("Title")).is_ok());
        let why = check(&property("Ti-tle")).expect_err("a dash is not a member name");
        assert!(why.contains("is not a property name"), "{why}");
        assert!(check(&Watch::Names { bus: 0 }).is_ok());
        assert!(check(&signal()).is_ok(), "empty names match anything");
        let bad_service = Watch::Signal {
            bus: 0,
            service: "example".into(),
            path: String::new(),
            interface: String::new(),
            name: String::new(),
        };
        assert!(check(&bad_service).is_err(), "a bus name has a dot");
    }
}
