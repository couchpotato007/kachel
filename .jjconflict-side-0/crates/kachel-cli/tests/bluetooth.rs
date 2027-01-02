//! The Bluetooth pairing of the sample bar (#305) on the private bus (ADR 0102, point 7). A small BlueZ of the test owns
//! `org.bluez` on the private bus. It keeps the agent that the program registers and calls it back under the unique name
//! that registered it, as BlueZ does, and it records what the agent answers and what the program sends to BlueZ.
//!
//! The program imports the package `kachel/bluetooth` of the std (#320). Both bus addresses
//! of the program (session and system) are the address of the private bus (`run_streaming_on(dir, bus, bus, ..)`), so
//! the program never reaches the bus of the machine.

mod common;

use std::collections::HashMap;
use std::fs;
use std::future::poll_fn;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::bus::{run_streaming_on, wait_until, PrivateBus};
use serde_json::json;
use zbus::export::futures_core::Stream;
use zbus::wire::{Dict, Signature, Structure, Variant};
use zbus::{Connection, MessageStream, ObjectPath, OwnedObjectPath, OwnedVariant, Variant as Value};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "/org/bluez/hci0";
const AGENT_IFACE: &str = "org.bluez.Agent1";
const PHONE: &str = "/org/bluez/hci0/dev_CC";
/// The passkey that BlueZ asks us to confirm: six digits with a leading zero, as the user sees it.
const PASSKEY: u32 = 4217;
const CODE: &str = "004217";

/// What the fake BlueZ knows of a device: its name and its state, and (#321) its address, icon, block and signal.
#[derive(Clone)]
struct Device {
    name: String,
    paired: bool,
    connected: bool,
    trusted: bool,
    blocked: bool,
    address: String,
    icon: String,
    rssi: Option<i16>,
}

/// A property that the program or a test set on the fake BlueZ: a value of a type the package reads, or absent (invalidated).
#[derive(Clone, Debug, PartialEq)]
enum Prop {
    Bool(bool),
    Str(String),
    U32(u32),
    I16(i16),
    Absent,
}

/// A `Set` of the program: the object, the interface, the name and the value that it set.
#[derive(Clone, Debug, PartialEq)]
struct SetCall {
    path: String,
    interface: String,
    name: String,
    value: Prop,
}

/// What the fake BlueZ has seen: the registered agent, the answers of the agent, and the calls of the program.
#[derive(Default)]
struct Bluez {
    /// The registered agent: the unique name of the caller of `RegisterAgent`, the path and the capability.
    agent: Option<(String, String, String)>,
    /// The unique name of the caller of each `RegisterAgent`, in order.
    registrations: Vec<String>,
    /// The unique name of the caller of each `UnregisterAgent`, in order.
    unregistrations: Vec<String>,
    /// The unique name of the fake BlueZ on the bus: a test calls it when BlueZ has given up its well-known name (#322).
    own_name: Option<String>,
    /// The unique name of the caller of each `RequestDefaultAgent` (#322: a pairing from outside needs the default agent).
    defaults: Vec<String>,
    /// What the agent answers to each request that BlueZ makes on its own for a device that is not ours (`FromOutside`), in
    /// order: the method and the answer, `Ok`, the error name, or the code that the agent got (#322).
    outside_answers: Vec<String>,
    /// The answer of the agent to each `RequestConfirmation`: `Ok`, or the name of the error it returned.
    answers: Vec<String>,
    /// The devices of each `CancelPairing`, in order.
    cancels: Vec<String>,
    /// Set by a test: `RegisterAgent` waits this long before BlueZ answers it (0: at once).
    register_delay_ms: u64,
    /// Set by a test: `RegisterAgent` first says that the phone is gone (`InterfacesRemoved`), before its answer.
    register_vanish: bool,
    /// Set by a test: `RegisterAgent` is refused with an error (#322, run b, point 4).
    fail_register: bool,
    /// Set by a test: `RequestDefaultAgent` is refused with an error (#322, run b, point 4).
    fail_default: bool,
    /// Set by a test: `RequestDefaultAgent` waits this long before BlueZ answers it (0: at once).
    default_delay_ms: u64,
    /// Set by a test: `RegisterAgent` is answered after this many ms, on a thread of its own: the fake goes on meanwhile.
    register_later_ms: u64,
    /// Set by a test: `Pair` asks the agent for this: `RequestConfirmation` (the default), `RequestPinCode` or
    /// `RequestPasskey` (#322).
    ask_with: String,
    /// Each PIN or passkey that the agent typed, in order: `pin 1234`, `passkey 42` (#322).
    typed: Vec<String>,
    /// Set by a test: `Pair` answers Ok after 600 ms, without asking the agent (a success that comes too late).
    pair_ok_unasked: bool,
    /// The devices of each `Connect`, in order.
    connects: Vec<String>,
    /// Each `Set` of the program (#321), in order.
    sets: Vec<SetCall>,
    /// The properties that the program or a test set: (object, interface, name) and the value; `Absent` is invalidated.
    props: HashMap<(String, String, String), Prop>,
    /// Set by a test: each `Set` of these properties is refused with AccessDenied (the change is not made).
    fail_sets: Vec<String>,
    /// Set by a test: the `Set` of this property is answered after this many ms, and its change comes with the answer.
    delay_set: Option<(String, u64)>,
    /// Each `Trusted` that the program set: the device and its value.
    trusted: Vec<(String, bool)>,
    /// The methods that the program calls, in order: the agent, `Pair`, `CancelPairing`, `Connect` and the discovery.
    calls: Vec<String>,
    devices: HashMap<String, Device>,
}

type Shared = Arc<Mutex<Bluez>>;

fn new_bluez() -> Bluez {
    let mut bluez = Bluez { ask_with: "RequestConfirmation".into(), ..Bluez::default() };
    bluez.devices.insert(PHONE.to_string(), Device { name: "Phone".into(), ..bluez_device() });
    bluez.devices.insert(format!("{ADAPTER}/dev_GG"), Device { name: "Tablet".into(), ..bluez_device() });
    bluez.devices.insert(format!("{ADAPTER}/dev_HH"), Device { name: "Watch".into(), ..bluez_device() });
    bluez
}

fn bluez_device() -> Device {
    Device {
        name: String::new(),
        paired: false,
        connected: false,
        trusted: false,
        blocked: false,
        address: String::new(),
        icon: String::new(),
        rssi: None,
    }
}

/// The name of an error of a reply, or the text of any other failure.
fn error_name(error: zbus::Error) -> String {
    use zbus::DBusError as _;
    match error {
        zbus::Error::MethodError(name, _, _) => name.to_string(),
        zbus::Error::FDO(error) => error.name().to_string(),
        other => format!("{other}"),
    }
}

/// The value of a property of the fake BlueZ, as a variant of the wire, or `None` when it has none.
fn property(bluez: &Bluez, path: &str, interface: &str, name: &str) -> Option<Variant<'static>> {
    if let Some(set) = bluez.props.get(&(path.to_string(), interface.to_string(), name.to_string())) {
        return match set {
            Prop::Bool(b) => Some(Variant::Bool(*b)),
            Prop::Str(s) => Some(Variant::Str(s.clone().into())),
            Prop::U32(n) => Some(Variant::U32(*n)),
            Prop::I16(n) => Some(Variant::I16(*n)),
            Prop::Absent => None,
        };
    }
    let device = bluez.devices.get(path);
    match (interface, name) {
        ("org.bluez.Adapter1", "Powered") if path == ADAPTER => Some(Variant::Bool(true)),
        ("org.bluez.Adapter1", "Discoverable") if path == ADAPTER => Some(Variant::Bool(false)),
        ("org.bluez.Device1", "Name") | ("org.bluez.Device1", "Alias") => {
            device.map(|d| Variant::Str(d.name.clone().into()))
        }
        ("org.bluez.Device1", "Paired") => device.map(|d| Variant::Bool(d.paired)),
        ("org.bluez.Device1", "Connected") => device.map(|d| Variant::Bool(d.connected)),
        ("org.bluez.Device1", "Trusted") => device.map(|d| Variant::Bool(d.trusted)),
        ("org.bluez.Device1", "Blocked") => device.map(|d| Variant::Bool(d.blocked)),
        ("org.bluez.Device1", "Address") => device.map(|d| Variant::Str(d.address.clone().into())),
        ("org.bluez.Device1", "Icon") => device.map(|d| Variant::Str(d.icon.clone().into())),
        ("org.bluez.Device1", "RSSI") => device.and_then(|d| d.rssi).map(Variant::I16),
        _ => None,
    }
}

/// The value of a `Set` of the program: a boolean, a string, a `u32` or an `i16` (the types that the package sets).
fn prop_of(value: OwnedVariant) -> Prop {
    if let Ok(b) = bool::try_from(value.clone()) {
        Prop::Bool(b)
    } else if let Ok(s) = String::try_from(value.clone()) {
        Prop::Str(s)
    } else if let Ok(n) = u32::try_from(value.clone()) {
        Prop::U32(n)
    } else if let Ok(n) = i16::try_from(value) {
        Prop::I16(n)
    } else {
        panic!("the fake BlueZ has no property of this type")
    }
}

/// The value of a property that is not `Absent`, as a variant of the `a{sv}` of a signal.
fn prop_value(set: &Prop) -> Value<'static> {
    match set {
        Prop::Bool(b) => Value::from(*b),
        Prop::Str(s) => Value::from(s.clone()),
        Prop::U32(n) => Value::from(*n),
        Prop::I16(n) => Value::from(*n),
        Prop::Absent => panic!("an absent property has no value"),
    }
}

/// All properties of `interface` of the object at `path`, as the wire dictionary `a{sv}` of `GetAll`.
fn all_properties(bluez: &Bluez, path: &str, interface: &str) -> Dict<'static, 'static> {
    let mut dict = Dict::new(&Signature::Str, &Signature::Variant);
    for name in ["Name", "Alias", "Paired", "Connected", "Trusted", "Powered"] {
        if let Some(value) = property(bluez, path, interface, name) {
            dict.add(name, value).expect("an entry");
        }
    }
    dict
}

/// The objects of BlueZ with their interfaces, as `GetManagedObjects` gives them.
fn managed(bluez: &Bluez) -> HashMap<OwnedObjectPath, HashMap<String, HashMap<String, Value<'static>>>> {
    let mut objects = HashMap::new();
    let mut adapter: HashMap<String, Value<'static>> = HashMap::new();
    adapter.insert("Powered".into(), Value::from(true));
    let mut interfaces: HashMap<String, HashMap<String, Value<'static>>> = HashMap::new();
    interfaces.insert("org.bluez.Adapter1".into(), adapter);
    objects.insert(OwnedObjectPath::try_from(ADAPTER.to_string()).expect("a path"), interfaces);
    for (path, d) in &bluez.devices {
        let mut props: HashMap<String, Value<'static>> = HashMap::new();
        props.insert("Name".into(), Value::from(d.name.clone()));
        props.insert("Alias".into(), Value::from(d.name.clone()));
        props.insert("Paired".into(), Value::from(d.paired));
        props.insert("Connected".into(), Value::from(d.connected));
        props.insert("Trusted".into(), Value::from(d.trusted));
        props.insert("Blocked".into(), Value::from(d.blocked));
        let mut interfaces: HashMap<String, HashMap<String, Value<'static>>> = HashMap::new();
        interfaces.insert("org.bluez.Device1".into(), props);
        objects.insert(OwnedObjectPath::try_from(path.clone()).expect("a path"), interfaces);
    }
    objects
}

/// Serves `org.bluez` on the private bus at `address` until the test ends. Ready when this returns.
fn serve_bluez(address: String, shared: Shared) {
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("BlueZ connects");
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &(BLUEZ, 0u32),
                )
                .await
                .expect("BlueZ owns its name");
            shared.lock().expect("the state is free").own_name = connection.unique_name().map(|n| n.to_string());
            ready.send(()).expect("the test waits for BlueZ");
            let mut stream = MessageStream::from(&connection);
            while let Some(Ok(message)) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                handle(&connection, &shared, message).await;
            }
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("BlueZ is ready within 2 s");
}

/// Answers one method call of the program. `Pair` waits for the agent, so it runs on a thread of its own.
async fn handle(connection: &Connection, shared: &Shared, message: zbus::Message) {
    let header = message.header();
    let interface = header.interface().map(|i| i.to_string()).unwrap_or_default();
    let member = header.member().map(|m| m.to_string()).unwrap_or_default();
    let path = header.path().map(|p| p.to_string()).unwrap_or_default();
    let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
    match (interface.as_str(), member.as_str()) {
        ("org.freedesktop.DBus.ObjectManager", "GetManagedObjects") => {
            let body = managed(&shared.lock().expect("the state is free"));
            connection.reply(&header, &body).await.expect("GetManagedObjects is answered");
        }
        ("org.bluez.AgentManager1", "RegisterAgent") => {
            let (agent_path, capability): (OwnedObjectPath, String) =
                message.body().deserialize().expect("RegisterAgent takes (o, s)");
            let (delay, vanish, later, fail) = {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.agent = Some((sender.clone(), agent_path.to_string(), capability));
                bluez.registrations.push(sender);
                bluez.calls.push("RegisterAgent".into());
                (bluez.register_delay_ms, bluez.register_vanish, bluez.register_later_ms, bluez.fail_register)
            };
            if vanish {
                emit_removed(connection, PHONE).await;
            }
            if fail {
                connection
                    .reply_error(&header, "org.bluez.Error.Failed", &"refused by the test")
                    .await
                    .expect("the error is sent");
            } else if later > 0 {
                let (connection, owned) = (connection.clone(), message.clone());
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(later));
                    let header = owned.header();
                    zbus::block_on(connection.reply(&header, &())).expect("RegisterAgent is answered");
                });
            } else {
                if delay > 0 {
                    thread::sleep(Duration::from_millis(delay));
                }
                connection.reply(&header, &()).await.expect("RegisterAgent is answered");
            }
        }
        ("org.kachel.Test", "Vanish") => {
            // The test takes the phone away from BlueZ, as BlueZ does when the device goes.
            let device: OwnedObjectPath = message.body().deserialize().expect("Vanish takes (o)");
            emit_removed(connection, &device.to_string()).await;
            connection.reply(&header, &()).await.expect("Vanish is answered");
        }
        ("org.kachel.Test", "Change") => {
            // BlueZ changes a property of the object by itself: the value comes with `PropertiesChanged` (#321).
            let (iface, name, value): (String, String, OwnedVariant) =
                message.body().deserialize().expect("Change takes (s, s, v)");
            connection.reply(&header, &()).await.expect("Change is answered");
            apply_property(connection, shared, &path, &iface, &name, prop_of(value)).await;
        }
        ("org.kachel.Test", "FromOutside") => {
            // BlueZ calls the agent on its own, for a device that is not ours (#322): the method and the device.
            let (method, device): (String, OwnedObjectPath) =
                message.body().deserialize().expect("FromOutside takes (s, o)");
            connection.reply(&header, &()).await.expect("FromOutside is answered");
            let agent = shared.lock().expect("the state is free").agent.clone();
            match agent {
                Some((unique, agent_path, _capability)) => {
                    let (connection, shared) = (connection.clone(), shared.clone());
                    thread::spawn(move || {
                        zbus::block_on(answer_outside(
                            &connection,
                            &shared,
                            unique,
                            agent_path,
                            method,
                            device.to_string(),
                        ))
                    });
                }
                None => shared.lock().expect("the state is free").outside_answers.push(format!("{method} no agent")),
            }
        }
        ("org.kachel.Test", "CancelAgent") => {
            // BlueZ cancels the pairing at the agent: its `Cancel` is sent to the agent that is registered (#322).
            let agent = shared.lock().expect("the state is free").agent.clone();
            if let Some((unique, agent_path, _capability)) = agent {
                connection
                    .call_method(Some(unique.as_str()), agent_path.as_str(), Some(AGENT_IFACE), "Cancel", &())
                    .await
                    .expect("the agent answers Cancel");
            }
            connection.reply(&header, &()).await.expect("CancelAgent is answered");
        }
        ("org.kachel.Test", "DisplayPasskeyAgent") => {
            // BlueZ shows a passkey to the agent while a PIN is asked (#322): `DisplayPasskey` of 42, entered 0.
            let agent = shared.lock().expect("the state is free").agent.clone();
            if let Some((unique, agent_path, _capability)) = agent {
                connection
                    .call_method(
                        Some(unique.as_str()),
                        agent_path.as_str(),
                        Some(AGENT_IFACE),
                        "DisplayPasskey",
                        &(ObjectPath::try_from(PHONE).expect("a path"), 42u32, 0u16),
                    )
                    .await
                    .expect("the agent answers DisplayPasskey");
            }
            connection.reply(&header, &()).await.expect("DisplayPasskeyAgent is answered");
        }
        ("org.kachel.Test", "Leave") => {
            // BlueZ goes away from the bus: it gives up its name (#322, the BlueZ-away tests).
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "ReleaseName",
                    &(BLUEZ,),
                )
                .await
                .expect("the name is released");
            connection.reply(&header, &()).await.expect("Leave is answered");
        }
        ("org.kachel.Test", "Return") => {
            // BlueZ comes back on the bus with its name.
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &(BLUEZ, 0u32),
                )
                .await
                .expect("the name is requested");
            connection.reply(&header, &()).await.expect("Return is answered");
        }
        ("org.kachel.Test", "Gone") => {
            // BlueZ takes the adapter away: its interface is removed, as BlueZ does when an adapter goes (#321).
            emit_removed_iface(connection, &path, "org.bluez.Adapter1").await;
            connection.reply(&header, &()).await.expect("Gone is answered");
        }
        ("org.kachel.Test", "Invalidate") => {
            // BlueZ invalidates a property of the object: it has no value now, and `PropertiesChanged` says so (#321).
            let (iface, name): (String, String) = message.body().deserialize().expect("Invalidate takes (s, s)");
            connection.reply(&header, &()).await.expect("Invalidate is answered");
            apply_property(connection, shared, &path, &iface, &name, Prop::Absent).await;
        }
        ("org.bluez.AgentManager1", "RequestDefaultAgent") => {
            let (fail, delay) = {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.defaults.push(sender);
                bluez.calls.push("RequestDefaultAgent".into());
                (bluez.fail_default, bluez.default_delay_ms)
            };
            if fail {
                connection
                    .reply_error(&header, "org.bluez.Error.Failed", &"refused by the test")
                    .await
                    .expect("the error is sent");
            } else {
                if delay > 0 {
                    thread::sleep(Duration::from_millis(delay));
                }
                connection.reply(&header, &()).await.expect("RequestDefaultAgent is answered");
            }
        }
        ("org.bluez.AgentManager1", "UnregisterAgent") => {
            {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.agent = None;
                bluez.unregistrations.push(sender);
                bluez.calls.push("UnregisterAgent".into());
            }
            connection.reply(&header, &()).await.expect("UnregisterAgent is answered");
        }
        ("org.bluez.Device1", "Pair") => {
            shared.lock().expect("the state is free").calls.push("Pair".into());
            let (connection, shared) = (connection.clone(), shared.clone());
            thread::spawn(move || zbus::block_on(pair(&connection, &shared, message)));
        }
        ("org.bluez.Device1", "CancelPairing") => {
            {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.calls.push("CancelPairing".into());
                bluez.cancels.push(path);
            }
            connection.reply(&header, &()).await.expect("CancelPairing is answered");
        }
        ("org.bluez.Device1", "Connect") => {
            {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.connects.push(path.clone());
                bluez.calls.push("Connect".into());
                if let Some(d) = bluez.devices.get_mut(&path) {
                    d.connected = true;
                }
            }
            connection.reply(&header, &()).await.expect("Connect is answered");
        }
        ("org.bluez.Adapter1", "StartDiscovery") => {
            shared.lock().expect("the state is free").calls.push("StartDiscovery".into());
            // BlueZ answers late: a stop and a new search of the program meet the call before its answer.
            thread::sleep(Duration::from_millis(300));
            connection.reply(&header, &()).await.expect("the discovery is answered");
        }
        ("org.bluez.Adapter1", "StopDiscovery") => {
            shared.lock().expect("the state is free").calls.push("StopDiscovery".into());
            connection.reply(&header, &()).await.expect("the discovery is answered");
        }
        ("org.freedesktop.DBus.Properties", "Get") => {
            let (iface, name): (String, String) = message.body().deserialize().expect("Get takes (s, s)");
            let value = property(&shared.lock().expect("the state is free"), &path, &iface, &name);
            match value {
                Some(value) => {
                    // `Get` answers a variant (`v`): the value is wrapped as the wire wants it.
                    let mut answer = Structure::builder();
                    answer.push_value(Variant::Variant(Box::new(value)));
                    let answer = answer.build().expect("the answer is built");
                    connection.reply(&header, &answer).await.expect("Get is answered");
                }
                None => connection
                    .reply_error(&header, "org.freedesktop.DBus.Error.UnknownProperty", &"no such property")
                    .await
                    .expect("the error is sent"),
            };
        }
        ("org.freedesktop.DBus.Properties", "GetAll") => {
            let iface: String = message.body().deserialize().expect("GetAll takes (s)");
            let dict = all_properties(&shared.lock().expect("the state is free"), &path, &iface);
            let mut answer = Structure::builder();
            answer.push_value(Variant::Dict(dict));
            let answer = answer.build().expect("the answer is built");
            connection.reply(&header, &answer).await.expect("GetAll is answered");
        }
        ("org.freedesktop.DBus.Properties", "Set") => {
            let (iface, name, value): (String, String, OwnedVariant) =
                message.body().deserialize().expect("Set takes (s, s, v)");
            if iface == "org.bluez.Device1" && name == "Trusted" {
                let flag = bool::try_from(value.clone()).expect("Trusted is a boolean");
                let mut bluez = shared.lock().expect("the state is free");
                bluez.trusted.push((path.clone(), flag));
                if let Some(d) = bluez.devices.get_mut(&path) {
                    d.trusted = flag;
                }
            }
            let set = prop_of(value);
            let (refused, delay) = {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.sets.push(SetCall {
                    path: path.clone(),
                    interface: iface.clone(),
                    name: name.clone(),
                    value: set.clone(),
                });
                let delay = bluez.delay_set.clone().filter(|(delayed, _)| *delayed == name).map(|(_, ms)| ms);
                (bluez.fail_sets.contains(&name), delay)
            };
            if refused {
                connection
                    .reply_error(&header, "org.freedesktop.DBus.Error.AccessDenied", &"denied by the system")
                    .await
                    .expect("the error is sent");
            } else if let Some(ms) = delay {
                // The answer and the change come late, on a thread of their own: the loop of the fake goes on meanwhile.
                let (connection, shared) = (connection.clone(), shared.clone());
                thread::spawn(move || zbus::block_on(delayed_set(&connection, &shared, message, set, ms)));
            } else {
                connection.reply(&header, &()).await.expect("Set is answered");
                apply_property(connection, shared, &path, &iface, &name, set).await;
            }
        }
        _ => {
            connection
                .reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &"no such method")
                .await
                .expect("the error is sent");
        }
    }
}

/// A `Set` that BlueZ answers after `ms`: the change is made and told with the answer.
async fn delayed_set(connection: &Connection, shared: &Shared, message: zbus::Message, set: Prop, ms: u64) {
    thread::sleep(Duration::from_millis(ms));
    let header = message.header();
    let path = header.path().map(|p| p.to_string()).unwrap_or_default();
    let (iface, name, _value): (String, String, OwnedVariant) =
        message.body().deserialize().expect("Set takes (s, s, v)");
    connection.reply(&header, &()).await.expect("Set is answered");
    apply_property(connection, shared, &path, &iface, &name, set).await;
}

/// Keeps the value of a property of the fake BlueZ and tells the program with `PropertiesChanged`, as BlueZ does on a change.
/// `Absent` is an invalidated property: it is listed by name, and has no value.
async fn apply_property(connection: &Connection, shared: &Shared, path: &str, iface: &str, name: &str, set: Prop) {
    shared
        .lock()
        .expect("the state is free")
        .props
        .insert((path.to_string(), iface.to_string(), name.to_string()), set.clone());
    let (changed, invalidated): (HashMap<String, Value<'static>>, Vec<String>) = match set {
        Prop::Absent => (HashMap::new(), vec![name.to_string()]),
        ref value => (HashMap::from([(name.to_string(), prop_value(value))]), Vec::new()),
    };
    let body = (iface, changed, invalidated);
    connection
        .emit_signal(None::<&str>, path, "org.freedesktop.DBus.Properties", "PropertiesChanged", &body)
        .await
        .expect("the signal is sent");
}

/// BlueZ says that the object `path` lost its interface `org.bluez.Device1`.
async fn emit_removed(connection: &Connection, path: &str) {
    emit_removed_iface(connection, path, "org.bluez.Device1").await;
}

/// BlueZ says that the object `path` lost its interface `iface`.
async fn emit_removed_iface(connection: &Connection, path: &str, iface: &str) {
    let body = (ObjectPath::try_from(path).expect("a path"), vec![iface]);
    connection
        .emit_signal(None::<&str>, "/", "org.freedesktop.DBus.ObjectManager", "InterfacesRemoved", &body)
        .await
        .expect("the signal is sent");
}

/// Calls the agent of the package for `device` as BlueZ does for a device that is not ours (#322), and records the answer.
/// A code that the user types is answered later, so this runs on a thread of its own.
async fn answer_outside(
    connection: &Connection,
    shared: &Shared,
    unique: String,
    agent_path: String,
    method: String,
    device: String,
) {
    let device_path = ObjectPath::try_from(device.as_str()).expect("a path");
    let (to, at) = (unique.as_str(), agent_path.as_str());
    let answer: Result<String, zbus::Error> = match method.as_str() {
        "RequestPinCode" => connection
            .call_method(Some(to), at, Some(AGENT_IFACE), "RequestPinCode", &(device_path,))
            .await
            .map(|reply| {
                let pin: String = reply.body().deserialize().expect("RequestPinCode gives a string");
                shared.lock().expect("the state is free").typed.push(format!("pin {pin}"));
                format!("pin {pin}")
            }),
        "RequestPasskey" => connection
            .call_method(Some(to), at, Some(AGENT_IFACE), "RequestPasskey", &(device_path,))
            .await
            .map(|reply| {
                let passkey: u32 = reply.body().deserialize().expect("RequestPasskey gives a u32");
                shared.lock().expect("the state is free").typed.push(format!("passkey {passkey}"));
                format!("passkey {passkey}")
            }),
        "RequestConfirmation" => connection
            .call_method(Some(to), at, Some(AGENT_IFACE), "RequestConfirmation", &(device_path, PASSKEY))
            .await
            .map(|_| "Ok".to_string()),
        "RequestAuthorization" => connection
            .call_method(Some(to), at, Some(AGENT_IFACE), "RequestAuthorization", &(device_path,))
            .await
            .map(|_| "Ok".to_string()),
        "DisplayPasskey" => connection
            .call_method(Some(to), at, Some(AGENT_IFACE), "DisplayPasskey", &(device_path, 42u32, 0u16))
            .await
            .map(|_| "shown".to_string()),
        "AuthorizeService" => connection
            .call_method(
                Some(to),
                at,
                Some(AGENT_IFACE),
                "AuthorizeService",
                &(device_path, "0000111e-0000-1000-8000-00805f9b34fb"),
            )
            .await
            .map(|_| "Ok".to_string()),
        "Cancel" => {
            connection.call_method(Some(to), at, Some(AGENT_IFACE), "Cancel", &()).await.map(|_| "Ok".to_string())
        }
        other => panic!("no request `{other}` from outside"),
    };
    let text = match answer {
        Ok(text) => text,
        Err(error) => error_name(error),
    };
    shared.lock().expect("the state is free").outside_answers.push(format!("{method} {text}"));
}

/// `Pair` of the fake device: the agent of the caller is asked for the passkey, and the answer decides. Ok pairs the
/// device; an error is refused with `AuthenticationRejected`. No agent registered: the pairing fails.
async fn pair(connection: &Connection, shared: &Shared, message: zbus::Message) {
    let header = message.header();
    let device = header.path().map(|p| p.to_string()).unwrap_or_default();
    if shared.lock().expect("the state is free").pair_ok_unasked {
        thread::sleep(Duration::from_millis(600));
        if let Some(d) = shared.lock().expect("the state is free").devices.get_mut(&device) {
            d.paired = true;
        }
        connection.reply(&header, &()).await.expect("Pair is answered");
        return;
    }
    let agent = shared.lock().expect("the state is free").agent.clone();
    let Some((unique, agent_path, _capability)) = agent else {
        connection
            .reply_error(&header, "org.bluez.Error.Failed", &"no agent is registered")
            .await
            .expect("the error is sent");
        return;
    };
    let ask_with = shared.lock().expect("the state is free").ask_with.clone();
    let device_path = ObjectPath::try_from(device.as_str()).expect("a path");
    let asked = match ask_with.as_str() {
        "RequestPinCode" => connection
            .call_method(
                Some(unique.as_str()),
                agent_path.as_str(),
                Some(AGENT_IFACE),
                "RequestPinCode",
                &(device_path,),
            )
            .await
            .map(|reply| {
                let pin: String = reply.body().deserialize().expect("RequestPinCode gives a string");
                shared.lock().expect("the state is free").typed.push(format!("pin {pin}"));
            }),
        "RequestPasskey" => connection
            .call_method(
                Some(unique.as_str()),
                agent_path.as_str(),
                Some(AGENT_IFACE),
                "RequestPasskey",
                &(device_path,),
            )
            .await
            .map(|reply| {
                let passkey: u32 = reply.body().deserialize().expect("RequestPasskey gives a u32");
                shared.lock().expect("the state is free").typed.push(format!("passkey {passkey}"));
            }),
        _ => connection
            .call_method(
                Some(unique.as_str()),
                agent_path.as_str(),
                Some(AGENT_IFACE),
                "RequestConfirmation",
                &(device_path, PASSKEY),
            )
            .await
            .map(|_| ()),
    };
    match asked {
        Ok(()) => {
            {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.answers.push("Ok".into());
                if let Some(d) = bluez.devices.get_mut(&device) {
                    d.paired = true;
                }
            }
            connection.reply(&header, &()).await.expect("Pair is answered");
        }
        Err(error) => {
            shared.lock().expect("the state is free").answers.push(error_name(error));
            connection
                .reply_error(&header, "org.bluez.Error.AuthenticationRejected", &"the agent refused")
                .await
                .expect("the error is sent");
        }
    }
}

/// A connection of the test to `address`.
fn bus_client(address: &str) -> Connection {
    zbus::block_on(async { zbus::connection::Builder::address(address).build().await.expect("the test connects") })
}

/// Whether `name` has an owner on the bus of `client`.
fn owns(client: &Connection, name: &str) -> bool {
    zbus::block_on(async {
        client
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &name,
            )
            .await
            .ok()
            .and_then(|reply| reply.body().deserialize::<bool>().ok())
            .unwrap_or(false)
    })
}

/// The line that starts with `prefix`, within `within`: the pairing waits for BlueZ's 30 s.
fn line_within(lines: &mpsc::Receiver<String>, prefix: &str, within: Duration) -> String {
    let deadline = Instant::now() + within;
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(line) = lines.recv_timeout(left) else {
            panic!("no line `{prefix}` within {within:?}; the lines were {seen:?}");
        };
        if line.starts_with(prefix) {
            return line;
        }
        seen.push(line);
    }
}

/// The line that starts with `prefix`, for at most 10 s: the start of the program counts too, and other suites run beside this one.
fn line(lines: &mpsc::Receiver<String>, prefix: &str) -> String {
    line_within(lines, prefix, Duration::from_secs(10))
}

/// The lines that start with `prefix`, up to the line that starts with `end` (which must come within 10 s).
fn lines_up_to(lines: &mpsc::Receiver<String>, prefix: &str, end: &str) -> Vec<String> {
    let mut found = Vec::new();
    loop {
        let Ok(line) = lines.recv_timeout(Duration::from_secs(10)) else {
            panic!("no line `{end}` within 10 s; the lines with `{prefix}` were {found:?}");
        };
        if line.starts_with(end) {
            return found;
        }
        if line.starts_with(prefix) {
            found.push(line);
        }
    }
}

// The programs import the package `kachel/bluetooth` of the std (#320); the directory has no link.

/// A directory of a test with only `main.kl`.
fn scratch_plain(name: &str, program: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("bluetooth_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    dir
}

/// The private bus with the fake BlueZ on it, a client of that bus, and a directory with `program` (no link).
fn setup_new(name: &str, program: &str) -> (PrivateBus, Shared, Connection, PathBuf) {
    let bus = PrivateBus::start();
    let shared: Shared = Arc::new(Mutex::new(new_bluez()));
    serve_bluez(bus.address.clone(), shared.clone());
    let client = bus_client(&bus.address);
    wait_until(|| owns(&client, BLUEZ), "the fake BlueZ owns its name");
    let dir = scratch_plain(name, program);
    (bus, shared, client, dir)
}

/// The header of the programs of the package: the kinds, the outcome of a callback, the pairing, and the poll of the code.
const NEW_HEADER: &str = r#"import "kachel/bluetooth"
import "kachel/shell"
import "std/time"

fn kind_text(k: bluetooth.Kind): string
  match k
    bluetooth.Missing => "Missing"
    bluetooth.NotAllowed => "NotAllowed"
    bluetooth.TimedOut => "TimedOut"
    bluetooth.Refused => "Refused"
    bluetooth.Blocked => "Blocked"
    bluetooth.Busy => "Busy"
    bluetooth.Unreachable => "Unreachable"
    bluetooth.PairingFailed => "PairingFailed"
    bluetooth.Canceled => "Canceled"
  end
end

fn outcome(r: Result[(), bluetooth.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {kind_text(p.kind)} {p.text}"
  end
end

fn question(q: bluetooth.Question): string
  match q
    bluetooth.Nothing => "Nothing"
    bluetooth.ConfirmCode => "ConfirmCode"
    bluetooth.Allow => "Allow"
    bluetooth.TypePin => "TypePin"
    bluetooth.TypePasskey => "TypePasskey"
  end
end

fn show()
  match bluetooth.pairing()
    Some(p) => print("pairing {p.name} code [{p.code}] asks {question(p.asks)}")
    None => print("pairing none")
  end
end

fn pair()
  bluetooth.pair("/org/bluez/hci0/dev_CC", fn(r) print("pair Phone {outcome(r)}") end)
end

fn asked(): bool
  match bluetooth.pairing()
    Some(p) => p.asks != bluetooth.Nothing and p.name != ""
    None => false
  end
end

fn ask_loop(left: int)
  if asked() then
    show()
    ACTION
  elseif left == 0 then
    print("no question")
  else
    time.after(ms(20), fn() ask_loop(left - 1) end)
  end
end
"#;

/// The program of the package: `main` starts it and pairs the phone at 300 ms; `act` says what happens: `confirm` or `refuse`
/// the question as soon as it is shown, `wait` (the question runs out), or `idle` (no pairing runs).
fn new_program(act: &str) -> String {
    let asking = "\npub fn main()\n  bluetooth.start()\n  time.after(ms(300), fn() pair() end)\n  time.after(ms(300), fn() ask_loop(500) end)\nend\n";
    let (action, main) = match act {
        "confirm" => ("bluetooth.confirm()\n    time.after(ms(300), fn() show() end)", asking),
        "refuse" => ("bluetooth.refuse()\n    time.after(ms(300), fn() show() end)", asking),
        "wait" => ("print(\"no action\")", asking),
        "idle" => (
            "print(\"no action\")",
            "\npub fn main()\n  bluetooth.start()\n  time.after(ms(300), fn() print(\"idle\") end)\nend\n",
        ),
        // the question is asked and nothing answers it; `done` comes after the test's `Vanish`
        "gone" => (
            "print(\"no action\")",
            "\npub fn main()\n  bluetooth.start()\n  time.after(ms(300), fn() pair() end)\n  time.after(ms(300), fn() ask_loop(500) end)\n  time.after(ms(3000), fn() print(\"done\") end)\nend\n",
        ),
        // the user refuses before BlueZ answers `RegisterAgent`, and `done` ends the test
        "refuse_early" => (
            "print(\"no action\")",
            "\npub fn main()\n  bluetooth.start()\n  time.after(ms(300), fn() pair() end)\n  time.after(ms(400), fn() bluetooth.refuse() end)\n  time.after(ms(1500), fn() print(\"done\") end)\nend\n",
        ),
        // the pairing is started and nothing else happens; `done` ends the test
        "started" => (
            "print(\"no action\")",
            "\npub fn main()\n  bluetooth.start()\n  time.after(ms(300), fn() pair() end)\n  time.after(ms(1500), fn() print(\"done\") end)\nend\n",
        ),
        // the user refuses while Pair is on its way and no question is open; `done` ends the test
        "refuse_unasked" => (
            "print(\"no action\")",
            "\npub fn main()\n  bluetooth.start()\n  time.after(ms(300), fn() pair() end)\n  time.after(ms(500), fn() bluetooth.refuse() end)\n  time.after(ms(1500), fn() print(\"done\") end)\nend\n",
        ),
        other => panic!("no program `{other}`"),
    };
    format!("{}{main}", NEW_HEADER.replace("ACTION", action))
}

/// Confirmed (the package): the code has six digits, the agent answers Ok, the device is trusted and connected once.
#[test]
fn the_package_confirms_a_code_and_pairs_trusts_and_connects_the_device() {
    let (bus, shared, _client, dir) = setup_new("new_confirmed", &new_program("confirm"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line(&lines, &format!("pairing Phone code [{CODE}] asks ConfirmCode"));
    line(&lines, "pair Phone ok");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.registrations.len(), 1, "the agent is registered once");
    assert_eq!(bluez.answers, vec!["Ok".to_string()], "the agent answered Ok once");
    assert_eq!(bluez.trusted, vec![(PHONE.to_string(), true)], "Trusted was set to true");
    assert_eq!(bluez.connects, vec![PHONE.to_string()], "Connect was called once");
    assert!(bluez.cancels.is_empty(), "nothing was cancelled");
}

/// Refused (the package): BlueZ gets `org.bluez.Error.Rejected`, the device is neither trusted nor connected, the callback
/// says Canceled with the reason of the user's refusal, and the agent is unregistered once.
#[test]
fn the_package_refuses_a_code_and_neither_trusts_nor_connects_the_device() {
    let (bus, shared, _client, dir) = setup_new("new_refused", &new_program("refuse"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line(&lines, &format!("pairing Phone code [{CODE}] asks ConfirmCode"));
    line(&lines, "pair Phone err Canceled the pairing was refused");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.answers, vec!["org.bluez.Error.Rejected".to_string()], "BlueZ got Rejected");
    assert!(bluez.trusted.is_empty(), "no Trusted was set");
    assert!(bluez.connects.is_empty(), "no Connect was called");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once");
}

/// Unanswered (the package): after 30 s BlueZ gets `org.bluez.Error.Rejected`, the pairing is cancelled once, and the
/// callback says PairingFailed with the reason of the pairing: nobody confirmed the code.
#[test]
fn the_package_rejects_an_unanswered_code_after_30_seconds_and_cancels_once() {
    let (bus, shared, _client, dir) = setup_new("new_unanswered", &new_program("wait"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line_within(&lines, "pair Phone err PairingFailed nobody confirmed the code", Duration::from_secs(40));
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.answers, vec!["org.bluez.Error.Rejected".to_string()], "BlueZ got Rejected");
    assert_eq!(bluez.cancels, vec![PHONE.to_string()], "CancelPairing was sent once");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once");
    assert!(bluez.trusted.is_empty() && bluez.connects.is_empty(), "the device is neither trusted nor connected");
}

/// `RegisterAgent` goes out before `Pair`, and `UnregisterAgent` once after the connect has been answered (the device may
/// ask for `AuthorizeService` while it connects). After it, the old unique name of the agent gets a refusal for a question.
#[test]
fn the_agent_is_registered_before_pair_and_unregistered_once_after_the_connect() {
    let (bus, shared, client, dir) = setup_new("new_order", &new_program("confirm"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "pair Phone ok");
    wait_until(|| shared.lock().expect("the state is free").calls.len() == 4, "the fourth call arrives");
    let (unique, asked) = {
        let bluez = shared.lock().expect("the state is free");
        assert_eq!(
            bluez.calls,
            vec!["RegisterAgent", "Pair", "Connect", "UnregisterAgent"],
            "the agent is registered before Pair and unregistered once after the connect"
        );
        assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once");
        (bluez.registrations[0].clone(), bluez.unregistrations.clone())
    };
    assert_eq!(asked, vec![unique.clone()], "the agent that was unregistered is the one registered");
    let answer = zbus::block_on(client.call_method(
        Some(unique.as_str()),
        "/org/kachel/bluetooth/agent",
        Some(AGENT_IFACE),
        "RequestConfirmation",
        &(ObjectPath::try_from(PHONE).expect("a path"), PASSKEY),
    ))
    .map(|_| ())
    .map_err(error_name);
    assert_eq!(answer, Err("org.bluez.Error.Rejected".to_string()), "a question after the end is refused");
}

/// No pairing runs: the package has registered no agent with BlueZ, and no call of the agent is sent.
#[test]
fn the_agent_is_not_registered_while_no_pairing_runs() {
    let (bus, shared, _client, dir) = setup_new("new_idle", &new_program("idle"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "idle");
    let bluez = shared.lock().expect("the state is free");
    assert!(bluez.registrations.is_empty(), "no agent is registered while no pairing runs");
    assert!(bluez.unregistrations.is_empty(), "nothing is unregistered either");
    assert!(bluez.calls.is_empty(), "BlueZ got no call of the package");
}

/// A search that is stopped and started again before BlueZ answers its `StartDiscovery`: ONE StartDiscovery, no
/// StopDiscovery, and both callbacks say ok when the answer comes (open point of step 3).
#[test]
fn a_search_stopped_and_searched_again_before_its_answer_sends_one_start_and_no_stop() {
    let program = r#"import "kachel/bluetooth"
import "std/time"

fn outcome(r: Result[(), bluetooth.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

pub fn main()
  bluetooth.start()
  time.after(ms(100), fn() bluetooth.search("", fn(r) print("search A {outcome(r)}") end) end)
  time.after(ms(150), fn() bluetooth.stop_search("") end)
  time.after(ms(200), fn() bluetooth.search("", fn(r) print("search B {outcome(r)}") end) end)
  time.after(ms(700), fn() print("done") end)
end
"#;
    let (bus, shared, _client, dir) = setup_new("new_search", program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "search A ok");
    line(&lines, "search B ok");
    line(&lines, "done");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.calls, vec!["StartDiscovery".to_string()], "one StartDiscovery and no StopDiscovery");
}

/// A device that goes before BlueZ answers `RegisterAgent` (the step 4 review, point 1): the pairing ends at once with
/// Unreachable, and the late Ok of BlueZ finds no pairing, so the package unregisters its agent once. No `Pair` is sent.
#[test]
fn a_late_registration_of_a_pairing_that_ended_is_unregistered_and_no_pair_is_sent() {
    let (bus, shared, _client, dir) = setup_new("new_late_register", &new_program("started"));
    {
        let mut bluez = shared.lock().expect("the state is free");
        bluez.register_vanish = true;
        bluez.register_delay_ms = 200;
    }
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    let pairs = lines_up_to(&lines, "pair Phone", "done");
    assert_eq!(pairs, vec!["pair Phone err Unreachable not in range or switched off".to_string()], "one callback");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.calls, vec!["RegisterAgent", "UnregisterAgent"], "no Pair, and the late agent is unregistered");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once");
}

/// The user refuses while `Pair` is on its way, and BlueZ pairs the device anyway (the step 4 review, point 4): the pairing
/// ends as Canceled, the device is neither trusted nor connected, and the agent is unregistered once.
#[test]
fn a_pairing_refused_too_late_is_neither_trusted_nor_connected() {
    let (bus, shared, _client, dir) = setup_new("new_refused_late", &new_program("refuse_unasked"));
    shared.lock().expect("the state is free").pair_ok_unasked = true;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    let pairs = lines_up_to(&lines, "pair Phone", "done");
    assert_eq!(pairs.len(), 1, "one callback");
    assert_eq!(pairs[0], "pair Phone err Canceled the pairing was refused", "the pairing fails with its reason");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    let bluez = shared.lock().expect("the state is free");
    assert!(bluez.trusted.is_empty(), "no Trusted was set");
    assert!(bluez.connects.is_empty(), "no Connect was called");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once");
}

/// The user refuses before BlueZ answers `RegisterAgent` (the step 4 review, point 5): the pairing ends with the reason of the
/// refusal as Canceled when the registration is answered, not "could not pair"; no `Pair` is sent.
#[test]
fn a_refusal_before_the_registration_is_answered_is_the_reason_of_the_pairing() {
    let (bus, shared, _client, dir) = setup_new("new_refuse_early", &new_program("refuse_early"));
    shared.lock().expect("the state is free").register_delay_ms = 300;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    let pairs = lines_up_to(&lines, "pair Phone", "done");
    assert_eq!(pairs, vec!["pair Phone err Canceled the pairing was refused".to_string()], "one callback");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.calls, vec!["RegisterAgent", "CancelPairing", "UnregisterAgent"], "no Pair is sent");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once");
}

/// A device that goes while its question is open (the step 4 review): its callback runs once at once with Unreachable, the
/// kept answer is given once (refused), and the agent is unregistered once.
#[test]
fn a_device_that_goes_while_its_question_is_open_ends_the_pairing_once() {
    let (bus, shared, client, dir) = setup_new("new_gone_asked", &new_program("gone"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line(&lines, &format!("pairing Phone code [{CODE}] asks ConfirmCode"));
    zbus::block_on(client.call_method(
        Some(BLUEZ),
        "/",
        Some("org.kachel.Test"),
        "Vanish",
        &(ObjectPath::try_from(PHONE).expect("a path"),),
    ))
    .expect("Vanish is answered");
    let pairs = lines_up_to(&lines, "pair Phone", "done");
    assert_eq!(pairs, vec!["pair Phone err Unreachable not in range or switched off".to_string()], "one callback");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.calls, vec!["RegisterAgent", "Pair", "UnregisterAgent"], "the pairing ends with its device");
    assert_eq!(bluez.answers, vec!["org.bluez.Error.Rejected".to_string()], "the kept answer is given once");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once");
}

/// The program of the typing questions (#322): `main` starts the package and pairs the phone at 300 ms, and `act` says what
/// the user does with the question that BlueZ asks for: `pin` and `passkey` type an invalid code and then a valid one,
/// `confirm` confirms the question (it does nothing), `refuse` refuses it, `cancel` waits for BlueZ's Cancel, and `time`
/// lets the 55 s run out and shows the pairing at 54 s and at 56 s of its own clock.
fn typing_program(act: &str) -> String {
    let start =
        "  bluetooth.start()\n  time.after(ms(300), fn() pair() end)\n  time.after(ms(300), fn() ask_loop(500) end)\n";
    let body = match act {
        "pin" => "  time.after(ms(1000), fn() enter_now(\"\") end)\n  time.after(ms(1500), fn() enter_now(\"1234\") end)\n".to_string(),
        "passkey" => "  time.after(ms(1000), fn() enter_now(\"1234567\") end)\n  time.after(ms(1500), fn() enter_now(\"000042\") end)\n".to_string(),
        "confirm" => "  time.after(ms(1000), fn() confirm_now() end)\n  time.after(ms(1100), fn() show() end)\n  time.after(ms(1500), fn() enter_now(\"1234\") end)\n".to_string(),
        "refuse" => "  time.after(ms(1000), fn() refuse_now() end)\n".to_string(),
        "cancel" => "  time.after(ms(1500), fn() show() end)\n".to_string(),
        // a bar keeps the program alive on the fake clock (a program without a surface ends after `main`)
        // a passkey is shown while the PIN is asked: the question stays, and the PIN is typed after it
        "display" => "  time.after(ms(1500), fn() show() end)\n  time.after(ms(2000), fn() enter_now(\"1234\") end)\n".to_string(),
        "time" => "  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, Bar {})\n  time.after(ms(54000), fn() show() end)\n  time.after(ms(56000), fn() show() end)\n".to_string(),
        other => panic!("no typing program `{other}`"),
    };
    let bar = if act == "time" { BAR_OF_TYPING } else { "" };
    format!("{}\npub fn main()\n{start}{body}end\n", NEW_HEADER.replace("ACTION", "print(\"no action\")"))
        + TYPING_HELPERS
        + bar
}

/// The helpers of the typing programs: each user action prints what it did.
const TYPING_HELPERS: &str = r#"
fn enter_now(code: string)
  print("enter {outcome(bluetooth.enter(code))}")
end

fn confirm_now()
  bluetooth.confirm()
  print("confirm sent")
end

fn refuse_now()
  bluetooth.refuse()
  print("refuse sent")
end
"#;

/// The bar of the program that runs on the fake clock.
const BAR_OF_TYPING: &str = "\ncomponent Bar()\n  Text { text = \"bar\" }\nend\n";

/// Without a question to type, `enter` is refused as "nothing to type" and nothing is sent (#322).
#[test]
fn enter_without_a_typing_question_is_refused_and_sends_nothing() {
    let program = format!(
        "{}\npub fn main()\n  bluetooth.start()\n  time.after(ms(300), fn() enter_now(\"1234\") end)\n  time.after(ms(600), fn() print(\"done\") end)\nend\n",
        NEW_HEADER.replace("ACTION", "print(\"no action\")")
    ) + TYPING_HELPERS;
    let (bus, shared, _client, dir) = setup_new("typing_nothing", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "enter err Refused nothing to type");
    line(&lines, "done");
    let bluez = shared.lock().expect("the state is free");
    assert!(bluez.calls.is_empty() && bluez.typed.is_empty(), "BlueZ got no call and nothing is typed");
}

/// A passkey that BlueZ shows while the PIN is asked (#322): the display shows its code, and the question of the PIN stays
/// open, so the PIN is still sent once.
#[test]
fn a_passkey_shown_during_a_typing_question_keeps_the_question() {
    let (bus, shared, client, dir) = setup_new("typing_display", &typing_program("display"));
    shared.lock().expect("the state is free").ask_with = "RequestPinCode".into();
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line(&lines, "pairing Phone code [] asks TypePin");
    zbus::block_on(client.call_method(Some(BLUEZ), "/", Some("org.kachel.Test"), "DisplayPasskeyAgent", &()))
        .expect("DisplayPasskeyAgent is answered");
    line(&lines, "pairing Phone code [000042] asks TypePin");
    line(&lines, "enter ok");
    line(&lines, "pair Phone ok");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.typed, vec!["pin 1234".to_string()], "the PIN is still typed once");
}

/// A PIN (the package): an invalid one is refused before it is sent, and a valid one is typed at the device once.
#[test]
fn the_package_types_a_pin_and_refuses_an_invalid_one_before_it_is_sent() {
    let (bus, shared, _client, dir) = setup_new("typing_pin", &typing_program("pin"));
    shared.lock().expect("the state is free").ask_with = "RequestPinCode".into();
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    let capability = shared.lock().expect("the state is free").agent.clone().map(|a| a.2);
    assert_eq!(capability.as_deref(), Some("KeyboardDisplay"), "the agent is registered as KeyboardDisplay");
    line(&lines, "pairing Phone code [] asks TypePin");
    line(&lines, "enter err Refused a PIN has 1 to 16 characters");
    assert!(shared.lock().expect("the state is free").typed.is_empty(), "the invalid PIN is not sent");
    line(&lines, "enter ok");
    line(&lines, "pair Phone ok");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.typed, vec!["pin 1234".to_string()], "the PIN is typed once, as the user wrote it");
    assert_eq!(bluez.answers, vec!["Ok".to_string()], "BlueZ got Ok for the PIN");
    assert_eq!(bluez.trusted, vec![(PHONE.to_string(), true)], "the paired device is trusted");
}

/// A passkey (the package): "1234567" is refused before it is sent, "000042" is sent as the number 42.
#[test]
fn the_package_types_a_passkey_and_refuses_an_invalid_one_before_it_is_sent() {
    let (bus, shared, _client, dir) = setup_new("typing_passkey", &typing_program("passkey"));
    shared.lock().expect("the state is free").ask_with = "RequestPasskey".into();
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "pairing Phone code [] asks TypePasskey");
    line(&lines, "enter err Refused a passkey is up to 6 digits");
    assert!(shared.lock().expect("the state is free").typed.is_empty(), "the invalid passkey is not sent");
    line(&lines, "enter ok");
    line(&lines, "pair Phone ok");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.typed, vec!["passkey 42".to_string()], "the passkey is sent once, as the number 42");
}

/// `confirm` on a typing question sends nothing and leaves the question open: the PIN is still typed afterwards.
#[test]
fn confirm_on_a_typing_question_sends_nothing_and_the_question_stays_open() {
    let (bus, shared, _client, dir) = setup_new("typing_confirm", &typing_program("confirm"));
    shared.lock().expect("the state is free").ask_with = "RequestPinCode".into();
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "pairing Phone code [] asks TypePin");
    line(&lines, "confirm sent");
    line(&lines, "pairing Phone code [] asks TypePin");
    line(&lines, "enter ok");
    line(&lines, "pair Phone ok");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.typed, vec!["pin 1234".to_string()], "only the typed PIN is sent");
    assert_eq!(bluez.answers, vec!["Ok".to_string()], "BlueZ got one answer, Ok");
}

/// `refuse` on a typing question answers BlueZ with `org.bluez.Error.Rejected`: the pairing is Canceled with the reason of
/// the user, and the agent is unregistered once.
#[test]
fn refuse_on_a_typing_question_answers_rejected_and_ends_the_pairing() {
    let (bus, shared, _client, dir) = setup_new("typing_refuse", &typing_program("refuse"));
    shared.lock().expect("the state is free").ask_with = "RequestPinCode".into();
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "pairing Phone code [] asks TypePin");
    line(&lines, "refuse sent");
    line(&lines, "pair Phone err Canceled the pairing was refused");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.answers, vec!["org.bluez.Error.Rejected".to_string()], "BlueZ got Rejected");
    assert!(bluez.typed.is_empty(), "nothing is typed");
    assert!(bluez.trusted.is_empty() && bluez.connects.is_empty(), "the device is neither trusted nor connected");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once");
}

/// BlueZ cancels the pairing while the PIN is asked: the question is gone, and the pairing ends once with BlueZ's refusal.
#[test]
fn cancel_by_the_device_closes_a_typing_question() {
    let (bus, shared, client, dir) = setup_new("typing_cancel", &typing_program("cancel"));
    shared.lock().expect("the state is free").ask_with = "RequestPinCode".into();
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line(&lines, "pairing Phone code [] asks TypePin");
    zbus::block_on(client.call_method(Some(BLUEZ), "/", Some("org.kachel.Test"), "CancelAgent", &()))
        .expect("CancelAgent is answered");
    // the stand-in answers `Pair` with AuthenticationRejected when its agent refused: the device refused the pairing
    line(&lines, "pair Phone err PairingFailed the device refused the pairing");
    line(&lines, "pairing none");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.answers, vec!["org.bluez.Error.Rejected".to_string()], "the question was answered once, refused");
    assert!(bluez.typed.is_empty(), "nothing is typed");
}

/// A PIN that nobody types ends after 55 s (BlueZ waits 60 s): the callback says why, the device is cancelled once, and the
/// question is gone at 56 s. The times are the clock of the program, which is the fake clock of the test.
#[test]
fn a_typing_question_ends_after_55_seconds_with_nobody_typed_the_code() {
    let program = typing_program("time");
    let (bus, shared, _client, dir) = setup_new("typing_time", &program);
    shared.lock().expect("the state is free").ask_with = "RequestPinCode".into();
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &program, &bus.address, &bus.address);
    advance_until(&live, || shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    advance_until(&live, || live.lines().iter().any(|l| l == "pairing Phone code [] asks TypePin"), "the PIN is asked");
    for _ in 0..54 {
        live.call("clock.advance", json!({"by": 1000}));
    }
    advance_until(
        &live,
        || live.lines().iter().any(|l| l == "pair Phone err PairingFailed nobody typed the code"),
        "the pairing ends with its reason",
    );
    advance_until(&live, || live.lines().iter().any(|l| l == "pairing none"), "the question is gone at 56 s");
    let lines = live.lines();
    let asked = lines.iter().filter(|l| *l == "pairing Phone code [] asks TypePin").count();
    assert_eq!(asked, 2, "the question was open at 54 s, as the program shows it there: {lines:?}");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.cancels, vec![PHONE.to_string()], "CancelPairing was sent once");
    assert_eq!(bluez.answers, vec!["org.bluez.Error.Rejected".to_string()], "BlueZ got Rejected once");
    assert!(bluez.typed.is_empty(), "nothing is typed");
}

/// Waits until `condition` holds, advancing the fake clock of `live` by 50 ms at each try: the shell takes its bus replies
/// on its own turns, and a turn comes with a time of the clock. Panics with `what` after 5 s.
fn advance_until(live: &common::live::Live, condition: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "{what} did not happen within 5 s; lines {:?}; stderr {}",
            live.lines(),
            live.stderr()
        );
        live.call("clock.advance", json!({"by": 50}));
        thread::sleep(Duration::from_millis(10));
    }
}

// The reloads of the package (#320) on the private bus. A reload is the `main` of the new run: it ends what the old run
// left on BlueZ (ADR 0090, point 4), and a reload needs a surface, so the programs are bars.

/// The program of the reload tests: a bar, and `main` starts the package and then runs `first` (the lines after `start`).
/// `show` prints whether the package has a pairing.
fn reload_program(first: &str) -> String {
    format!(
        r#"import "kachel/bluetooth"
import "kachel/shell"
import "std/time"

fn show()
  match bluetooth.pairing()
    Some(_) => print("pairing some")
    None => print("pairing none")
  end
end

component Bar()
  Text {{ text = "bar" }}
end

-- the first action of a run starts once the package lists the adapter: BlueZ's objects are read on the bus, in real time
fn begin()
{first}end

fn wait_devices()
  if len(bluetooth.adapters()) > 0 then
    begin()
  else
    time.after(ms(10), fn() wait_devices() end)
  end
end

pub fn main()
  bluetooth.start()
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 30px}}, Bar {{}})
  time.after(ms(10), fn() wait_devices() end)
end
"#
    )
}

/// The first run of the reload tests: its `main` pairs the Phone at 300 ms.
const PAIR_AT_300: &str =
    "  time.after(ms(300), fn() bluetooth.pair(\"/org/bluez/hci0/dev_CC\", fn(r) print(\"pair Phone\") end) end)\n";

/// A reload with a search running (#320): BlueZ is told to stop its discovery, and the reloaded run starts no search.
#[test]
fn a_reload_stops_the_running_search_on_bluez() {
    let first = "  time.after(ms(100), fn() bluetooth.search(\"\", fn(r) print(\"search\") end) end)\n";
    let program = reload_program(first);
    let (bus, shared, _client, dir) = setup_new("reload_search", &program);
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &program, &bus.address, &bus.address);
    live.call("clock.advance", json!({"by": 200}));
    advance_until(
        &live,
        || shared.lock().expect("the state is free").calls.iter().any(|c| c == "StartDiscovery"),
        "the discovery starts",
    );
    live.reload_after(&format!("-- edited\n{}", reload_program("")));
    advance_until(
        &live,
        || shared.lock().expect("the state is free").calls.iter().any(|c| c == "StopDiscovery"),
        "BlueZ is told to stop",
    );
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.calls, vec!["StartDiscovery", "StopDiscovery"], "the reload stops the discovery and starts none");
}

/// A reload with a pairing running (#320): BlueZ gets `CancelPairing` for its device and `UnregisterAgent`, the reloaded run
/// has no pairing, and a `pair` of the reloaded run works (its own `RegisterAgent` and `Pair`).
#[test]
fn a_reload_cancels_the_running_pairing_and_a_new_pair_works() {
    let second = "  time.after(ms(100), fn() show() end)\n  time.after(ms(200), fn() bluetooth.pair(\"/org/bluez/hci0/dev_CC\", fn(r) print(\"pair again\") end) end)\n";
    let program = reload_program(PAIR_AT_300);
    let (bus, shared, _client, dir) = setup_new("reload_pairing", &program);
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &program, &bus.address, &bus.address);
    live.call("clock.advance", json!({"by": 400}));
    advance_until(&live, || shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    advance_until(
        &live,
        || shared.lock().expect("the state is free").calls.iter().any(|c| c == "Pair"),
        "the pairing asks BlueZ",
    );
    live.reload_after(&format!("-- edited\n{}", reload_program(second)));
    advance_until(
        &live,
        || shared.lock().expect("the state is free").unregistrations.len() == 1,
        "UnregisterAgent arrives",
    );
    live.call("clock.advance", json!({"by": 300}));
    advance_until(&live, || live.lines().iter().any(|l| l == "pairing none"), "the reloaded run has no pairing");
    advance_until(
        &live,
        || shared.lock().expect("the state is free").calls.iter().filter(|c| *c == "Pair").count() == 2,
        "a new pair is sent",
    );
    let bluez = shared.lock().expect("the state is free");
    let calls = vec!["RegisterAgent", "Pair", "CancelPairing", "UnregisterAgent", "RegisterAgent", "Pair"];
    assert_eq!(bluez.calls, calls, "the reload cancels the old pairing, then the new pair registers and pairs");
    assert_eq!(bluez.cancels, vec![PHONE.to_string()], "CancelPairing for the device of the old run");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once by the reload");
}

/// A reload while BlueZ has not answered the registration of the agent (#320): `CancelPairing` and `UnregisterAgent` still go
/// out, and the late answer of the old registration sends no `Pair`.
#[test]
fn a_reload_before_the_registration_is_answered_still_unregisters_the_agent() {
    let program = reload_program(PAIR_AT_300);
    let (bus, shared, _client, dir) = setup_new("reload_registering", &program);
    shared.lock().expect("the state is free").register_delay_ms = 2000;
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &program, &bus.address, &bus.address);
    live.call("clock.advance", json!({"by": 400}));
    advance_until(
        &live,
        || shared.lock().expect("the state is free").calls.iter().any(|c| c == "RegisterAgent"),
        "RegisterAgent is sent",
    );
    live.reload_after(&format!("-- edited\n{}", reload_program("")));
    advance_until(
        &live,
        || !shared.lock().expect("the state is free").unregistrations.is_empty(),
        "UnregisterAgent arrives",
    );
    // the registration of the old run is answered after 2 s; nothing is paired after it
    thread::sleep(Duration::from_millis(2500));
    let bluez = shared.lock().expect("the state is free");
    assert!(!bluez.calls.iter().any(|c| c == "Pair"), "no Pair after the late answer: {:?}", bluez.calls);
    assert_eq!(bluez.cancels, vec![PHONE.to_string()], "CancelPairing for the device of the old run");
    assert_eq!(bluez.calls.first().map(String::as_str), Some("RegisterAgent"), "the calls: {:?}", bluez.calls);
    assert!(bluez.calls.iter().any(|c| c == "UnregisterAgent"), "UnregisterAgent is sent: {:?}", bluez.calls);
}

// The values of the devices (#321) on the private bus: the signal of a device follows BlueZ's RSSI.

/// The program of the signal test: every 100 ms it prints the signal of the first paired device, or "none" when BlueZ has none.
const SIGNAL_PROGRAM: &str = r#"import "kachel/bluetooth"
import "kachel/shell"
import "std/time"

component Bar()
  Text { text = "bar" }
end

fn show()
  let xs = bluetooth.devices()
  if len(xs) == 0 then
    print("signal no device")
  else
    match xs[0].signal
      Some(n) => print("signal {n}")
      None => print("signal none")
    end
  end
end

fn tick()
  show()
  time.after(ms(100), fn() tick() end)
end

pub fn main()
  bluetooth.start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
  time.after(ms(100), fn() tick() end)
end
"#;

/// The signal of a device is BlueZ's RSSI while BlueZ has one: a change of the RSSI is the new signal, and an RSSI that BlueZ
/// invalidates is no signal any more (`PropertiesChanged` with the name in its invalidated list, no value).
#[test]
fn an_invalidated_rssi_is_no_signal_and_a_changed_one_is_the_signal() {
    let (bus, shared, client, dir) = setup_new("signal", SIGNAL_PROGRAM);
    {
        let mut bluez = shared.lock().expect("the state is free");
        let phone = bluez.devices.get_mut(PHONE).expect("the phone of the fake");
        phone.paired = true;
        phone.rssi = Some(-60);
    }
    let live = common::live::Live::start_on_buses_fake_clock(&dir, SIGNAL_PROGRAM, &bus.address, &bus.address);
    advance_until(&live, || live.lines().iter().any(|l| l == "signal -60"), "the signal is -60");
    zbus::block_on(client.call_method(
        Some(BLUEZ),
        PHONE,
        Some("org.kachel.Test"),
        "Change",
        &("org.bluez.Device1", "RSSI", Value::from(-70i16)),
    ))
    .expect("Change is answered");
    advance_until(&live, || live.lines().iter().any(|l| l == "signal -70"), "a changed RSSI is the signal");
    zbus::block_on(client.call_method(
        Some(BLUEZ),
        PHONE,
        Some("org.kachel.Test"),
        "Invalidate",
        &("org.bluez.Device1", "RSSI"),
    ))
    .expect("Invalidate is answered");
    advance_until(
        &live,
        || live.lines().last().map(String::as_str) == Some("signal none"),
        "an invalidated RSSI is no signal",
    );
}

// The settings of the package (#321) on the private bus: the arguments that BlueZ gets, the refusals of BlueZ, and an adapter
// that goes while a visibility waits for its answer.

const A1: &str = "org.bluez.Adapter1";
const D1: &str = "org.bluez.Device1";

fn set_call(path: &str, interface: &str, name: &str, value: Prop) -> SetCall {
    SetCall { path: path.to_string(), interface: interface.to_string(), name: name.to_string(), value }
}

/// A program that makes one visibility (`HOW`, a value of `bluetooth.Visible`) at 400 ms and says `done` at 1.5 s.
const VISIBLE_PROGRAM: &str = r#"import "kachel/bluetooth"
import "std/time"

fn outcome(r: Result[(), bluetooth.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

pub fn main()
  bluetooth.start()
  time.after(ms(400), fn() bluetooth.set_visible("", HOW, fn(r) print("visible {outcome(r)}") end) end)
  time.after(ms(1500), fn() print("done") end)
end
"#;

/// The arguments of every call of the settings, in order: each `Set` with its interface, name and value; a refused `For(0ms)`
/// sends nothing.
#[test]
fn the_settings_send_the_arguments_that_bluez_gets_and_a_zero_time_sends_none() {
    let program = r#"import "kachel/bluetooth"
import "std/time"

fn outcome(r: Result[(), bluetooth.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

pub fn main()
  bluetooth.start()
  time.after(ms(400), fn() bluetooth.set_name("", "Desk", fn(r) print("name {outcome(r)}") end) end)
  time.after(ms(450), fn() bluetooth.set_visible("", bluetooth.For(90s), fn(r) print("visible {outcome(r)}") end) end)
  time.after(ms(500), fn() bluetooth.set_visible("", bluetooth.For(ms(1500)), fn(r) print("visible {outcome(r)}") end) end)
  time.after(ms(550), fn() bluetooth.set_visible("", bluetooth.Always, fn(r) print("visible {outcome(r)}") end) end)
  time.after(ms(600), fn() bluetooth.set_visible("", bluetooth.Hidden, fn(r) print("visible {outcome(r)}") end) end)
  time.after(ms(650), fn() bluetooth.set_visible("", bluetooth.For(0ms), fn(r) print("visible {outcome(r)}") end) end)
  time.after(ms(700), fn() bluetooth.rename("/org/bluez/hci0/dev_CC", "Mobile", fn(r) print("rename {outcome(r)}") end) end)
  time.after(ms(750), fn() bluetooth.set_trusted("/org/bluez/hci0/dev_CC", true, fn(r) print("trust {outcome(r)}") end) end)
  time.after(ms(800), fn() bluetooth.set_blocked("/org/bluez/hci0/dev_CC", true, fn(r) print("block {outcome(r)}") end) end)
  time.after(ms(1500), fn() print("done") end)
end
"#;
    let (bus, shared, _client, dir) = setup_new("settings_args", program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    let got = lines_up_to(&lines, "", "done");
    let expected = [
        "name ok",
        "visible ok",
        "visible ok",
        "visible ok",
        "visible ok",
        "visible err no time given",
        "rename ok",
        "trust ok",
        "block ok",
    ];
    assert_eq!(got, expected.map(String::from).to_vec(), "the answers of the calls");
    let bluez = shared.lock().expect("the state is free");
    let sets = vec![
        set_call(ADAPTER, A1, "Alias", Prop::Str("Desk".into())),
        set_call(ADAPTER, A1, "DiscoverableTimeout", Prop::U32(90)),
        set_call(ADAPTER, A1, "Discoverable", Prop::Bool(true)),
        set_call(ADAPTER, A1, "DiscoverableTimeout", Prop::U32(2)),
        set_call(ADAPTER, A1, "Discoverable", Prop::Bool(true)),
        set_call(ADAPTER, A1, "DiscoverableTimeout", Prop::U32(0)),
        set_call(ADAPTER, A1, "Discoverable", Prop::Bool(true)),
        set_call(ADAPTER, A1, "Discoverable", Prop::Bool(false)),
        set_call(PHONE, D1, "Alias", Prop::Str("Mobile".into())),
        set_call(PHONE, D1, "Trusted", Prop::Bool(true)),
        set_call(PHONE, D1, "Blocked", Prop::Bool(true)),
    ];
    assert_eq!(bluez.sets, sets, "every Set, in order, with its value");
}

/// A visibility for a time whose first `Set` is refused: its answer is the refusal, and the second `Set` is not sent.
#[test]
fn a_refused_timeout_of_a_visibility_ends_it_and_sends_no_second_call() {
    let program = VISIBLE_PROGRAM.replace("HOW", "bluetooth.For(90s)");
    let (bus, shared, _client, dir) = setup_new("visible_refused", &program);
    shared.lock().expect("the state is free").fail_sets = vec!["DiscoverableTimeout".to_string()];
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "visible err could not change the visibility");
    line(&lines, "done");
    let bluez = shared.lock().expect("the state is free");
    let timeouts: Vec<&SetCall> = bluez.sets.iter().filter(|c| c.name == "DiscoverableTimeout").collect();
    assert_eq!(timeouts.len(), 1, "the timeout is sent once");
    assert_eq!(bluez.sets.len(), 1, "no Discoverable after the refusal: {:?}", bluez.sets);
}

/// An adapter that goes while its visibility waits for the answer of the timeout: the visibility ends with "no such adapter",
/// and the answer that comes late sends no `Discoverable` (no second call of a visibility that ended).
#[test]
fn an_adapter_that_goes_between_the_two_calls_of_a_visibility_sends_no_second_call() {
    let program = VISIBLE_PROGRAM.replace("HOW", "bluetooth.For(90s)");
    let (bus, shared, client, dir) = setup_new("visible_gone", &program);
    shared.lock().expect("the state is free").delay_set = Some(("DiscoverableTimeout".to_string(), 600));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(
        || shared.lock().expect("the state is free").sets.iter().any(|c| c.name == "DiscoverableTimeout"),
        "the timeout is sent",
    );
    zbus::block_on(client.call_method(Some(BLUEZ), ADAPTER, Some("org.kachel.Test"), "Gone", &()))
        .expect("Gone is answered");
    line(&lines, "visible err no such adapter");
    line(&lines, "done");
    // the answer of the timeout comes after 600 ms: it is no visibility of ours any more
    thread::sleep(Duration::from_millis(700));
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.sets.len(), 1, "no Discoverable after the adapter went: {:?}", bluez.sets);
}

/// A second visibility while the first one is open is `Busy` and sends nothing: a `Hidden` between the two calls of an `Always`
/// would be overtaken by its `Discoverable` true, and the computer would stay visible.
#[test]
fn a_visibility_while_another_one_is_open_is_busy_and_sends_nothing() {
    let program = r#"import "kachel/bluetooth"
import "std/time"

fn told(what: string, r: Result[(), bluetooth.Problem])
  match r
    Ok(_) => print("{what} ok")
    Err(p) => print("{what} err {p.text}")
  end
end

fn act()
  bluetooth.set_visible("", bluetooth.Always, fn(r) told("always", r) end)
  bluetooth.set_visible("", bluetooth.Hidden, fn(r) told("hidden", r) end)
end

pub fn main()
  bluetooth.start()
  time.after(ms(300), fn() act() end)
end
"#;
    let (bus, shared, _client, dir) = setup_new("visible_twice", program);
    shared.lock().expect("the state is free").delay_set = Some(("DiscoverableTimeout".to_string(), 300));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "hidden err busy");
    line(&lines, "always ok");
    let bluez = shared.lock().expect("the state is free");
    let names: Vec<&str> = bluez.sets.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["DiscoverableTimeout", "Discoverable"], "the refused one sends nothing");
}

/// A rename and a block that BlueZ tells by `PropertiesChanged` (no `Set` of ours) change `devices` by the signal alone.
#[test]
fn a_rename_and_a_block_that_bluez_signals_change_devices_without_a_call() {
    let program = r#"import "kachel/bluetooth"
import "std/time"

fn show(xs: [bluetooth.Device], i: int)
  if i < len(xs) then
    print("device {xs[i].name} blocked {xs[i].blocked}")
    show(xs, i + 1)
  end
end

fn tick()
  show(bluetooth.devices(), 0)
  time.after(ms(100), fn() tick() end)
end

pub fn main()
  bluetooth.start()
  time.after(ms(100), fn() tick() end)
end
"#;
    let (bus, shared, client, dir) = setup_new("signal_devices", program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    zbus::block_on(client.call_method(
        Some(BLUEZ),
        PHONE,
        Some("org.kachel.Test"),
        "Change",
        &(D1, "Blocked", Value::from(true)),
    ))
    .expect("Change is answered");
    line(&lines, "device Phone blocked true");
    zbus::block_on(client.call_method(
        Some(BLUEZ),
        PHONE,
        Some("org.kachel.Test"),
        "Change",
        &(D1, "Alias", Value::from("Mobile")),
    ))
    .expect("Change is answered");
    line(&lines, "device Mobile blocked true");
    assert!(shared.lock().expect("the state is free").sets.is_empty(), "no Set of the program");
}

/// A program of the package with no question of its own (`ACTION` is `print`): `main` is `body`, given as its statements.
fn main_program(body: &str) -> String {
    format!("{}\npub fn main()\n{body}end\n", NEW_HEADER.replace("ACTION", "print(\"no action\")"))
}

/// Allowing a pairing from outside (#322, run b): the agent is registered, asked to be the default one, and unregistered
/// once when the allowing is switched off again.
#[test]
fn allowing_registers_the_default_agent_and_switching_it_off_unregisters_once() {
    let body = "  bluetooth.start()\n  print(\"before {bluetooth.pairing_allowed()}\")\n  \
        time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end) end)\n  \
        time.after(ms(400), fn() print(\"allowed {bluetooth.pairing_allowed()}\") end)\n  \
        time.after(ms(600), fn() bluetooth.allow_pairing(false, fn(r) print(\"stop {outcome(r)}\") end) end)\n  \
        time.after(ms(900), fn() print(\"done\") end)\n";
    let (bus, shared, _client, dir) = setup_new("allow_on_off", &main_program(body));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "before false");
    line(&lines, "allow ok");
    line(&lines, "allowed true");
    line(&lines, "stop ok");
    line(&lines, "done");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.registrations.len(), 1, "the agent is registered once");
    assert_eq!(bluez.defaults.len(), 1, "the agent is asked to be the default one once");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent is sent once");
    assert!(bluez.agent.is_none(), "BlueZ has no agent any more");
}

/// Without BlueZ, allowing a pairing is `Missing`, and nothing is registered.
#[test]
fn allowing_without_bluez_is_missing() {
    let body = "  bluetooth.start()\n  bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end)\n  \
        print(\"allowed {bluetooth.pairing_allowed()}\")\n";
    let dir = scratch_plain("allow_missing", &main_program(body));
    let bus = PrivateBus::start();
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow err Missing no Bluetooth adapter");
    line(&lines, "allowed false");
}

/// A pairing of ours while the pairing is allowed uses the agent that is registered: no second RegisterAgent, the pairing
/// goes straight to Pair, and the one UnregisterAgent comes when the allowing is switched off.
#[test]
fn a_pairing_with_the_agent_registered_goes_straight_to_pair_and_one_unregister_follows_the_allowing() {
    let body = "  bluetooth.start()\n  time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end) end)\n  \
        time.after(ms(600), fn() pair() end)\n  time.after(ms(1000), fn() bluetooth.confirm() end)\n  \
        time.after(ms(1500), fn() bluetooth.allow_pairing(false, fn(r) print(\"stop {outcome(r)}\") end) end)\n  \
        time.after(ms(1900), fn() print(\"done\") end)\n";
    let (bus, shared, _client, dir) = setup_new("allow_pair_direct", &main_program(body));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    line(&lines, "pair Phone ok");
    line(&lines, "stop ok");
    line(&lines, "done");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.registrations.len(), 1, "the agent is registered once");
    assert_eq!(bluez.calls.iter().filter(|c| c.as_str() == "Pair").count(), 1, "Pair is sent once");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent is sent once");
    assert_eq!(bluez.calls.last().map(String::as_str), Some("UnregisterAgent"), "the unregister comes last");
}

/// Both orders of "our pairing ends" and "not allowed any more" leave exactly one UnregisterAgent. Pairing first: the
/// pairing ends while allowed, and the switching off unregisters. Allowing first: the switching off comes while the
/// pairing runs, and the pairing's end unregisters.
#[test]
fn our_pairing_and_the_allowing_end_in_either_order_and_leave_one_unregister() {
    let pairing_first = "  bluetooth.start()\n  time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end) end)\n  \
        time.after(ms(600), fn() pair() end)\n  time.after(ms(1000), fn() bluetooth.confirm() end)\n  \
        time.after(ms(1500), fn() bluetooth.allow_pairing(false, fn(r) print(\"stop {outcome(r)}\") end) end)\n  \
        time.after(ms(1900), fn() print(\"done\") end)\n";
    let allowing_first = "  bluetooth.start()\n  time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end) end)\n  \
        time.after(ms(600), fn() pair() end)\n  time.after(ms(800), fn() bluetooth.allow_pairing(false, fn(r) print(\"stop {outcome(r)}\") end) end)\n  \
        time.after(ms(1000), fn() bluetooth.confirm() end)\n  time.after(ms(1900), fn() print(\"done\") end)\n";
    let (bus, shared, _client, dir) = setup_new("order_pairing_first", &main_program(pairing_first));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "pair Phone ok");
    line(&lines, "stop ok");
    line(&lines, "done");
    {
        let bluez = shared.lock().expect("the state is free");
        assert_eq!(bluez.unregistrations.len(), 1, "one UnregisterAgent when the pairing ended first");
        assert_eq!(bluez.calls.last().map(String::as_str), Some("UnregisterAgent"), "the unregister comes last");
    }
    drop(_program);

    let (bus, shared, _client, dir) = setup_new("order_allowing_first", &main_program(allowing_first));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    line(&lines, "stop ok");
    line(&lines, "pair Phone ok");
    line(&lines, "done");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.unregistrations.len(), 1, "one UnregisterAgent when the allowing ended first");
    assert_eq!(bluez.calls.iter().filter(|c| c.as_str() == "Pair").count(), 1, "Pair is sent once");
}

// The requests from outside (#322, run b): BlueZ calls the agent for a device that is not ours, and the package answers
// by the question of the user, or silently (not allowed, a pairing of ours runs, a blocked device).

/// The helpers of the programs of the requests from outside: `describe` shows the pairing, `watch` prints each change and
/// calls `respond`, and `try_type` tries a code of the user.
const OUTSIDE_HELPERS: &str = r#"
fn describe(): string
  match bluetooth.pairing()
    Some(p) => if p.name == "" then "wait" else "{p.name} [{p.code}] {question(p.asks)} outside {p.outside}" end
    None => "none"
  end
end

fn allow_when_ready()
  if bluetooth.available() then
    bluetooth.allow_pairing(true, fn(r) print("allow {outcome(r)}") end)
  else
    time.after(ms(20), fn() allow_when_ready() end)
  end
end

fn try_type(code: string)
  print("typed {outcome(bluetooth.enter(code))}")
end

fn watch(last: string)
  let now = describe()
  if now != last and now != "wait" then
    print("state {now}")
    respond()
  end
  time.after(ms(20), fn() watch(now) end)
end
"#;

/// A program of the requests from outside: `main` allows pairings at 300 ms when `allow` is set, runs `extra` (statements of
/// `main`), and watches; `respond` is the body of the function that the user's answers come from, on each change.
fn outside_program(allow: bool, respond: &str, extra: &str) -> String {
    // The allowing waits until BlueZ's objects are read: `available` is false before that (a fake clock does not move it).
    let allowing = if allow { "  allow_when_ready()\n" } else { "" };
    format!(
        "{}{OUTSIDE_HELPERS}\nfn respond()\n  {respond}\nend\n\npub fn main()\n  bluetooth.start()\n  shell.bar({{output = \"HEADLESS-1\", anchor = Top, height = 30px}}, Bar {{}})\n{allowing}{extra}  watch(\"\")\nend\n{BAR_OF_TYPING}",
        NEW_HEADER.replace("ACTION", "print(\"no action\")")
    )
}

/// Makes BlueZ call the agent for `device` with `method`, as a device that is not ours does (#322).
fn from_outside(client: &Connection, method: &str, device: &str) {
    zbus::block_on(client.call_method(
        Some(BLUEZ),
        "/",
        Some("org.kachel.Test"),
        "FromOutside",
        &(method, ObjectPath::try_from(device).expect("a path")),
    ))
    .expect("FromOutside is answered");
}

/// Waits until the agent has answered `count` requests from outside.
fn wait_outside(shared: &Shared, count: usize) {
    wait_until(
        || shared.lock().expect("the state is free").outside_answers.len() >= count,
        "the agent answers the request from outside",
    );
}

/// The user says yes to a request from outside that asks for a code to compare: the agent answers Ok once, and the pairing
/// from outside waits for BlueZ's `Paired`, with nothing trusted yet.
#[test]
fn an_outside_confirmation_is_shown_and_its_yes_is_answered_once() {
    let program = outside_program(true, "bluetooth.confirm()", "");
    let (bus, shared, client, dir) = setup_new("outside_confirm", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    line(&lines, "state none");
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation Ok".to_string()], "the agent answered Ok once");
    assert!(bluez.trusted.is_empty() && bluez.connects.is_empty(), "nothing is trusted or connected before Paired");
}

/// The user refuses a request from outside for a yes or no: the agent gets `Rejected`, and the question is gone.
#[test]
fn an_outside_authorization_is_yes_or_no_and_a_refusal_is_rejected() {
    let program = outside_program(true, "bluetooth.refuse()", "");
    let (bus, shared, client, dir) = setup_new("outside_authorize", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestAuthorization", PHONE);
    line(&lines, "state Phone [] Allow outside true");
    line(&lines, "state none");
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(
        bluez.outside_answers,
        vec!["RequestAuthorization org.bluez.Error.Rejected".to_string()],
        "the refusal is Rejected"
    );
}

/// A PIN that the device asks for is typed by the user: an invalid one is refused and sends nothing, and the valid one is
/// sent once, as the answer of the request.
#[test]
fn an_outside_pin_is_typed_and_only_a_valid_one_is_sent() {
    let program = outside_program(true, "try_type(\"\")\n  try_type(\"1234\")", "");
    let (bus, shared, client, dir) = setup_new("outside_pin", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestPinCode", PHONE);
    line(&lines, "state Phone [] TypePin outside true");
    line(&lines, "typed err Refused a PIN has 1 to 16 characters");
    line(&lines, "typed ok");
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.typed, vec!["pin 1234".to_string()], "only the valid PIN was sent");
    assert_eq!(bluez.outside_answers, vec!["RequestPinCode pin 1234".to_string()], "the PIN is the answer");
}

/// A passkey that the device asks for is typed by the user: seven digits are refused, and 42 is sent as 42.
#[test]
fn an_outside_passkey_is_typed_and_only_a_valid_one_is_sent() {
    let program = outside_program(true, "try_type(\"1234567\")\n  try_type(\"42\")", "");
    let (bus, shared, client, dir) = setup_new("outside_passkey", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestPasskey", PHONE);
    line(&lines, "state Phone [] TypePasskey outside true");
    line(&lines, "typed err Refused a passkey is up to 6 digits");
    line(&lines, "typed ok");
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.typed, vec!["passkey 42".to_string()], "only the valid passkey was sent");
    assert_eq!(bluez.outside_answers, vec!["RequestPasskey passkey 42".to_string()], "the passkey is the answer");
}

/// A code that the device shows is shown with no question; the device cancels, and the pairing is gone.
#[test]
fn an_outside_display_is_shown_and_a_cancel_by_the_device_ends_it() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("outside_display", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "DisplayPasskey", PHONE);
    line(&lines, "state Phone [000042] Nothing outside true");
    wait_outside(&shared, 1);
    from_outside(&client, "Cancel", PHONE);
    line(&lines, "state none");
    wait_outside(&shared, 2);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers, vec!["DisplayPasskey shown".to_string(), "Cancel Ok".to_string()]);
}

/// Pairings from outside are not allowed: while a pairing of ours runs (the agent is registered for it), a request from
/// another device is refused silently. Without a pairing of ours the agent is not registered, so BlueZ does not call it.
#[test]
fn a_request_from_outside_is_refused_silently_while_pairings_are_not_allowed() {
    let program = outside_program(false, "print(\"no action\")", "  time.after(ms(500), fn() pair() end)\n");
    let (bus, shared, client, dir) = setup_new("outside_not_allowed", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "state Phone [004217] ConfirmCode outside false");
    from_outside(&client, "RequestConfirmation", &format!("{ADAPTER}/dev_GG"));
    wait_outside(&shared, 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(lines.try_iter().all(|l| !l.starts_with("state Tablet")), "no question is shown");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]);
}

/// A blocked device is refused silently, even while pairings are allowed.
#[test]
fn a_request_from_a_blocked_device_is_refused_silently() {
    // The program reads the devices first: a property is read once it is asked for, and its value comes later.
    let program = outside_program(
        true,
        "print(\"no action\")",
        "  time.after(ms(100), fn() print(\"devices {len(bluetooth.devices())}\") end)\n",
    );
    let (bus, shared, client, dir) = setup_new("outside_blocked", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    let tablet = format!("{ADAPTER}/dev_GG");
    zbus::block_on(client.call_method(
        Some(BLUEZ),
        tablet.as_str(),
        Some("org.kachel.Test"),
        "Change",
        &("org.bluez.Device1", "Blocked", Value::from(true)),
    ))
    .expect("Change is answered");
    std::thread::sleep(Duration::from_millis(300));
    from_outside(&client, "RequestConfirmation", &tablet);
    wait_outside(&shared, 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(lines.try_iter().all(|l| !l.starts_with("state Tablet")), "no question is shown for the blocked device");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]);
}

/// While a pairing of ours with the phone runs, a request from another device is refused silently; the pairing of ours
/// keeps its own question.
#[test]
fn a_request_from_another_device_is_refused_while_a_pairing_of_ours_runs() {
    let program = outside_program(true, "print(\"no action\")", "  time.after(ms(500), fn() pair() end)\n");
    let (bus, shared, client, dir) = setup_new("outside_busy", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    line(&lines, "state Phone [004217] ConfirmCode outside false");
    from_outside(&client, "RequestConfirmation", &format!("{ADAPTER}/dev_GG"));
    wait_outside(&shared, 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(lines.try_iter().all(|l| !l.starts_with("state Tablet")), "no question is shown for the other device");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]);
}

// The ends of a pairing from outside (#322, run b, point 3), and BlueZ away and back (point 4).

/// Sets a property of the fake BlueZ on `path`, as BlueZ changes it by itself: the program hears `PropertiesChanged`.
fn change(client: &Connection, path: &str, iface: &str, name: &str, value: Value<'static>) {
    zbus::block_on(client.call_method(Some(BLUEZ), path, Some("org.kachel.Test"), "Change", &(iface, name, value)))
        .expect("Change is answered");
}

/// The last line of the program that starts with `state `, or "" when there is none yet.
fn last_state(lines: &[String]) -> String {
    lines.iter().rev().find(|l| l.starts_with("state ")).cloned().unwrap_or_default()
}

/// A device that BlueZ paired after the user said yes is trusted and not connected; the pairing ends with the trust.
#[test]
fn an_outside_pairing_that_bluez_pairs_after_a_yes_is_trusted_and_not_connected() {
    let program = outside_program(true, "bluetooth.confirm()", "");
    let (bus, shared, client, dir) = setup_new("outside_paired_yes", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state none");
    change(&client, PHONE, "org.bluez.Device1", "Paired", Value::from(true));
    wait_until(|| !shared.lock().expect("the state is free").trusted.is_empty(), "Trusted is set");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.trusted, vec![(PHONE.to_string(), true)], "Trusted was set once, to true");
    assert!(bluez.connects.is_empty(), "no Connect for a pairing from outside");
    assert!(bluez.cancels.is_empty(), "nothing is cancelled");
}

/// A refused pairing from outside is not trusted, even when BlueZ pairs the device afterwards.
#[test]
fn an_outside_pairing_that_is_refused_is_not_trusted_when_bluez_pairs_later() {
    let program = outside_program(true, "bluetooth.refuse()", "");
    let (bus, shared, client, dir) = setup_new("outside_paired_refused", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state none");
    change(&client, PHONE, "org.bluez.Device1", "Paired", Value::from(true));
    std::thread::sleep(Duration::from_millis(300));
    let bluez = shared.lock().expect("the state is free");
    assert!(bluez.trusted.is_empty(), "no Trusted after a refusal");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]);
}

/// A question that is still open when BlueZ pairs the device is not a yes: nothing is trusted, and the question is refused.
#[test]
fn an_open_question_is_not_trusted_when_bluez_pairs_the_device() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("outside_paired_open", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    change(&client, PHONE, "org.bluez.Device1", "Paired", Value::from(true));
    line(&lines, "state none");
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert!(bluez.trusted.is_empty(), "no Trusted without a yes");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]);
}

/// A code that the device shows and that BlueZ pairs is trusted, as the user did not refuse it.
#[test]
fn a_shown_code_that_bluez_pairs_is_trusted() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("outside_paired_shown", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "DisplayPasskey", PHONE);
    line(&lines, "state Phone [000042] Nothing outside true");
    change(&client, PHONE, "org.bluez.Device1", "Paired", Value::from(true));
    line(&lines, "state none");
    wait_until(|| !shared.lock().expect("the state is free").trusted.is_empty(), "Trusted is set");
    assert_eq!(shared.lock().expect("the state is free").trusted, vec![(PHONE.to_string(), true)]);
}

/// The device goes while its question is open: the question is refused, and nothing is cancelled (the device is gone).
#[test]
fn a_device_that_goes_ends_its_pairing_from_outside_without_a_cancel() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("outside_device_gone", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    zbus::block_on(client.call_method(
        Some(BLUEZ),
        "/",
        Some("org.kachel.Test"),
        "Vanish",
        &(ObjectPath::try_from(PHONE).expect("a path"),),
    ))
    .expect("Vanish is answered");
    line(&lines, "state none");
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert!(bluez.cancels.is_empty(), "no CancelPairing for a device that is gone");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]);
}

/// The adapter goes while a pairing from outside runs: the pairing ends, with nothing sent to the gone adapter.
#[test]
fn an_adapter_that_goes_ends_a_pairing_from_outside() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("outside_adapter_gone", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "DisplayPasskey", PHONE);
    line(&lines, "state Phone [000042] Nothing outside true");
    zbus::block_on(client.call_method(Some(BLUEZ), ADAPTER, Some("org.kachel.Test"), "Gone", &()))
        .expect("Gone is answered");
    line(&lines, "state none");
    wait_outside(&shared, 1);
}

/// BlueZ goes away: the pairing from outside ends. When BlueZ comes back, the package registers its agent again, as its
/// permission to pair still stands, and a request from outside is answered again.
#[test]
fn bluez_away_ends_a_pairing_from_outside_and_back_registers_the_agent_again() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("outside_bluez_away", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    zbus::block_on(client.call_method(Some(BLUEZ), "/", Some("org.kachel.Test"), "Leave", &()))
        .expect("Leave is answered");
    // BlueZ is the caller of the question: with BlueZ gone nobody is left to answer it, so none is sent.
    line(&lines, "state none");
    let own = shared.lock().expect("the state is free").own_name.clone().expect("BlueZ has a unique name");
    zbus::block_on(client.call_method(Some(own.as_str()), "/", Some("org.kachel.Test"), "Return", &()))
        .expect("Return is answered");
    wait_until(|| shared.lock().expect("the state is free").registrations.len() == 2, "the agent is registered again");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    wait_until(|| shared.lock().expect("the state is free").defaults.len() == 2, "the default agent is asked again");
}

/// A question from outside runs out after 30 s: the pairing ends with the refusal of the question.
#[test]
fn a_question_from_outside_runs_out_after_30_seconds() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("outside_30s", &program);
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &program, &bus.address, &bus.address);
    advance_until(&live, || live.lines().iter().any(|l| l == "allow ok"), "pairings are allowed");
    from_outside(&client, "RequestConfirmation", PHONE);
    advance_until(
        &live,
        || last_state(&live.lines()) == "state Phone [004217] ConfirmCode outside true",
        "the question",
    );
    for _ in 0..28 {
        live.call("clock.advance", json!({"by": 1000}));
    }
    live.call("clock.advance", json!({"by": 1000}));
    assert_eq!(last_state(&live.lines()), "state Phone [004217] ConfirmCode outside true", "open at 29 s");
    advance_until(&live, || last_state(&live.lines()) == "state none", "the question is gone at 30 s");
    wait_outside(&shared, 1);
    assert_eq!(
        shared.lock().expect("the state is free").outside_answers,
        vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]
    );
}

/// An old timer does not end a newer question: the first question is answered at 1 s; the second is asked at 10 s and runs
/// until 40 s, and the timer of the first (at 30 s) does not end it.
#[test]
fn an_old_timer_of_an_answered_question_does_not_end_a_newer_question() {
    let program =
        outside_program(true, "print(\"no action\")", "  time.after(ms(1000), fn() bluetooth.confirm() end)\n");
    let (bus, shared, client, dir) = setup_new("outside_old_timer", &program);
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &program, &bus.address, &bus.address);
    advance_until(&live, || live.lines().iter().any(|l| l == "allow ok"), "pairings are allowed");
    from_outside(&client, "RequestConfirmation", PHONE);
    advance_until(
        &live,
        || live.lines().iter().any(|l| l == "state Phone [004217] ConfirmCode outside true"),
        "the first question",
    );
    advance_until(&live, || last_state(&live.lines()) == "state none", "the first question is answered at 1 s");
    for _ in 0..9 {
        live.call("clock.advance", json!({"by": 1000}));
    }
    from_outside(&client, "RequestConfirmation", PHONE);
    advance_until(
        &live,
        || last_state(&live.lines()) == "state Phone [004217] ConfirmCode outside true",
        "the second question",
    );
    for _ in 0..25 {
        live.call("clock.advance", json!({"by": 1000}));
    }
    assert_eq!(
        last_state(&live.lines()),
        "state Phone [004217] ConfirmCode outside true",
        "the second is open at 35 s"
    );
    advance_until(&live, || last_state(&live.lines()) == "state none", "the second runs out at 40 s");
    wait_outside(&shared, 2);
    assert_eq!(
        shared.lock().expect("the state is free").outside_answers,
        vec!["RequestConfirmation Ok".to_string(), "RequestConfirmation org.bluez.Error.Rejected".to_string()]
    );
}

/// A pairing from outside ends 60 s after its last request: a second request of the same device at 30 s keeps it open at
/// 70 s, and it ends at 90 s.
#[test]
fn a_pairing_from_outside_ends_60_seconds_after_its_last_request() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("outside_60s", &program);
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &program, &bus.address, &bus.address);
    advance_until(&live, || live.lines().iter().any(|l| l == "allow ok"), "pairings are allowed");
    from_outside(&client, "DisplayPasskey", PHONE);
    advance_until(
        &live,
        || last_state(&live.lines()) == "state Phone [000042] Nothing outside true",
        "the code is shown",
    );
    for _ in 0..30 {
        live.call("clock.advance", json!({"by": 1000}));
    }
    from_outside(&client, "DisplayPasskey", PHONE);
    wait_outside(&shared, 2);
    for _ in 0..40 {
        live.call("clock.advance", json!({"by": 1000}));
    }
    assert_eq!(last_state(&live.lines()), "state Phone [000042] Nothing outside true", "open at 70 s");
    for _ in 0..21 {
        live.call("clock.advance", json!({"by": 1000}));
    }
    advance_until(&live, || last_state(&live.lines()) == "state none", "the pairing ends at 90 s");
}

/// A reload while a question from outside is open (#322, point 4): the question ends, BlueZ is told to cancel the device,
/// the agent is unregistered once, and the reloaded run is not allowed to pair from outside until its `main` says so.
#[test]
fn a_reload_ends_an_open_question_from_outside_and_forgets_the_allowing() {
    let first = "  bluetooth.allow_pairing(true, fn(r) print(\"allowing\") end)\n";
    let (bus, shared, client, dir) = setup_new("reload_outside_question", &reload_program(first));
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &reload_program(first), &bus.address, &bus.address);
    advance_until(&live, || live.lines().iter().any(|l| l == "allowing"), "pairings are allowed");
    from_outside(&client, "RequestConfirmation", PHONE);
    std::thread::sleep(Duration::from_millis(300));
    live.reload_after(&format!(
        "-- edited\n{}",
        reload_program("  print(\"allowed {bluetooth.pairing_allowed()}\")\n  show()\n")
    ));
    advance_until(&live, || live.lines().iter().any(|l| l == "allowed false"), "the reloaded run is not allowed");
    advance_until(&live, || live.lines().iter().any(|l| l == "pairing none"), "the reloaded run has no question");
    advance_until(
        &live,
        || !shared.lock().expect("the state is free").unregistrations.is_empty(),
        "UnregisterAgent arrives",
    );
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.unregistrations.len(), 1, "UnregisterAgent was sent once by the reload");
    assert_eq!(bluez.cancels, vec![PHONE.to_string()], "CancelPairing for the device of the open question");
}

/// A reload forgets the allowing: the reloaded `main` sees `pairing_allowed` false, and it allows again, which registers the
/// agent again (the old one is unregistered by the reload).
#[test]
fn a_reload_forgets_the_allowing_and_the_new_main_allows_again() {
    let first = "  bluetooth.allow_pairing(true, fn(r) print(\"allowing\") end)\n";
    let (bus, shared, _client, dir) = setup_new("reload_allowing", &reload_program(first));
    let live = common::live::Live::start_on_buses_fake_clock(&dir, &reload_program(first), &bus.address, &bus.address);
    advance_until(&live, || live.lines().iter().any(|l| l == "allowing"), "pairings are allowed");
    live.reload_after(&format!(
        "-- edited\n{}",
        reload_program(
            "  print(\"allowed {bluetooth.pairing_allowed()}\")\n  bluetooth.allow_pairing(true, fn(r) print(\"again\") end)\n"
        )
    ));
    advance_until(&live, || live.lines().iter().any(|l| l == "again"), "the new main allows again");
    let lines = live.lines();
    assert!(lines.iter().any(|l| l == "allowed false"), "the reloaded run starts not allowed: {lines:?}");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.registrations.len(), 2, "the agent is registered again by the new allowing");
    assert_eq!(bluez.unregistrations.len(), 1, "the reload unregisters the old agent once");
    assert_eq!(bluez.defaults.len(), 2, "the default agent is asked again");
}

// The corrections of run b (#322, work order wo-322b). Each test names its point of the order.

const TABLET_PATH: &str = "/org/bluez/hci0/dev_GG";

/// Point 1: an open question from outside is no yes for `AuthorizeService`.
#[test]
fn an_open_question_from_outside_is_not_a_yes_for_authorize_service() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("wo_b_open_authorize", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    from_outside(&client, "AuthorizeService", PHONE);
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(
        bluez.outside_answers,
        vec!["AuthorizeService org.bluez.Error.Rejected".to_string()],
        "the open question is no yes"
    );
}

/// Point 1: after the user's yes, `AuthorizeService` for the same device is Ok.
#[test]
fn authorize_service_after_the_yes_is_ok() {
    let program = outside_program(true, "bluetooth.confirm()", "");
    let (bus, shared, client, dir) = setup_new("wo_b_yes_authorize", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    line(&lines, "state none");
    from_outside(&client, "AuthorizeService", PHONE);
    wait_outside(&shared, 2);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(
        bluez.outside_answers,
        vec!["RequestConfirmation Ok".to_string(), "AuthorizeService Ok".to_string()],
        "the yes lets the service in"
    );
}

/// Point 1: a paired device without an action of ours gets no silent yes, also while pairings are allowed.
#[test]
fn a_paired_device_without_an_action_is_not_authorized_while_allowed() {
    // The program reads the devices once BlueZ's objects are there: a property is read once it is asked for, and its value
    // comes later. The request comes after that read, so the paired state is known to the package.
    let program = outside_program(
        true,
        "print(\"no action\")",
        "  time.after(ms(1000), fn() print(\"devices {len(bluetooth.devices())}\") end)\n",
    );
    let (bus, shared, client, dir) = setup_new("wo_b_paired_authorize", &program);
    shared.lock().expect("the state is free").devices.get_mut(PHONE).expect("the phone").paired = true;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    line(&lines, "devices");
    std::thread::sleep(Duration::from_millis(300));
    from_outside(&client, "AuthorizeService", PHONE);
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers, vec!["AuthorizeService org.bluez.Error.Rejected".to_string()]);
}

/// Point 2: a refusal of a pairing from outside ends it at once: another device can be paired.
#[test]
fn a_refused_pairing_from_outside_is_over_and_another_pair_is_not_busy() {
    let program = outside_program(
        true,
        "bluetooth.refuse()",
        "  time.after(ms(1500), fn() bluetooth.pair(\"/org/bluez/hci0/dev_GG\", fn(r) print(\"tablet {outcome(r)}\") end) end)\n",
    );
    let (bus, _shared, client, dir) = setup_new("wo_b_refused_then_pair", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    line(&lines, "state none");
    let next = line(&lines, "tablet");
    assert_ne!(next, "tablet err Busy busy", "the refused pairing from outside must not keep the device busy");
}

/// Point 2: after a refusal, a new request of the same device shows its question again.
#[test]
fn a_new_request_of_the_same_device_after_a_refusal_shows_its_question() {
    let program = outside_program(true, "bluetooth.refuse()", "");
    let (bus, shared, client, dir) = setup_new("wo_b_refused_again", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    line(&lines, "state none");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    wait_outside(&shared, 2);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers.len(), 2, "each request is answered once");
}

/// Point 3: allowing is switched off before the user said yes: the question from outside is refused at once, and the
/// agent is unregistered once.
#[test]
fn allowing_off_before_the_yes_refuses_the_question_from_outside_at_once() {
    let program = outside_program(true, "bluetooth.allow_pairing(false, fn(r) print(\"stop {outcome(r)}\") end)", "");
    let (bus, shared, client, dir) = setup_new("wo_b_off_before_yes", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    line(&lines, "stop ok");
    line(&lines, "state none");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    wait_outside(&shared, 1);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]);
    assert_eq!(bluez.unregistrations.len(), 1, "one UnregisterAgent");
    assert!(bluez.cancels.is_empty(), "the question was answered, so the device is not cancelled");
}

/// Point 3: allowing is switched off after the user said yes: the pairing runs to its end, and the agent stays until then.
#[test]
fn allowing_off_after_the_yes_keeps_the_agent_until_the_pairing_ends() {
    let respond = "bluetooth.confirm()\n  bluetooth.allow_pairing(false, fn(r) print(\"stop {outcome(r)}\") end)";
    let program = outside_program(true, respond, "");
    let (bus, shared, client, dir) = setup_new("wo_b_off_after_yes", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    line(&lines, "stop ok");
    line(&lines, "state none");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        shared.lock().expect("the state is free").unregistrations.is_empty(),
        "the agent stays while the pairing runs"
    );
    change(&client, PHONE, D1, "Paired", Value::from(true));
    wait_until(|| !shared.lock().expect("the state is free").trusted.is_empty(), "Trusted is set");
    wait_until(|| shared.lock().expect("the state is free").unregistrations.len() == 1, "one UnregisterAgent");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.trusted, vec![(PHONE.to_string(), true)]);
    assert_eq!(bluez.registrations.len(), 1, "the agent is registered once");
}

/// Point 4: BlueZ refuses the registration of the allowing: the allowing is off, and the callback says so.
#[test]
fn a_refused_registration_leaves_the_allowing_off() {
    let body = "  bluetooth.start()\n  time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end) end)\n  \
        time.after(ms(900), fn() print(\"allowed {bluetooth.pairing_allowed()}\") end)\n";
    let (bus, shared, _client, dir) = setup_new("wo_b_refused_register", &main_program(body));
    shared.lock().expect("the state is free").fail_register = true;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow err Refused could not allow pairings");
    line(&lines, "allowed false");
}

/// Point 4: BlueZ refuses the default agent: the allowing is off, and the agent that is not needed any more is unregistered.
#[test]
fn a_refused_default_agent_leaves_the_allowing_off_and_unregisters() {
    let body = "  bluetooth.start()\n  time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end) end)\n  \
        time.after(ms(900), fn() print(\"allowed {bluetooth.pairing_allowed()}\") end)\n";
    let (bus, shared, _client, dir) = setup_new("wo_b_refused_default", &main_program(body));
    shared.lock().expect("the state is free").fail_default = true;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow err Refused could not allow pairings");
    line(&lines, "allowed false");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    assert_eq!(shared.lock().expect("the state is free").unregistrations.len(), 1);
}

/// Point 5: BlueZ goes while the registration is open and comes back: the late answer of the first registration changes
/// nothing, the agent is registered again, and the allowing stands.
#[test]
fn bluez_away_while_the_registration_is_open_and_back_registers_again_once() {
    let body = "  bluetooth.start()\n  time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end) end)\n  \
        time.after(ms(2600), fn() print(\"allowed {bluetooth.pairing_allowed()}\") end)\n";
    let (bus, shared, client, dir) = setup_new("wo_b_registration_away", &main_program(body));
    shared.lock().expect("the state is free").register_later_ms = 1000;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").registrations.len() == 1, "the registration is sent");
    zbus::block_on(client.call_method(Some(BLUEZ), "/", Some("org.kachel.Test"), "Leave", &()))
        .expect("Leave is answered");
    line(&lines, "allow err Missing no Bluetooth adapter");
    let own = shared.lock().expect("the state is free").own_name.clone().expect("BlueZ has a unique name");
    zbus::block_on(client.call_method(Some(own.as_str()), "/", Some("org.kachel.Test"), "Return", &()))
        .expect("Return is answered");
    wait_until(|| shared.lock().expect("the state is free").defaults.len() == 1, "the default agent is asked");
    std::thread::sleep(Duration::from_millis(500));
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.registrations.len(), 2, "the agent is registered again");
    assert_eq!(bluez.defaults.len(), 1, "the late answer of the first registration asks for nothing");
    drop(bluez);
    line(&lines, "allowed true");
}

/// Pairings that the user stops allowing while BlueZ is away stay forbidden when BlueZ comes back.
#[test]
fn allowing_off_while_bluez_is_away_does_not_come_back_with_bluez() {
    let body = "  bluetooth.start()\n  time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"allow {outcome(r)}\") end) end)\n  \
        time.after(ms(2000), fn() bluetooth.allow_pairing(false, fn(r) print(\"off {outcome(r)}\") end) end)\n";
    let (bus, shared, client, dir) = setup_new("outside_off_away", &main_program(body));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    zbus::block_on(client.call_method(Some(BLUEZ), "/", Some("org.kachel.Test"), "Leave", &()))
        .expect("Leave is answered");
    line(&lines, "off ok");
    let own = shared.lock().expect("the state is free").own_name.clone().expect("BlueZ has a unique name");
    zbus::block_on(client.call_method(Some(own.as_str()), "/", Some("org.kachel.Test"), "Return", &()))
        .expect("Return is answered");
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(shared.lock().expect("the state is free").registrations.len(), 1, "no new registration");
}

/// Point 6: a registration answered during a pairing from outside sends no `Pair` for that device.
#[test]
fn a_registration_answered_during_a_pairing_from_outside_sends_no_pair() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("wo_b_no_pair_from_outside", &program);
    shared.lock().expect("the state is free").register_later_ms = 1000;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").registrations.len() == 1, "the registration is sent");
    zbus::block_on(client.call_method(Some(BLUEZ), "/", Some("org.kachel.Test"), "Leave", &()))
        .expect("Leave is answered");
    let own = shared.lock().expect("the state is free").own_name.clone().expect("BlueZ has a unique name");
    zbus::block_on(client.call_method(Some(own.as_str()), "/", Some("org.kachel.Test"), "Return", &()))
        .expect("Return is answered");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    std::thread::sleep(Duration::from_millis(1500));
    let bluez = shared.lock().expect("the state is free");
    assert!(!bluez.calls.iter().any(|c| c == "Pair"), "no Pair for a device that is not ours: {:?}", bluez.calls);
}

/// Point 5 (on, off, on): the answer of the first default-agent request does not finish the second allowing.
#[test]
fn on_off_on_finishes_the_second_allowing_only_with_its_own_answer() {
    let body = "  bluetooth.start()\n  time.after(ms(300), fn() bluetooth.allow_pairing(true, fn(r) print(\"one {outcome(r)}\") end) end)\n  \
        time.after(ms(350), fn() bluetooth.allow_pairing(false, fn(r) print(\"off {outcome(r)}\") end) end)\n  \
        time.after(ms(400), fn() bluetooth.allow_pairing(true, fn(r) print(\"two {outcome(r)}\") end) end)\n  \
        time.after(ms(900), fn() print(\"probe\") end)\n";
    let (bus, shared, _client, dir) = setup_new("wo_b_on_off_on", &main_program(body));
    shared.lock().expect("the state is free").default_delay_ms = 400;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "one err Refused could not allow pairings");
    line(&lines, "off ok");
    line(&lines, "probe");
    line(&lines, "two ok");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.defaults.len(), 2, "each allowing asks for the default agent once");
}

/// Point 7: a device that BlueZ already has as paired keeps its question open until the user's yes.
#[test]
fn a_paired_device_keeps_its_question_from_outside_until_the_yes() {
    let program = outside_program(true, "time.after(ms(400), fn() bluetooth.confirm() end)", "");
    let (bus, shared, client, dir) = setup_new("wo_b_paired_question", &program);
    shared.lock().expect("the state is free").devices.get_mut(PHONE).expect("the phone").paired = true;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    std::thread::sleep(Duration::from_millis(250));
    assert!(lines.try_iter().all(|l| !l.starts_with("state none")), "the question stays open before the yes");
    line(&lines, "state none");
    wait_until(|| !shared.lock().expect("the state is free").trusted.is_empty(), "Trusted is set");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.trusted, vec![(PHONE.to_string(), true)], "the yes ends the pairing with the trust");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation Ok".to_string()]);
}

/// Point 8: a device blocked before the program reads it is refused, while allowing has read its state.
#[test]
fn a_blocked_device_is_refused_when_the_program_never_read_its_devices() {
    let program = outside_program(true, "print(\"no action\")", "");
    let (bus, shared, client, dir) = setup_new("wo_b_blocked_unread", &program);
    shared.lock().expect("the state is free").devices.get_mut(TABLET_PATH).expect("the tablet").blocked = true;
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    std::thread::sleep(Duration::from_millis(300));
    from_outside(&client, "RequestConfirmation", TABLET_PATH);
    wait_outside(&shared, 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(lines.try_iter().all(|l| !l.starts_with("state Tablet")), "no question for the blocked device");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.outside_answers, vec!["RequestConfirmation org.bluez.Error.Rejected".to_string()]);
}

/// Point 9: while the trust is being set, the device is still paired from outside: `AuthorizeService` gets its yes, and
/// after the answer of `Trusted` the pairing is over.
#[test]
fn authorize_service_before_the_trust_answer_is_a_yes_and_after_it_a_no() {
    let program = outside_program(true, "bluetooth.confirm()", "");
    let (bus, shared, client, dir) = setup_new("wo_b_trust_window", &program);
    shared.lock().expect("the state is free").delay_set = Some(("Trusted".to_string(), 600));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    line(&lines, "state none");
    change(&client, PHONE, D1, "Paired", Value::from(true));
    wait_until(|| !shared.lock().expect("the state is free").trusted.is_empty(), "Trusted is sent");
    from_outside(&client, "AuthorizeService", PHONE);
    wait_outside(&shared, 2);
    std::thread::sleep(Duration::from_millis(900));
    from_outside(&client, "AuthorizeService", PHONE);
    wait_outside(&shared, 3);
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(
        bluez.outside_answers,
        vec![
            "RequestConfirmation Ok".to_string(),
            "AuthorizeService Ok".to_string(),
            "AuthorizeService org.bluez.Error.Rejected".to_string()
        ],
        "a yes while Trusted is set, a no after its answer"
    );
}

/// Point 10: `pair` is `Busy` while a pairing from outside runs, for another device too.
#[test]
fn pair_is_busy_while_a_pairing_from_outside_runs() {
    let respond = "bluetooth.pair(\"/org/bluez/hci0/dev_GG\", fn(r) print(\"tablet {outcome(r)}\") end)";
    let program = outside_program(true, respond, "");
    let (bus, _shared, client, dir) = setup_new("wo_b_busy_outside", &program);
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    line(&lines, "allow ok");
    from_outside(&client, "RequestConfirmation", PHONE);
    line(&lines, "state Phone [004217] ConfirmCode outside true");
    line(&lines, "tablet err Busy busy");
}
