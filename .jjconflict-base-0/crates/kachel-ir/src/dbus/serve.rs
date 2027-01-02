//! The objects that the shell serves on the session bus (ADR 0102, #265), without I/O. `Served` holds the interfaces of
//! each path, in the order they were served. `route` finds the method that a call names, or the answer that the shell
//! gives itself: `Introspect`, `Peer` and `Properties` of every served object, and the standard errors. The loop calls
//! the handlers; this module only finds them. `H` is the handler of a method as the loop keeps it.

use crate::dbus::value::{self, Value};
use crate::dbus::Reply;
use std::collections::{BTreeMap, BTreeSet};

/// The standard D-Bus errors of a served object (ADR 0102, point 1).
const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
const UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
const UNKNOWN_PROPERTY: &str = "org.freedesktop.DBus.Error.UnknownProperty";
const PROPERTY_READ_ONLY: &str = "org.freedesktop.DBus.Error.PropertyReadOnly";
const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";

const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const PEER: &str = "org.freedesktop.DBus.Peer";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// The standard interfaces that every served object has, in the order of its introspection.
const STANDARD_INTERFACES: [&str; 3] = [INTROSPECTABLE, PEER, PROPERTIES];

/// The methods that the shell answers itself: the interface, the name, the signature of the arguments and of the
/// answer.
const STANDARD_METHODS: [(&str, &str, &str, &str); 6] = [
    (INTROSPECTABLE, "Introspect", "", "s"),
    (PEER, "Ping", "", ""),
    (PEER, "GetMachineId", "", "s"),
    (PROPERTIES, "Get", "ss", "v"),
    (PROPERTIES, "GetAll", "s", "a{sv}"),
    (PROPERTIES, "Set", "ssv", ""),
];

/// The XML of the standard interfaces, as `Introspect` gives it for every served object.
const STANDARD_XML: &str = concat!(
    "  <interface name=\"org.freedesktop.DBus.Introspectable\">\n",
    "    <method name=\"Introspect\">\n",
    "      <arg name=\"xml_data\" type=\"s\" direction=\"out\"/>\n",
    "    </method>\n",
    "  </interface>\n",
    "  <interface name=\"org.freedesktop.DBus.Peer\">\n",
    "    <method name=\"Ping\"/>\n",
    "    <method name=\"GetMachineId\">\n",
    "      <arg name=\"machine_uuid\" type=\"s\" direction=\"out\"/>\n",
    "    </method>\n",
    "  </interface>\n",
    "  <interface name=\"org.freedesktop.DBus.Properties\">\n",
    "    <method name=\"Get\">\n",
    "      <arg name=\"interface_name\" type=\"s\" direction=\"in\"/>\n",
    "      <arg name=\"property_name\" type=\"s\" direction=\"in\"/>\n",
    "      <arg name=\"value\" type=\"v\" direction=\"out\"/>\n",
    "    </method>\n",
    "    <method name=\"GetAll\">\n",
    "      <arg name=\"interface_name\" type=\"s\" direction=\"in\"/>\n",
    "      <arg name=\"props\" type=\"a{sv}\" direction=\"out\"/>\n",
    "    </method>\n",
    "    <method name=\"Set\">\n",
    "      <arg name=\"interface_name\" type=\"s\" direction=\"in\"/>\n",
    "      <arg name=\"property_name\" type=\"s\" direction=\"in\"/>\n",
    "      <arg name=\"value\" type=\"v\" direction=\"in\"/>\n",
    "    </method>\n",
    "  </interface>\n",
);

/// The document type line of an introspection document.
const DOCTYPE: &str = "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\"\n \
                       \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n";

/// A method of a served interface: its name, the (name, signature) of each argument and of each answer value, and the
/// handler that the loop calls.
#[derive(Debug, Clone, PartialEq)]
pub struct Method<H> {
    pub name: String,
    pub takes: Vec<(String, String)>,
    pub gives: Vec<(String, String)>,
    pub handler: H,
}

/// A signal of a served interface: its name and the (name, signature) of each argument.
#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    pub name: String,
    pub args: Vec<(String, String)>,
}

/// An interface of a served object, as `serve` takes it: its methods, its properties with their values, and its
/// signals.
#[derive(Debug, Clone, PartialEq)]
pub struct Interface<H> {
    pub name: String,
    pub methods: Vec<Method<H>>,
    pub properties: Vec<(String, Value)>,
    pub signals: Vec<Signal>,
}

/// A call that another program makes to a served object. `interface` is empty when the call names none.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub sender: String,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub args: Vec<Value>,
}

/// What the call gets: the answer that the shell gives itself, or the method to run with the call, and the signatures
/// of the values its answer must have (one per value of `gives`).
#[derive(Debug, Clone, PartialEq)]
pub enum Route<H> {
    Answer(Reply),
    Handle { handler: H, call: Call, gives: Vec<String> },
}

/// What `set_property` did: a new value was kept, or the value was the one held already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Same,
    Changed,
}

/// The objects that the shell serves, of one generation of a run.
#[derive(Debug, Clone)]
pub struct Served<H> {
    machine_id: String,
    /// The served paths, each with its interfaces in the order they were served.
    objects: BTreeMap<String, Vec<Interface<H>>>,
}

impl<H: Clone> Served<H> {
    /// No object yet. `machine_id` is the answer of `GetMachineId` (the caller reads `/etc/machine-id`).
    pub fn new(machine_id: &str) -> Served<H> {
        Served { machine_id: machine_id.to_string(), objects: BTreeMap::new() }
    }

    /// Whether no object is served.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// Serves `interface` at `path`. An interface of the same name that the path serves already is replaced, in its
    /// place. An error, and nothing is served, when a name, a type or the path is not valid, or when the interface is
    /// one of the standard ones of D-Bus.
    pub fn serve(&mut self, path: &str, interface: Interface<H>) -> Result<(), String> {
        value::check_path(path)?;
        check_interface(&interface)?;
        let list = self.objects.entry(path.to_string()).or_default();
        match list.iter_mut().find(|i| i.name == interface.name) {
            Some(slot) => *slot = interface,
            None => list.push(interface),
        }
        Ok(())
    }

    /// Sets the property `name` of the served interface `interface` at `path`. The value must have the type of the
    /// property. An equal value changes nothing (`Same`); a new one is kept (`Changed`).
    pub fn set_property(&mut self, path: &str, interface: &str, name: &str, value: Value) -> Result<Change, String> {
        let iface = self.served_mut(path, interface)?;
        let Some(slot) = iface.properties.iter_mut().find(|(n, _)| n.as_str() == name) else {
            return Err(format!("`{interface}` has no property `{name}`"));
        };
        let (held, given) = (value::signature_of(&slot.1)?, value::signature_of(&value)?);
        if held != given {
            return Err(format!("the property `{name}` has the type `{held}`, not `{given}`"));
        }
        if slot.1 == value {
            return Ok(Change::Same);
        }
        fits_as_sent(name, &value)?;
        slot.1 = value;
        Ok(Change::Changed)
    }

    /// Checks an `emit`: the signal `name` must be declared by the served interface `interface` at `path`, and `args`
    /// must have its signature. Nothing changes here; the loop sends the signal.
    pub fn check_emit(&self, path: &str, interface: &str, name: &str, args: &[Value]) -> Result<(), String> {
        let iface = self.served(path, interface)?;
        let Some(signal) = iface.signals.iter().find(|s| s.name == name) else {
            return Err(format!("`{interface}` has no signal `{name}`"));
        };
        check_args(args, &concat(&signal.args), "signal has").map_err(|why| format!("the signal `{name}`: {why}"))
    }

    /// Routes a call to the method it names, or answers it. Each object answers its interfaces, and the standard ones
    /// `Introspect` (for a served object and each path above one), `Peer` (for every path) and `Properties`.
    pub fn route(&self, call: Call) -> Route<H> {
        let Some(list) = self.objects.get(&call.path) else {
            let introspect = call.member == "Introspect"
                && (call.interface.is_empty() || call.interface == INTROSPECTABLE)
                && self.known(&call.path);
            if call.interface != PEER && !introspect {
                return error(UNKNOWN_OBJECT, format!("no object at `{}`", call.path));
            }
            return self.standard(call);
        };
        let mut found = None;
        if call.interface.is_empty() {
            found = list.iter().find_map(|i| i.methods.iter().find(|m| m.name == call.member));
        } else if let Some(iface) = list.iter().find(|i| i.name == call.interface) {
            match iface.methods.iter().find(|m| m.name == call.member) {
                Some(m) => found = Some(m),
                None => return error(UNKNOWN_METHOD, format!("`{}` has no method `{}`", call.interface, call.member)),
            }
        } else if !is_standard(&call.interface) {
            return error(UNKNOWN_INTERFACE, format!("no interface `{}` at `{}`", call.interface, call.path));
        }
        let Some(method) = found else {
            return self.standard(call);
        };
        if let Err(why) = check_args(&call.args, &concat(&method.takes), "method takes") {
            return error(INVALID_ARGS, why);
        }
        let gives = method.gives.iter().map(|(_, sig)| sig.clone()).collect();
        Route::Handle { handler: method.handler.clone(), call, gives }
    }

    /// The introspection document of `path`, or None when the path is neither served nor above a served path. The loop
    /// answers `Introspect` through `route`; the tests look at the document itself.
    #[cfg(test)]
    pub fn introspect(&self, path: &str) -> Option<String> {
        self.known(path).then(|| self.document(path))
    }

    /// Whether `path` is served or is above a served path (`/` is above every served path).
    fn known(&self, path: &str) -> bool {
        known_paths(self.objects.keys()).contains(path)
    }

    fn served(&self, path: &str, interface: &str) -> Result<&Interface<H>, String> {
        let list = self.objects.get(path).ok_or_else(|| format!("no object is served at `{path}`"))?;
        list.iter().find(|i| i.name == interface).ok_or_else(|| format!("`{interface}` is not served at `{path}`"))
    }

    fn served_mut(&mut self, path: &str, interface: &str) -> Result<&mut Interface<H>, String> {
        let list = self.objects.get_mut(path).ok_or_else(|| format!("no object is served at `{path}`"))?;
        list.iter_mut().find(|i| i.name == interface).ok_or_else(|| format!("`{interface}` is not served at `{path}`"))
    }

    /// The served interface `name` of `path`, if the path is served and has it.
    fn served_interface(&self, path: &str, name: &str) -> Option<&Interface<H>> {
        self.objects.get(path)?.iter().find(|i| i.name == name)
    }

    /// The answers that the shell gives itself, for a call that no served method takes.
    fn standard(&self, call: Call) -> Route<H> {
        let row = STANDARD_METHODS.iter().find(|(iface, name, _, _)| {
            *name == call.member && (call.interface.is_empty() || *iface == call.interface)
        });
        let Some(&(iface, name, takes, _)) = row else {
            let on = if call.interface.is_empty() { "any interface" } else { call.interface.as_str() };
            return error(UNKNOWN_METHOD, format!("`{on}` has no method `{}`", call.member));
        };
        if let Err(why) = check_args(&call.args, takes, "method takes") {
            return error(INVALID_ARGS, why);
        }
        match (iface, name) {
            (INTROSPECTABLE, _) => answer(vec![Value::Str(self.document(&call.path))]),
            (PEER, "GetMachineId") => answer(vec![Value::Str(self.machine_id.clone())]),
            (PEER, _) => answer(Vec::new()),
            (_, "Get") => self.get(&call),
            (_, "GetAll") => self.get_all(&call),
            _ => self.set(&call),
        }
    }

    /// `Properties.Get(interface, name)`: the value of the property, as a variant.
    fn get(&self, call: &Call) -> Route<H> {
        let (iface, name) = (text(&call.args[0]), text(&call.args[1]));
        match self.served_interface(&call.path, iface) {
            Some(i) => match i.properties.iter().find(|(n, _)| n.as_str() == name) {
                Some((_, value)) => answer(vec![Value::Variant(Box::new(value.clone()))]),
                None => error(UNKNOWN_PROPERTY, format!("`{iface}` has no property `{name}`")),
            },
            None if is_standard(iface) => error(UNKNOWN_PROPERTY, format!("`{iface}` has no properties")),
            None => error(UNKNOWN_INTERFACE, format!("no interface `{iface}` at `{}`", call.path)),
        }
    }

    /// `Properties.GetAll(interface)`: the properties of the interface, as a dict of variants.
    fn get_all(&self, call: &Call) -> Route<H> {
        let iface = text(&call.args[0]);
        let entries = match self.served_interface(&call.path, iface) {
            Some(i) => i
                .properties
                .iter()
                .map(|(name, value)| (Value::Str(name.clone()), Value::Variant(Box::new(value.clone()))))
                .collect(),
            None if is_standard(iface) => Vec::new(),
            None => return error(UNKNOWN_INTERFACE, format!("no interface `{iface}` at `{}`", call.path)),
        };
        answer(vec![Value::Dict("s".to_string(), "v".to_string(), entries)])
    }

    /// `Properties.Set`: every property is read-only, so a property that exists is refused as read-only.
    fn set(&self, call: &Call) -> Route<H> {
        let (iface, name) = (text(&call.args[0]), text(&call.args[1]));
        match self.served_interface(&call.path, iface) {
            Some(i) if i.properties.iter().any(|(n, _)| n.as_str() == name) => {
                error(PROPERTY_READ_ONLY, format!("the property `{name}` of `{iface}` is read-only"))
            }
            Some(_) => error(UNKNOWN_PROPERTY, format!("`{iface}` has no property `{name}`")),
            None if is_standard(iface) => error(UNKNOWN_PROPERTY, format!("`{iface}` has no properties")),
            None => error(UNKNOWN_INTERFACE, format!("no interface `{iface}` at `{}`", call.path)),
        }
    }

    /// The introspection document of a path that is known: its served interfaces and the standard ones (for a served
    /// path), and the children that are served or lead to a served path.
    fn document(&self, path: &str) -> String {
        let mut xml = String::from(DOCTYPE);
        xml += "<node>\n";
        if let Some(list) = self.objects.get(path) {
            for iface in list {
                xml += &interface_xml(iface);
            }
            xml += STANDARD_XML;
        }
        for child in children(path, self.objects.keys()) {
            xml += &format!("  <node name=\"{}\"/>\n", escape(&child));
        }
        xml += "</node>\n";
        xml
    }
}

/// The error of a call, with no values.
fn error<H>(name: &str, message: String) -> Route<H> {
    Route::Answer(Reply { name: name.to_string(), message, values: Vec::new(), descriptors: Vec::new() })
}

/// The answer of a call that succeeded, with its values.
fn answer<H>(values: Vec<Value>) -> Route<H> {
    Route::Answer(Reply { name: String::new(), message: String::new(), values, descriptors: Vec::new() })
}

/// The text of a string argument; the signature of the call is checked before, so a string is always there.
fn text(value: &Value) -> &str {
    match value {
        Value::Str(s) => s,
        _ => "",
    }
}

fn is_standard(interface: &str) -> bool {
    STANDARD_INTERFACES.contains(&interface)
}

/// The signatures of a list of (name, signature), one after another.
fn concat(list: &[(String, String)]) -> String {
    list.iter().map(|(_, sig)| sig.as_str()).collect()
}

/// Checks that `args` have the signature `want`; the message names both. `verb` tells what the owner does with them:
/// "takes" for a method, "has" for a signal.
fn check_args(args: &[Value], want: &str, verb: &str) -> Result<(), String> {
    let mut got = String::new();
    for (i, arg) in args.iter().enumerate() {
        got += &value::signature_of(arg).map_err(|why| format!("argument {}: {why}", i + 1))?;
    }
    if got == want {
        Ok(())
    } else {
        Err(format!("the arguments are `{got}`, the {verb} `{want}`"))
    }
}

/// Checks that `answer` has the signatures `gives`, one per value: the answer of a handler, which the loop checks.
pub fn answer_fits(values: &[Value], gives: &[String]) -> Result<(), String> {
    let mut got = String::new();
    for value in values {
        got += &value::signature_of(value)?;
    }
    let want: String = gives.concat();
    if got == want {
        Ok(())
    } else {
        Err(format!("the answer is `{got}`, the method gives `{want}`"))
    }
}

/// Checks an interface before it is served: its names, the types of its arguments, and the values of its properties.
fn check_interface<H>(interface: &Interface<H>) -> Result<(), String> {
    value::check_interface_name(&interface.name)?;
    if is_standard(&interface.name) {
        return Err(format!("`{}` is a standard interface, which the shell answers itself", interface.name));
    }
    for method in &interface.methods {
        value::check_member_name(&method.name, "method")?;
        for (name, sig) in method.takes.iter().chain(&method.gives) {
            check_arg_name(name)?;
            value::check_type(sig)?;
        }
        check_list(&method.takes, &format!("the arguments of `{}`", method.name))?;
        check_list(&method.gives, &format!("the answer of `{}`", method.name))?;
    }
    for (name, value) in &interface.properties {
        value::check_member_name(name, "property")?;
        value::signature_of(value).map_err(|why| format!("the property `{name}`: {why}"))?;
        fits_as_sent(name, value)?;
    }
    for signal in &interface.signals {
        value::check_member_name(&signal.name, "signal")?;
        for (name, sig) in &signal.args {
            check_arg_name(name)?;
            value::check_type(sig)?;
        }
        check_list(&signal.args, &format!("the arguments of the signal `{}`", signal.name))?;
    }
    check_unique(interface.methods.iter().map(|m| m.name.as_str()), "method")?;
    check_unique(interface.properties.iter().map(|(n, _)| n.as_str()), "property")?;
    check_unique(interface.signals.iter().map(|s| s.name.as_str()), "signal")
}

/// The signatures of a list of (name, signature) together are one signature: at most 255 bytes, and the nesting of the
/// whole is checked (`what` names the list in the message).
fn check_list(list: &[(String, String)], what: &str) -> Result<(), String> {
    value::check_signature(&concat(list)).map_err(|why| format!("{what}: {why}"))
}

/// A property's value must fit as it is sent: in the `a{sv}` of `GetAll` and of `PropertiesChanged`, where the dict and
/// the variant are containers around it (they count for the nesting limit).
fn fits_as_sent(name: &str, value: &Value) -> Result<(), String> {
    let entry = Value::Dict(
        "s".to_string(),
        "v".to_string(),
        vec![(Value::Str(name.to_string()), Value::Variant(Box::new(value.clone())))],
    );
    value::signature_of(&entry).map(|_| ()).map_err(|why| format!("the property `{name}`: {why}"))
}

/// The names of the members of one kind must be unique within an interface: `GetAll` would send a key twice.
fn check_unique<'a>(names: impl Iterator<Item = &'a str>, kind: &str) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for name in names {
        if !seen.insert(name) {
            return Err(format!("two {kind}s are named `{name}`"));
        }
    }
    Ok(())
}

/// An argument name goes into the introspection document, so it may not hold a control character (the XML would not
/// be well formed). An empty name stays allowed.
fn check_arg_name(name: &str) -> Result<(), String> {
    match name.chars().find(|c| c.is_control()) {
        Some(c) => Err(format!("the argument name `{}` holds a control character ({:?})", name.escape_debug(), c)),
        None => Ok(()),
    }
}

/// The introspection element of a served interface: its methods, properties and signals.
fn interface_xml<H>(iface: &Interface<H>) -> String {
    let mut xml = format!("  <interface name=\"{}\">\n", escape(&iface.name));
    for method in &iface.methods {
        xml += &format!("    <method name=\"{}\">\n", escape(&method.name));
        for (name, sig) in &method.takes {
            xml += &arg_xml(name, sig, "in");
        }
        for (name, sig) in &method.gives {
            xml += &arg_xml(name, sig, "out");
        }
        xml += "    </method>\n";
    }
    for (name, value) in &iface.properties {
        let sig = value::signature_of(value).unwrap_or_default();
        xml += &format!("    <property name=\"{}\" type=\"{}\" access=\"read\"/>\n", escape(name), escape(&sig));
    }
    for signal in &iface.signals {
        xml += &format!("    <signal name=\"{}\">\n", escape(&signal.name));
        for (name, sig) in &signal.args {
            xml += &arg_xml(name, sig, "");
        }
        xml += "    </signal>\n";
    }
    xml += "  </interface>\n";
    xml
}

fn arg_xml(name: &str, sig: &str, direction: &str) -> String {
    let direction = if direction.is_empty() { String::new() } else { format!(" direction=\"{direction}\"") };
    format!("      <arg name=\"{}\" type=\"{}\"{direction}/>\n", escape(name), escape(sig))
}

/// The paths that are served, and each path above them, `/` included.
fn known_paths<'a>(served: impl Iterator<Item = &'a String>) -> BTreeSet<String> {
    let mut known = BTreeSet::new();
    for path in served {
        let mut p = path.clone();
        known.insert(p.clone());
        while p != "/" {
            let cut = p.rfind('/').unwrap_or(0);
            p = if cut == 0 { "/".to_string() } else { p[..cut].to_string() };
            known.insert(p.clone());
        }
    }
    known
}

/// The names of the children of `path` that are known: the last part of each known path directly below it.
fn children<'a>(path: &str, served: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut names = BTreeSet::new();
    for known in known_paths(served) {
        if known == path {
            continue;
        }
        let cut = known.rfind('/').unwrap_or(0);
        let parent = if cut == 0 { "/" } else { &known[..cut] };
        if parent == path {
            names.insert(known[cut + 1..].to_string());
        }
    }
    names.into_iter().collect()
}

/// Escapes the characters that an XML attribute cannot hold.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MACHINE: &str = "0123456789abcdef0123456789abcdef";
    const IFACE: &str = "org.example.Iface";

    fn s(text: &str) -> Value {
        Value::Str(text.to_string())
    }

    fn pair(name: &str, sig: &str) -> (String, String) {
        (name.to_string(), sig.to_string())
    }

    /// An interface with one method `Echo(s) -> s` handled by `handler`, and a property `version` = "1".
    fn iface(name: &str, handler: u32) -> Interface<u32> {
        Interface {
            name: name.to_string(),
            methods: vec![Method {
                name: "Echo".to_string(),
                takes: vec![pair("text", "s")],
                gives: vec![pair("echoed", "s")],
                handler,
            }],
            properties: vec![("version".to_string(), s("1"))],
            signals: vec![Signal { name: "Changed".to_string(), args: vec![pair("value", "s")] }],
        }
    }

    fn call(path: &str, interface: &str, member: &str, args: Vec<Value>) -> Call {
        Call {
            sender: ":1.5".to_string(),
            path: path.to_string(),
            interface: interface.to_string(),
            member: member.to_string(),
            args,
        }
    }

    fn served() -> Served<u32> {
        let mut served = Served::new(MACHINE);
        served.serve("/a/b", iface(IFACE, 7)).expect("a valid interface is served");
        served
    }

    fn answered(route: Route<u32>) -> Reply {
        match route {
            Route::Answer(reply) => reply,
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    fn handled(route: Route<u32>) -> (u32, Vec<String>) {
        match route {
            Route::Handle { handler, gives, .. } => (handler, gives),
            other => panic!("expected a handler, got {other:?}"),
        }
    }

    #[test]
    fn a_method_is_found_and_its_signature_is_checked() {
        let served = served();
        let (handler, gives) = handled(served.route(call("/a/b", IFACE, "Echo", vec![s("hi")])));
        assert_eq!((handler, gives), (7, vec!["s".to_string()]));
        let reply = answered(served.route(call("/a/b", IFACE, "Echo", vec![Value::Int32(1)])));
        assert_eq!(reply.name, INVALID_ARGS);
        assert!(reply.message.contains("`i`") && reply.message.contains("`s`"), "names both: {}", reply.message);
    }

    #[test]
    fn a_call_without_an_interface_finds_the_method_in_the_order_they_were_served() {
        let mut served = Served::new(MACHINE);
        served.serve("/a", iface("org.example.First", 1)).expect("served");
        served.serve("/a", iface("org.example.Second", 2)).expect("served");
        assert_eq!(handled(served.route(call("/a", "", "Echo", vec![s("x")]))).0, 1);
        let reply = answered(served.route(call("/a", "", "Missing", Vec::new())));
        assert_eq!(reply.name, UNKNOWN_METHOD);
    }

    #[test]
    fn an_unknown_object_interface_or_method_is_a_standard_error() {
        let served = served();
        assert_eq!(answered(served.route(call("/x", IFACE, "Echo", vec![s("a")]))).name, UNKNOWN_OBJECT);
        assert_eq!(answered(served.route(call("/a/b", "org.other", "Echo", vec![s("a")]))).name, UNKNOWN_INTERFACE);
        assert_eq!(answered(served.route(call("/a/b", IFACE, "Nope", Vec::new()))).name, UNKNOWN_METHOD);
    }

    #[test]
    fn get_getall_and_set_answer_for_the_properties() {
        let served = served();
        let get = answered(served.route(call("/a/b", PROPERTIES, "Get", vec![s(IFACE), s("version")])));
        assert_eq!(get.values, vec![Value::Variant(Box::new(s("1")))]);
        let all = answered(served.route(call("/a/b", PROPERTIES, "GetAll", vec![s(IFACE)])));
        let entries = vec![(s("version"), Value::Variant(Box::new(s("1"))))];
        assert_eq!(all.values, vec![Value::Dict("s".to_string(), "v".to_string(), entries)]);
        let missing = answered(served.route(call("/a/b", PROPERTIES, "Get", vec![s(IFACE), s("nope")])));
        assert_eq!(missing.name, UNKNOWN_PROPERTY);
        let set = answered(served.route(call(
            "/a/b",
            PROPERTIES,
            "Set",
            vec![s(IFACE), s("version"), Value::Variant(Box::new(s("2")))],
        )));
        assert_eq!(set.name, PROPERTY_READ_ONLY);
        let unknown_iface = answered(served.route(call("/a/b", PROPERTIES, "GetAll", vec![s("org.other")])));
        assert_eq!(unknown_iface.name, UNKNOWN_INTERFACE);
    }

    #[test]
    fn peer_answers_on_every_path_and_refuses_arguments_it_does_not_take() {
        let served = served();
        let ping = answered(served.route(call("/nowhere", PEER, "Ping", Vec::new())));
        assert_eq!((ping.name.as_str(), ping.values.len()), ("", 0));
        let id = answered(served.route(call("/nowhere", PEER, "GetMachineId", Vec::new())));
        assert_eq!(id.values, vec![s(MACHINE)]);
        let refused = answered(served.route(call("/a/b", PEER, "Ping", vec![s("x")])));
        assert_eq!(refused.name, INVALID_ARGS);
    }

    #[test]
    fn introspect_describes_a_served_path_and_lists_the_paths_above_it() {
        let served = served();
        let own = served.introspect("/a/b").expect("served");
        assert!(own.starts_with("<!DOCTYPE node PUBLIC"), "the document type comes first");
        assert!(own.contains(&format!("<interface name=\"{IFACE}\">")));
        assert!(own.contains("<method name=\"Echo\">") && own.contains("<property name=\"version\" type=\"s\""));
        assert!(own.contains("<signal name=\"Changed\">") && own.contains("org.freedesktop.DBus.Properties"));
        let parent = served.introspect("/a").expect("above a served path");
        assert!(parent.contains("<node name=\"b\"/>") && !parent.contains("<interface name="));
        let root = served.introspect("/").expect("the root is above it");
        assert!(root.contains("<node name=\"a\"/>") && !root.contains("<node name=\"b\"/>"));
        assert_eq!(served.introspect("/x"), None);
        let through_call = answered(served.route(call("/a", INTROSPECTABLE, "Introspect", Vec::new())));
        assert_eq!(through_call.values, vec![Value::Str(parent)]);
    }

    #[test]
    fn serving_an_interface_again_replaces_it_in_its_place() {
        let mut served = served();
        let mut second = iface(IFACE, 9);
        second.methods[0].name = "Other".to_string();
        served.serve("/a/b", second).expect("served again");
        assert_eq!(answered(served.route(call("/a/b", IFACE, "Echo", vec![s("a")]))).name, UNKNOWN_METHOD);
        assert_eq!(handled(served.route(call("/a/b", IFACE, "Other", vec![s("a")]))).0, 9);
        let xml = served.introspect("/a/b").expect("served");
        assert_eq!(xml.matches(&format!("<interface name=\"{IFACE}\">")).count(), 1, "one interface of that name");
    }

    #[test]
    fn set_property_keeps_a_new_value_and_refuses_another_type() {
        let mut served = served();
        assert_eq!(served.set_property("/a/b", IFACE, "version", s("1")), Ok(Change::Same));
        assert_eq!(served.set_property("/a/b", IFACE, "version", s("2")), Ok(Change::Changed));
        let get = answered(served.route(call("/a/b", PROPERTIES, "Get", vec![s(IFACE), s("version")])));
        assert_eq!(get.values, vec![Value::Variant(Box::new(s("2")))]);
        let wrong = served.set_property("/a/b", IFACE, "version", Value::Int32(3));
        assert!(wrong.unwrap_err().contains("type `s`, not `i`"));
        assert!(served.set_property("/x", IFACE, "version", s("3")).is_err());
        assert!(served.set_property("/a/b", IFACE, "nope", s("3")).is_err());
    }

    #[test]
    fn an_emit_must_name_a_declared_signal_with_its_signature() {
        let served = served();
        assert_eq!(served.check_emit("/a/b", IFACE, "Changed", &[s("x")]), Ok(()));
        assert!(served.check_emit("/a/b", IFACE, "Changed", &[Value::Int32(1)]).is_err());
        assert!(served.check_emit("/a/b", IFACE, "Other", &[s("x")]).is_err());
        assert!(served.check_emit("/x", IFACE, "Changed", &[s("x")]).is_err());
    }

    #[test]
    fn a_served_interface_with_a_bad_name_or_type_is_not_served() {
        let mut served: Served<u32> = Served::new(MACHINE);
        assert!(served.serve("/a/b/", iface(IFACE, 1)).is_err(), "a path does not end with a slash");
        assert!(served.serve("/a", iface("org.freedesktop.DBus.Peer", 1)).is_err(), "a standard interface");
        let mut bad = iface(IFACE, 1);
        bad.methods[0].takes = vec![pair("x", "zz")];
        assert!(served.serve("/a", bad).is_err());
        let mut two = iface(IFACE, 1);
        two.methods[0].takes = vec![pair("x", "ss")];
        assert!(served.serve("/a", two).is_err(), "an argument is one complete type");
        assert_eq!(served.introspect("/a"), None, "nothing is served");
    }

    #[test]
    fn two_members_of_one_name_are_refused() {
        let mut served: Served<u32> = Served::new(MACHINE);
        let mut methods = iface(IFACE, 1);
        let again = methods.methods[0].clone();
        methods.methods.push(again);
        assert!(served.serve("/a", methods).is_err(), "two methods `Echo`");
        let mut props = iface(IFACE, 1);
        props.properties.push(("version".to_string(), s("2")));
        assert!(served.serve("/a", props).is_err(), "two properties `version`");
        let mut signals = iface(IFACE, 1);
        let again = signals.signals[0].clone();
        signals.signals.push(again);
        assert!(served.serve("/a", signals).is_err(), "two signals `Changed`");
        assert_eq!(served.introspect("/a"), None, "nothing of them is served");
    }

    #[test]
    fn an_argument_name_with_a_control_character_is_refused_but_an_empty_one_is_allowed() {
        let mut served: Served<u32> = Served::new(MACHINE);
        let mut bad = iface(IFACE, 1);
        bad.methods[0].takes = vec![pair("te\nxt", "s")];
        assert!(served.serve("/a", bad).is_err(), "a newline in an argument name");
        let mut bad_signal = iface(IFACE, 1);
        bad_signal.signals[0].args = vec![pair("va\tlue", "s")];
        assert!(served.serve("/a", bad_signal).is_err(), "a tab in a signal argument name");
        let mut empty = iface(IFACE, 1);
        empty.methods[0].takes = vec![pair("", "s")];
        assert!(served.serve("/a", empty).is_ok(), "an empty argument name stays allowed");
    }

    #[test]
    fn an_emit_with_the_wrong_arguments_names_the_signal_not_a_method() {
        let served = served();
        let why = served.check_emit("/a/b", IFACE, "Changed", &[Value::Int32(1)]).unwrap_err();
        assert!(why.contains("the signal `Changed`"), "names the signal: {why}");
        assert!(why.contains("the arguments are `i`, the signal has `s`"), "{why}");
        assert!(!why.contains("the method takes"), "{why}");
    }

    #[test]
    fn an_answer_must_have_the_types_it_gives() {
        assert_eq!(answer_fits(&[s("x")], &["s".to_string()]), Ok(()));
        assert!(answer_fits(&[Value::Int32(1)], &["s".to_string()]).is_err());
        assert!(answer_fits(&[s("x")], &[]).is_err());
        assert_eq!(answer_fits(&[], &[]), Ok(()));
    }

    /// `n` nested one-field structs around an `i`: a value whose signature is `((...(i)...))`.
    fn nested_structs(n: usize) -> Value {
        let mut value = Value::Int32(1);
        for _ in 0..n {
            value = Value::Struct(vec![value]);
        }
        value
    }

    #[test]
    fn a_signature_longer_than_255_bytes_is_refused_in_all_three_lists() {
        let many = |sig: &str| vec![pair("x", sig); 256];
        let mut takes = iface(IFACE, 1);
        takes.methods[0].takes = many("s");
        assert!(Served::<u32>::new(MACHINE).serve("/a", takes).is_err(), "256 arguments of `s` take 256 bytes");
        let mut gives = iface(IFACE, 1);
        gives.methods[0].gives = many("s");
        assert!(Served::<u32>::new(MACHINE).serve("/a", gives).is_err(), "the answer is longer than 255 bytes");
        let mut args = iface(IFACE, 1);
        args.signals[0].args = many("s");
        assert!(Served::<u32>::new(MACHINE).serve("/a", args).is_err(), "the signal arguments are too long");
        let mut exact = iface(IFACE, 1);
        exact.methods[0].takes = vec![pair("x", "s"); 255];
        assert!(Served::<u32>::new(MACHINE).serve("/a", exact).is_ok(), "255 bytes is the longest allowed");
    }

    #[test]
    fn a_nested_property_value_is_refused_when_it_does_not_fit_as_it_is_sent() {
        let mut served: Served<u32> = Served::new(MACHINE);
        let mut deep = iface(IFACE, 1);
        deep.properties = vec![("deep".to_string(), nested_structs(40))];
        assert!(served.serve("/a", deep).is_err(), "40 structs are more than a variant holds");
        let mut shallow = iface(IFACE, 1);
        shallow.properties = vec![("deep".to_string(), nested_structs(2))];
        assert!(served.serve("/a", shallow).is_ok(), "two structs are fine");
    }

    #[test]
    fn a_variant_property_keeps_its_type_at_any_depth_and_a_too_deep_value_is_refused() {
        // The type of the property is `v` whatever is inside, so the type check passes; only the nesting refuses it.
        let mut served = Served::new(MACHINE);
        let mut held = iface(IFACE, 1);
        held.properties = vec![("any".to_string(), Value::Variant(Box::new(Value::Int32(1))))];
        served.serve("/a", held).expect("a variant of an int is served");
        let deep = Value::Variant(Box::new(nested_structs(40)));
        let refused = served.set_property("/a", IFACE, "any", deep);
        assert!(refused.is_err(), "a variant of 40 structs does not fit as it is sent");
        let get = answered(served.route(call("/a", PROPERTIES, "Get", vec![s(IFACE), s("any")])));
        assert_eq!(get.values, vec![Value::Variant(Box::new(Value::Variant(Box::new(Value::Int32(1)))))]);
        let fine = Value::Variant(Box::new(nested_structs(2)));
        assert_eq!(served.set_property("/a", IFACE, "any", fine), Ok(Change::Changed));
    }
}
