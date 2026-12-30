//! The Bluetooth pairing of the sample bar (#305) on the private bus (ADR 0102, point 7). A small BlueZ of the test owns
//! `org.bluez` on the private bus. It keeps the agent that the program registers and calls it back under the unique name
//! that registered it, as BlueZ does, and it records what the agent answers and what the program sends to BlueZ.
//!
//! The program is the package `examples/bar/bluetooth`, reached as a symlink in the test's directory. Both bus addresses
//! of the program (session and system) are the address of the private bus (`run_streaming_on(dir, bus, bus, ..)`), so
//! the program never reaches the bus of the machine.

mod common;

use std::collections::HashMap;
use std::fs;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::bus::{run_streaming_on, wait_until, PrivateBus};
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

/// What the fake BlueZ knows of a device: its name and its state.
#[derive(Clone)]
struct Device {
    name: String,
    paired: bool,
    connected: bool,
    trusted: bool,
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
    /// The answer of the agent to each `RequestConfirmation`: `Ok`, or the name of the error it returned.
    answers: Vec<String>,
    /// The devices of each `CancelPairing`, in order.
    cancels: Vec<String>,
    /// The devices of each `Connect`, in order.
    connects: Vec<String>,
    /// Each `Trusted` that the program set: the device and its value.
    trusted: Vec<(String, bool)>,
    devices: HashMap<String, Device>,
}

type Shared = Arc<Mutex<Bluez>>;

fn new_bluez() -> Bluez {
    let mut bluez = Bluez::default();
    let phone = Device { name: "Phone".into(), paired: false, connected: false, trusted: false };
    bluez.devices.insert(PHONE.to_string(), phone);
    bluez.devices.insert(format!("{ADAPTER}/dev_GG"), Device { name: "Tablet".into(), ..bluez_device() });
    bluez.devices.insert(format!("{ADAPTER}/dev_HH"), Device { name: "Watch".into(), ..bluez_device() });
    bluez
}

fn bluez_device() -> Device {
    Device { name: String::new(), paired: false, connected: false, trusted: false }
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
    let device = bluez.devices.get(path);
    match (interface, name) {
        ("org.bluez.Adapter1", "Powered") if path == ADAPTER => Some(Variant::Bool(true)),
        ("org.bluez.Device1", "Name") | ("org.bluez.Device1", "Alias") => {
            device.map(|d| Variant::Str(d.name.clone().into()))
        }
        ("org.bluez.Device1", "Paired") => device.map(|d| Variant::Bool(d.paired)),
        ("org.bluez.Device1", "Connected") => device.map(|d| Variant::Bool(d.connected)),
        ("org.bluez.Device1", "Trusted") => device.map(|d| Variant::Bool(d.trusted)),
        _ => None,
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
            {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.agent = Some((sender.clone(), agent_path.to_string(), capability));
                bluez.registrations.push(sender);
            }
            connection.reply(&header, &()).await.expect("RegisterAgent is answered");
        }
        ("org.bluez.AgentManager1", "UnregisterAgent") => {
            {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.agent = None;
                bluez.unregistrations.push(sender);
            }
            connection.reply(&header, &()).await.expect("UnregisterAgent is answered");
        }
        ("org.bluez.Device1", "Pair") => {
            let (connection, shared) = (connection.clone(), shared.clone());
            thread::spawn(move || zbus::block_on(pair(&connection, &shared, message)));
        }
        ("org.bluez.Device1", "CancelPairing") => {
            shared.lock().expect("the state is free").cancels.push(path);
            connection.reply(&header, &()).await.expect("CancelPairing is answered");
        }
        ("org.bluez.Device1", "Connect") => {
            {
                let mut bluez = shared.lock().expect("the state is free");
                bluez.connects.push(path.clone());
                if let Some(d) = bluez.devices.get_mut(&path) {
                    d.connected = true;
                }
            }
            connection.reply(&header, &()).await.expect("Connect is answered");
        }
        ("org.bluez.Adapter1", "StartDiscovery") | ("org.bluez.Adapter1", "StopDiscovery") => {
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
                let flag = bool::try_from(value).expect("Trusted is a boolean");
                let mut bluez = shared.lock().expect("the state is free");
                bluez.trusted.push((path.clone(), flag));
                if let Some(d) = bluez.devices.get_mut(&path) {
                    d.trusted = flag;
                }
            }
            connection.reply(&header, &()).await.expect("Set is answered");
        }
        _ => {
            connection
                .reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &"no such method")
                .await
                .expect("the error is sent");
        }
    }
}

/// `Pair` of the fake device: the agent of the caller is asked for the passkey, and the answer decides. Ok pairs the
/// device; an error is refused with `AuthenticationRejected`. No agent registered: the pairing fails.
async fn pair(connection: &Connection, shared: &Shared, message: zbus::Message) {
    let header = message.header();
    let device = header.path().map(|p| p.to_string()).unwrap_or_default();
    let agent = shared.lock().expect("the state is free").agent.clone();
    let Some((unique, agent_path, _capability)) = agent else {
        connection
            .reply_error(&header, "org.bluez.Error.Failed", &"no agent is registered")
            .await
            .expect("the error is sent");
        return;
    };
    let asked = connection
        .call_method(
            Some(unique.as_str()),
            agent_path.as_str(),
            Some(AGENT_IFACE),
            "RequestConfirmation",
            &(ObjectPath::try_from(device.as_str()).expect("a path"), PASSKEY),
        )
        .await;
    match asked {
        Ok(_) => {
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

/// A directory of a test: the program `main.kl` and the package `bluetooth`, a symlink to `examples/bar/bluetooth`.
fn scratch(name: &str, program: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("bluetooth_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bar/bluetooth");
    let package = fs::canonicalize(&package).expect("the package of the bar exists");
    std::os::unix::fs::symlink(package, dir.join("bluetooth")).expect("the package is linked");
    dir
}

/// The private bus with the fake BlueZ on it, a client of that bus, and a directory with `program`.
fn setup(name: &str, program: &str) -> (PrivateBus, Shared, Connection, PathBuf) {
    let bus = PrivateBus::start();
    let shared: Shared = Arc::new(Mutex::new(new_bluez()));
    serve_bluez(bus.address.clone(), shared.clone());
    let client = bus_client(&bus.address);
    wait_until(|| owns(&client, BLUEZ), "the fake BlueZ owns its name");
    let dir = scratch(name, program);
    (bus, shared, client, dir)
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

/// The line that starts with `prefix`, for at most 2 s.
fn line(lines: &mpsc::Receiver<String>, prefix: &str) -> String {
    line_within(lines, prefix, Duration::from_secs(2))
}

/// The program: `main` opens the agent, pairs the phone at 300 ms and then does what `act` says: `confirm` or `refuse`
/// the question as soon as it is shown (the code is polled every 20 ms), or nothing (`wait`, the question runs out), or
/// closes the agent (`close`).
fn program(act: &str) -> String {
    let header = r#"import "bluetooth"
import "kachel/shell"
import "std/option"
import "std/time"

fn outcome(r: Result[(), string]): string
  match r
    Ok(_) => "ok"
    Err(text) => "err {text}"
  end
end

fn show()
  match bluetooth.pairing()
    Some(p) => print("pairing {p.name} code [{p.code}] asks {p.asks}")
    None => print("pairing none")
  end
  match bluetooth.problem()
    Some(p) => print("problem {p.text}")
    None => print("problem none")
  end
end

fn pair()
  bluetooth.pair("/org/bluez/hci0/dev_CC", fn(r) print("pair Phone {outcome(r)}") end)
end

-- The name of the device that pairs. It is read from the bus, so it is watched, as a page of the bar would show it.
fn shown_name(): string
  match bluetooth.pairing()
    Some(p) => p.name
    None => ""
  end
end

fn asked(): bool
  match bluetooth.pairing()
    Some(p) => p.asks and p.code != "" and p.name != ""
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

fn close()
  bluetooth.close_agent()
  print("closed")
end
"#;
    let main = match act {
        "confirm" | "refuse" => {
            r#"
pub fn main()
  bluetooth.start()
  bluetooth.open_agent()
  shell.on_change(fn() shown_name() end, fn(_) () end)
  time.after(ms(300), fn() pair() end)
  time.after(ms(300), fn() ask_loop(500) end)
end
"#
        }
        "wait" => {
            r#"
pub fn main()
  bluetooth.start()
  bluetooth.open_agent()
  shell.on_change(fn() shown_name() end, fn(_) () end)
  time.after(ms(300), fn() pair() end)
  time.after(ms(35000), fn() show() end)
end
"#
        }
        "close" => {
            r#"
pub fn main()
  bluetooth.start()
  bluetooth.open_agent()
  shell.on_change(fn() shown_name() end, fn(_) () end)
  time.after(ms(300), fn() close() end)
end
"#
        }
        other => panic!("no program `{other}`"),
    };
    let action = match act {
        "confirm" => "bluetooth.confirm()\n    time.after(ms(300), fn() show() end)",
        "refuse" => "bluetooth.refuse()\n    time.after(ms(300), fn() show() end)",
        _ => "print(\"no action\")",
    };
    format!("{}{main}", header.replace("ACTION", action))
}

/// Confirmed: the code has six digits with a leading zero, the agent answers Ok, the device is trusted and connected once.
#[test]
fn a_confirmed_code_pairs_trusts_and_connects_the_device() {
    let (bus, shared, _client, dir) = setup("confirmed", &program("confirm"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line(&lines, &format!("pairing Phone code [{CODE}] asks true"));
    line(&lines, "pair Phone ok");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.registrations.len(), 1, "the agent is registered once");
    assert_eq!(bluez.answers, vec!["Ok".to_string()], "the agent answered Ok once");
    assert_eq!(bluez.trusted, vec![(PHONE.to_string(), true)], "Trusted was set to true");
    assert_eq!(bluez.connects, vec![PHONE.to_string()], "Connect was called once");
    assert!(bluez.cancels.is_empty(), "nothing was cancelled");
}

/// Refused: BlueZ gets `org.bluez.Error.Rejected`, the device is neither trusted nor connected, and the refusal is no
/// problem text.
#[test]
fn a_refused_code_is_rejected_and_neither_trusted_nor_connected() {
    let (bus, shared, _client, dir) = setup("refused", &program("refuse"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line(&lines, &format!("pairing Phone code [{CODE}] asks true"));
    line(&lines, "pair Phone err the device refused the pairing");
    assert_eq!(line(&lines, "problem "), "problem none", "a refusal by the user is no problem text");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.answers, vec!["org.bluez.Error.Rejected".to_string()], "BlueZ got Rejected");
    assert!(bluez.trusted.is_empty(), "no Trusted was set");
    assert!(bluez.connects.is_empty(), "no Connect was called");
}

/// Unanswered: after 30 s BlueZ gets `org.bluez.Error.Rejected`, the pairing is cancelled once, and the problem is that
/// nobody confirmed the code.
#[test]
fn an_unanswered_code_is_rejected_after_30_seconds_and_cancelled_once() {
    let (bus, shared, _client, dir) = setup("unanswered", &program("wait"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    let problem = line_within(&lines, "problem ", Duration::from_secs(40));
    assert_eq!(problem, "problem nobody confirmed the code", "the problem is that nobody confirmed the code");
    let bluez = shared.lock().expect("the state is free");
    assert_eq!(bluez.answers, vec!["org.bluez.Error.Rejected".to_string()], "BlueZ got Rejected");
    assert_eq!(bluez.cancels, vec![PHONE.to_string()], "CancelPairing was sent once");
    assert!(bluez.trusted.is_empty() && bluez.connects.is_empty(), "the device is neither trusted nor connected");
}

/// After `close_agent`, BlueZ has the agent unregistered, and a question that BlueZ still sends to the old unique name is
/// answered with `org.bluez.Error.Rejected`.
#[test]
fn after_close_the_agent_is_unregistered_and_an_old_question_is_rejected() {
    let (bus, shared, client, dir) = setup("closed", &program("close"));
    let (_program, lines) = run_streaming_on(&dir, &bus.address, &bus.address, &["--headless"]);
    wait_until(|| shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
    line(&lines, "closed");
    wait_until(|| !shared.lock().expect("the state is free").unregistrations.is_empty(), "UnregisterAgent arrives");
    let old = {
        let bluez = shared.lock().expect("the state is free");
        assert!(
            bluez.unregistrations.iter().all(|u| bluez.registrations.contains(u)),
            "UnregisterAgent came from a registering connection"
        );
        bluez.unregistrations[0].clone()
    };
    let agent_path = "/org/kachel/bluetooth/agent";
    let asked = zbus::block_on(client.call_method(
        Some(old.as_str()),
        agent_path,
        Some(AGENT_IFACE),
        "RequestConfirmation",
        &(ObjectPath::try_from(PHONE).expect("a path"), PASSKEY),
    ));
    let answer = asked.map(|_| ()).map_err(error_name);
    assert_eq!(answer, Err("org.bluez.Error.Rejected".to_string()), "a closed agent refuses the question");
}
