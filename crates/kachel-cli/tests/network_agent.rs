//! The secret agent of `kachel/network` (#324, run b) on the private bus (ADR 0102, point 7). A stand-in NetworkManager owns
//! `org.freedesktop.NetworkManager` on the private bus. It serves the agent manager, one saved connection (`GetSettings`,
//! `Update`) and one active connection (its `State`), and it calls the agent of the program under the unique name that
//! registered it, as NetworkManager does. The test drives the stand-in through `org.kachel.Test` and records what the agent
//! answers and what the program sends. The program runs as a bar on a fake clock (`Live`), so the dialog of the test is a
//! `TextField` with `secret = true`.
//!
//! Passwords are made up: `made-up-secret-7Q` and `made-up-old-1`.

mod common;

use std::collections::HashMap;
use std::future::poll_fn;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::bus::PrivateBus;
use common::live::Live;
use serde_json::json;
use zbus::export::futures_core::Stream;
use zbus::{
    Array, Connection, MessageStream, ObjectPath, OwnedObjectPath, OwnedVariant as OwnedValue, Signature,
    Variant as Value,
};

const NM: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const NM_IF: &str = "org.freedesktop.NetworkManager";
const AGENT_MANAGER_IF: &str = "org.freedesktop.NetworkManager.AgentManager";
const AGENT: &str = "/org/freedesktop/NetworkManager/SecretAgent";
const AGENT_IF: &str = "org.freedesktop.NetworkManager.SecretAgent";
const SETTINGS: &str = "/org/freedesktop/NetworkManager/Settings";
const SETTINGS_IF: &str = "org.freedesktop.NetworkManager.Settings";
const SET6: &str = "/org/freedesktop/NetworkManager/Settings/6";
/// The cable: a device that is active with `Home` (`SET6`) on the active connection `AC6`.
const DEV: &str = "/org/freedesktop/NetworkManager/Devices/2";
const DEVICE_IF: &str = "org.freedesktop.NetworkManager.Device";
const CHECKPOINT: &str = "/org/freedesktop/NetworkManager/Checkpoint/1";
const AC6: &str = "/org/freedesktop/NetworkManager/ActiveConnection/6";
const ACTIVE_IF: &str = "org.freedesktop.NetworkManager.Connection.Active";
const SETTINGS_CONN_IF: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const PROPS_IF: &str = "org.freedesktop.DBus.Properties";
const WIFI_SECURITY: &str = "802-11-wireless-security";
const TEST: &str = "/org/kachel/Test";
const TEST_IF: &str = "org.kachel.Test";
const SECRET: &str = "made-up-secret-7Q";
const OLD_SECRET: &str = "made-up-old-1";
/// Made-up secrets of the calls of item 7: the WireGuard keys are valid base64 keys with their mark in them.
const WG_KEY: &str = "MADEUPWGPRIVATE7QAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const WG_PSK: &str = "MADEUPWGPRESHARED7QAAAAAAAAAAAAAAAAAAAAAAAA=";
const WG_PUBLIC: &str = "MADEUPWGPUBLIC7QAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const HIDDEN_PASS: &str = "made-up-hidden-7Q";
const ENT_PASS: &str = "made-up-enterprise-7Q";
const SECRETS: [&str; 6] = [SECRET, OLD_SECRET, WG_KEY, WG_PSK, HIDDEN_PASS, ENT_PASS];
const WIFI: &str = "/org/freedesktop/NetworkManager/Devices/3";
const WIRELESS_IF: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const AP: &str = "/org/freedesktop/NetworkManager/AccessPoints/1";
const AP_IF: &str = "org.freedesktop.NetworkManager.AccessPoint";
const NEW_CONN: &str = "/org/freedesktop/NetworkManager/Settings/9";
const NEW_AC: &str = "/org/freedesktop/NetworkManager/ActiveConnection/9";

/// What the stand-in has seen: its registrations and its agent, the answers of the agent, and the `Update`s of the program.
#[derive(Default)]
struct Nm {
    /// The unique name that sent each `RegisterWithCapabilities`, in order (a refused one too).
    registrations: Vec<String>,
    /// The unique name that sent each `Unregister`, in order.
    unregistrations: Vec<String>,
    /// How many of the next registrations are refused with `AlreadyRegistered`.
    refuse_next: usize,
    /// The unique name of the accepted agent, while it is registered.
    agent: Option<String>,
    /// Each answer of the agent to a `GetSecrets`, in order: `ok <values>` or `err <error name>`.
    answers: Vec<String>,
    /// Each `Update` of the program, in order: the settings path, the state of the active connection and the argument.
    updates: Vec<String>,
    /// Set by a test: each `Update` is refused.
    fail_update: bool,
    /// The unique name of the stand-in: the test calls `org.kachel.Test` on it, as the name `NM` may be released.
    own: String,
    /// The `State` of the active connection, and whether the active connection is listed.
    state: u32,
    listed: bool,
    /// The number of `GetSettings` of the saved connection.
    get_settings: usize,
    /// The change calls of the program, in order: a checkpoint, an `Update`, a `Reapply`, an activation, and the ends of a
    /// checkpoint (`Calls` of the test interface returns them).
    calls: Vec<String>,
    /// Set by a test: the permission of a checkpoint is `auth` (not `yes`).
    auth: bool,
    /// Set by a test: each `Update` is kept unanswered, until `ReleaseUpdate` answers the kept ones.
    hold_update: bool,
    /// Set by a test before the start: `Connections` of the settings lists the saved connection (#333).
    saved_listed: bool,
    held: Vec<zbus::Message>,
    /// The members of NetworkManager's calls that are held (`HoldMember`), the calls held with their member, and the text
    /// of each held call as the stand-in received it (the secrets included: a test checks the control with it).
    hold_members: Vec<String>,
    held_calls: Vec<(String, zbus::Message)>,
    received: Vec<String>,
    /// Set by a test before the start: a Wi-Fi device with one access point, `Office` (for the joins).
    wifi: bool,
}

type Shared = Arc<Mutex<Nm>>;

/// The saved Wi-Fi connection `id`: its SSID, its key management and the flag of its psk; an existing psk is kept in it when
/// `old` is not empty (as NetworkManager sends it).
fn wifi_connection(id: &str, psk_flags: u32, old: &str) -> HashMap<String, HashMap<String, Value<'static>>> {
    let connection = HashMap::from([
        ("id".to_string(), Value::from(id.to_string())),
        ("type".to_string(), Value::from("802-11-wireless".to_string())),
    ]);
    let wireless = HashMap::from([("ssid".to_string(), Value::from(id.as_bytes().to_vec()))]);
    let mut security = HashMap::from([
        ("key-mgmt".to_string(), Value::from("wpa-psk".to_string())),
        ("psk-flags".to_string(), Value::from(psk_flags)),
    ]);
    if !old.is_empty() {
        security.insert("psk".to_string(), Value::from(old.to_string()));
    }
    HashMap::from([
        ("connection".to_string(), connection),
        ("802-11-wireless".to_string(), wireless),
        (WIFI_SECURITY.to_string(), security),
    ])
}

/// The stand-in's settings of the saved connection (`GetSettings`): no secret, and the flag of its psk is 0.
fn saved_settings() -> HashMap<String, HashMap<String, Value<'static>>> {
    wifi_connection("Home", 0, "")
}

/// Starts the stand-in on the private bus (`address`): it owns its name, and serves until the test ends.
fn serve_nm(address: String, shared: Shared) {
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection = zbus::connection::Builder::address(address.as_str()).build().await.expect("NM connects");
            connection.request_name(NM).await.expect("NM owns its name");
            shared.lock().expect("the state is free").own =
                connection.unique_name().map(|n| n.to_string()).unwrap_or_default();
            ready.send(()).expect("the test waits for NM");
            let mut stream = MessageStream::from(&connection);
            while let Some(Ok(message)) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                handle(&connection, &shared, message).await;
            }
        });
    });
    started.recv_timeout(Duration::from_secs(5)).expect("NM is ready within 5 s");
}

/// The value of a property of the stand-in, or `None` when it has none.
fn property(nm: &Nm, path: &str, interface: &str, name: &str) -> Option<Value<'static>> {
    match (path, interface, name) {
        (SETTINGS, SETTINGS_IF, "Connections") if nm.saved_listed => {
            Some(Value::Array(Array::from(vec![ObjectPath::try_from(SET6).expect("a path").into_owned()])))
        }
        (ROOT, NM_IF, "Devices") => {
            let mut devices = vec![ObjectPath::try_from(DEV).expect("a path").into_owned()];
            if nm.wifi {
                devices.push(ObjectPath::try_from(WIFI).expect("a path").into_owned());
            }
            Some(Value::Array(Array::from(devices)))
        }
        (DEV, DEVICE_IF, "DeviceType") => Some(Value::I32(1)),
        (DEV, DEVICE_IF, "Interface") => Some(Value::from("eth0".to_string())),
        (DEV, DEVICE_IF, "State") => Some(Value::U32(100)),
        (DEV, DEVICE_IF, "ActiveConnection") => {
            Some(Value::ObjectPath(ObjectPath::try_from(AC6).expect("a path").into_owned()))
        }
        (ROOT, NM_IF, "ActiveConnections") => {
            if nm.listed {
                Some(Value::Array(Array::from(vec![ObjectPath::try_from(AC6).expect("a path").into_owned()])))
            } else {
                Some(Value::Array(Array::new(&Signature::try_from("o").expect("a signature"))))
            }
        }
        (ROOT, NM_IF, "WirelessEnabled") if nm.wifi => Some(Value::Bool(true)),
        (WIFI, DEVICE_IF, "DeviceType") => Some(Value::U32(2)),
        (WIFI, DEVICE_IF, "State") => Some(Value::U32(30)),
        (WIFI, DEVICE_IF, "ActiveConnection") => {
            Some(Value::ObjectPath(ObjectPath::try_from("/").expect("a path").into_owned()))
        }
        (WIFI, WIRELESS_IF, "AccessPoints") => {
            Some(Value::Array(Array::from(vec![ObjectPath::try_from(AP).expect("a path").into_owned()])))
        }
        (WIFI, WIRELESS_IF, "ActiveAccessPoint") => {
            Some(Value::ObjectPath(ObjectPath::try_from("/").expect("a path").into_owned()))
        }
        (AP, AP_IF, "Ssid") => Some(Value::Array(Array::from(b"Office".to_vec()))),
        (AP, AP_IF, "Strength") => Some(Value::U32(70)),
        (AP, AP_IF, "Flags") => Some(Value::U32(1)),
        (AP, AP_IF, "WpaFlags") => Some(Value::U32(0)),
        (AP, AP_IF, "RsnFlags") => Some(Value::U32(0x200)),
        (AC6, ACTIVE_IF, "Connection") => {
            Some(Value::ObjectPath(ObjectPath::try_from(SET6).expect("a path").into_owned()))
        }
        (AC6, ACTIVE_IF, "State") => Some(Value::U32(nm.state)),
        _ => None,
    }
}

/// Answers one method call: the agent manager, the properties, the saved connection, the test's own methods.
async fn handle(connection: &Connection, shared: &Shared, message: zbus::Message) {
    let header = message.header();
    let interface = header.interface().map(|i| i.to_string()).unwrap_or_default();
    let member = header.member().map(|m| m.to_string()).unwrap_or_default();
    let path = header.path().map(|p| p.to_string()).unwrap_or_default();
    let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
    let held = {
        let nm = shared.lock().expect("the state is free");
        nm.hold_members.contains(&member) && matches!(interface.as_str(), NM_IF | SETTINGS_IF | SETTINGS_CONN_IF)
    };
    if held {
        let text = body_text(&member, &message);
        let mut nm = shared.lock().expect("the state is free");
        nm.received.push(text);
        nm.held_calls.push((member, message.clone()));
        return;
    }
    match (interface.as_str(), member.as_str()) {
        (AGENT_MANAGER_IF, "RegisterWithCapabilities") => {
            let refused = {
                let mut nm = shared.lock().expect("the state is free");
                nm.registrations.push(sender.clone());
                if nm.refuse_next > 0 {
                    nm.refuse_next -= 1;
                    true
                } else {
                    nm.agent = Some(sender);
                    false
                }
            };
            if refused {
                connection
                    .reply_error(
                        &header,
                        "org.freedesktop.NetworkManager.AgentManager.AlreadyRegistered",
                        &"already registered",
                    )
                    .await
                    .expect("the error is sent");
            } else {
                connection.reply(&header, &()).await.expect("the registration is answered");
            }
        }
        (AGENT_MANAGER_IF, "Unregister") => {
            {
                let mut nm = shared.lock().expect("the state is free");
                nm.unregistrations.push(sender);
                nm.agent = None;
            }
            connection.reply(&header, &()).await.expect("Unregister is answered");
        }
        (PROPS_IF, "Get") => {
            let (iface, name): (String, String) = message.body().deserialize().expect("Get takes (s, s)");
            let value = property(&shared.lock().expect("the state is free"), &path, &iface, &name);
            match value {
                Some(value) => connection.reply(&header, &value).await.expect("Get is answered"),
                None => connection
                    .reply_error(&header, "org.freedesktop.DBus.Error.UnknownProperty", &"no such property")
                    .await
                    .expect("the error is sent"),
            };
        }
        (SETTINGS_CONN_IF, "GetSettings") => {
            {
                let mut nm = shared.lock().expect("the state is free");
                nm.get_settings += 1;
            }
            connection.reply(&header, &(saved_settings(),)).await.expect("GetSettings is answered");
        }
        (SETTINGS_CONN_IF, "Update") => {
            let body: HashMap<String, HashMap<String, OwnedValue>> =
                message.body().deserialize().expect("Update takes a{sa{sv}}");
            let (refused, hold) = {
                let mut nm = shared.lock().expect("the state is free");
                let state = nm.state;
                nm.updates.push(format!("{path} state={state} {body:?}"));
                nm.calls.push("Update".to_string());
                if nm.hold_update {
                    nm.held.push(message.clone());
                }
                (nm.fail_update, nm.hold_update)
            };
            if hold {
                return;
            }
            if refused {
                connection
                    .reply_error(
                        &header,
                        "org.freedesktop.NetworkManager.Settings.InvalidProperty",
                        &"refused by the test",
                    )
                    .await
                    .expect("the error is sent");
            } else {
                connection.reply(&header, &()).await.expect("Update is answered");
            }
        }
        (TEST_IF, "Ask") => {
            // NetworkManager asks its agent for the secrets of `id` (`setting`), and the answer is recorded by `ask_agent`.
            let (object, id, setting, old, flags): (OwnedObjectPath, String, String, String, u32) =
                message.body().deserialize().expect("Ask takes (o, s, s, s, u)");
            let object = object.to_string();
            connection.reply(&header, &()).await.expect("Ask is answered");
            let (connection, shared) = (connection.clone(), shared.clone());
            thread::spawn(move || ask_agent(&connection, &shared, &object, &id, &setting, &old, flags));
        }
        (TEST_IF, "Cancel") => {
            let (object, setting): (OwnedObjectPath, String) =
                message.body().deserialize().expect("Cancel takes (o, s)");
            let object = object.to_string();
            connection.reply(&header, &()).await.expect("Cancel is answered");
            let agent = shared.lock().expect("the state is free").agent.clone();
            if let Some(agent) = agent {
                let (connection, object) = (connection.clone(), object.clone());
                thread::spawn(move || {
                    let _ = zbus::block_on(connection.call_method(
                        Some(agent.as_str()),
                        AGENT,
                        Some(AGENT_IF),
                        "CancelGetSecrets",
                        &(ObjectPath::try_from(object.as_str()).expect("a path"), setting.as_str()),
                    ));
                });
            }
        }
        (TEST_IF, "SetState") => {
            let state: u32 = message.body().deserialize().expect("SetState takes u");
            shared.lock().expect("the state is free").state = state;
            connection.reply(&header, &()).await.expect("SetState is answered");
            let changed = HashMap::from([("State".to_string(), Value::U32(state))]);
            let body = (ACTIVE_IF.to_string(), changed, Vec::<String>::new());
            connection
                .emit_signal(None::<&str>, AC6, PROPS_IF, "PropertiesChanged", &body)
                .await
                .expect("the signal is sent");
        }
        (TEST_IF, "SetListed") => {
            let listed: bool = message.body().deserialize().expect("SetListed takes b");
            shared.lock().expect("the state is free").listed = listed;
            connection.reply(&header, &()).await.expect("SetListed is answered");
            let changed = HashMap::from([(
                "ActiveConnections".to_string(),
                property(&shared.lock().expect("the state is free"), ROOT, NM_IF, "ActiveConnections").expect("listed"),
            )]);
            let body = (NM_IF.to_string(), changed, Vec::<String>::new());
            connection
                .emit_signal(None::<&str>, ROOT, PROPS_IF, "PropertiesChanged", &body)
                .await
                .expect("the signal is sent");
        }
        (TEST_IF, "Leave") => {
            // NetworkManager leaves the bus: its name is released, and the program sees it gone.
            connection.release_name(NM).await.expect("NM releases its name");
            connection.reply(&header, &()).await.expect("Leave is answered");
        }
        (TEST_IF, "Restart") => {
            // A restart so quick that the program may never see NetworkManager gone.
            connection.release_name(NM).await.expect("NM releases its name");
            connection.request_name(NM).await.expect("NM owns its name again");
            shared.lock().expect("the state is free").agent = None;
            connection.reply(&header, &()).await.expect("Restart is answered");
        }
        (TEST_IF, "Return") => {
            connection.request_name(NM).await.expect("NM owns its name again");
            connection.reply(&header, &()).await.expect("Return is answered");
        }
        (TEST_IF, "SetFailUpdate") => {
            let fail: bool = message.body().deserialize().expect("SetFailUpdate takes b");
            shared.lock().expect("the state is free").fail_update = fail;
            connection.reply(&header, &()).await.expect("SetFailUpdate is answered");
        }
        (TEST_IF, "HoldUpdate") => {
            let hold: bool = message.body().deserialize().expect("HoldUpdate takes b");
            shared.lock().expect("the state is free").hold_update = hold;
            connection.reply(&header, &()).await.expect("HoldUpdate is answered");
        }
        (TEST_IF, "ReleaseUpdate") => {
            let held = std::mem::take(&mut shared.lock().expect("the state is free").held);
            for message in &held {
                connection.reply(&message.header(), &()).await.expect("the held Update is answered");
            }
            connection.reply(&header, &()).await.expect("ReleaseUpdate is answered");
        }
        (TEST_IF, "HoldMember") => {
            let member: String = message.body().deserialize().expect("HoldMember takes s");
            {
                let mut nm = shared.lock().expect("the state is free");
                if member.is_empty() {
                    nm.hold_members.clear();
                } else {
                    nm.hold_members.push(member);
                }
            }
            connection.reply(&header, &()).await.expect("HoldMember is answered");
        }
        (TEST_IF, "HeldCount") => {
            let count = shared.lock().expect("the state is free").held_calls.len() as u32;
            connection.reply(&header, &count).await.expect("HeldCount is answered");
        }
        (TEST_IF, "Received") => {
            let received = shared.lock().expect("the state is free").received.clone();
            connection.reply(&header, &received).await.expect("Received is answered");
        }
        (TEST_IF, "ReleaseHeld") => {
            let ok: bool = message.body().deserialize().expect("ReleaseHeld takes b");
            let calls = std::mem::take(&mut shared.lock().expect("the state is free").held_calls);
            for (member, call) in &calls {
                let call_header = call.header();
                match (member.as_str(), ok) {
                    ("AddConnection", true) => connection
                        .reply(&call_header, &(ObjectPath::try_from(NEW_CONN).expect("a path").into_owned(),))
                        .await
                        .expect("the held call is answered"),
                    ("AddAndActivateConnection", true) => connection
                        .reply(
                            &call_header,
                            &(
                                ObjectPath::try_from(NEW_CONN).expect("a path").into_owned(),
                                ObjectPath::try_from(NEW_AC).expect("a path").into_owned(),
                            ),
                        )
                        .await
                        .expect("the held call is answered"),
                    ("GetSecrets", true) => connection
                        .reply(&call_header, &(HashMap::<String, HashMap<String, OwnedValue>>::new(),))
                        .await
                        .expect("the held call is answered"),
                    _ => connection
                        .reply_error(
                            &call_header,
                            "org.freedesktop.NetworkManager.Settings.InvalidProperty",
                            &"refused by the test",
                        )
                        .await
                        .expect("the held call is answered"),
                }
            }
            connection.reply(&header, &()).await.expect("ReleaseHeld is answered");
        }
        (NM_IF, "GetPermissions") => {
            let auth = shared.lock().expect("the state is free").auth;
            let permissions = HashMap::from([
                ("org.freedesktop.NetworkManager.settings.modify.system".to_string(), "yes".to_string()),
                (
                    "org.freedesktop.NetworkManager.checkpoint-rollback".to_string(),
                    if auth { "auth" } else { "yes" }.to_string(),
                ),
            ]);
            connection.reply(&header, &permissions).await.expect("GetPermissions is answered");
        }
        (NM_IF, "CheckpointCreate") => {
            let (devices, timeout, flags): (Vec<OwnedObjectPath>, u32, u32) =
                message.body().deserialize().expect("CheckpointCreate takes (ao, u, u)");
            let devices: Vec<String> = devices.iter().map(|d| d.to_string()).collect();
            shared
                .lock()
                .expect("the state is free")
                .calls
                .push(format!("CheckpointCreate {devices:?} {timeout} {flags}"));
            connection
                .reply(&header, &(ObjectPath::try_from(CHECKPOINT).expect("a path"),))
                .await
                .expect("CheckpointCreate is answered");
        }
        (NM_IF, "CheckpointDestroy") => {
            shared.lock().expect("the state is free").calls.push("CheckpointDestroy".to_string());
            connection.reply(&header, &()).await.expect("CheckpointDestroy is answered");
        }
        (NM_IF, "CheckpointRollback") => {
            shared.lock().expect("the state is free").calls.push("CheckpointRollback".to_string());
            connection.reply(&header, &HashMap::<String, u32>::new()).await.expect("CheckpointRollback is answered");
        }
        (NM_IF, "ActivateConnection") => {
            shared.lock().expect("the state is free").calls.push("ActivateConnection".to_string());
            connection
                .reply(&header, &(ObjectPath::try_from(AC6).expect("a path"),))
                .await
                .expect("ActivateConnection is answered");
        }
        (DEVICE_IF, "Reapply") => {
            shared.lock().expect("the state is free").calls.push("Reapply".to_string());
            connection.reply(&header, &()).await.expect("Reapply is answered");
        }
        (TEST_IF, "Calls") => {
            let calls = shared.lock().expect("the state is free").calls.clone();
            connection.reply(&header, &calls).await.expect("Calls is answered");
        }
        (TEST_IF, "SetAuth") => {
            let auth: bool = message.body().deserialize().expect("SetAuth takes b");
            shared.lock().expect("the state is free").auth = auth;
            connection.reply(&header, &()).await.expect("SetAuth is answered");
        }
        (TEST_IF, "RefuseNext") => {
            let count: u32 = message.body().deserialize().expect("RefuseNext takes u");
            shared.lock().expect("the state is free").refuse_next = count as usize;
            connection.reply(&header, &()).await.expect("RefuseNext is answered");
        }
        _ => connection
            .reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &"not served by the stand-in")
            .await
            .expect("the error is sent"),
    }
}

/// The text of a held call as the stand-in received it: its member and its arguments (the secrets included).
fn body_text(member: &str, message: &zbus::Message) -> String {
    let text = match member {
        "AddConnection" => message
            .body()
            .deserialize::<(HashMap<String, HashMap<String, OwnedValue>>,)>()
            .map(|b| format!("{:?}", b.0))
            .map_err(|e| e.to_string()),
        "AddAndActivateConnection" => message
            .body()
            .deserialize::<(HashMap<String, HashMap<String, OwnedValue>>, OwnedObjectPath, OwnedObjectPath)>()
            .map(|b| format!("{:?}", b.0))
            .map_err(|e| e.to_string()),
        _ => message.body().deserialize::<(String,)>().map(|b| b.0).map_err(|e| e.to_string()),
    };
    format!("{member} {}", text.unwrap_or_else(|e| format!("unreadable {e}")))
}

/// NetworkManager's `GetSecrets` to the agent of `sender`: the answer is recorded, and the agent is not called from the loop
/// of the stand-in (the answer comes when the program answers, or later).
fn ask_agent(connection: &Connection, shared: &Shared, object: &str, id: &str, setting: &str, old: &str, flags: u32) {
    let agent = shared.lock().expect("the state is free").agent.clone();
    let Some(agent) = agent else {
        shared.lock().expect("the state is free").answers.push("err no agent".to_string());
        return;
    };
    let args = (
        wifi_connection(id, 0, old),
        ObjectPath::try_from(object).expect("a path").into_owned(),
        setting.to_string(),
        Vec::<String>::new(),
        flags,
    );
    let reply =
        zbus::block_on(connection.call_method(Some(agent.as_str()), AGENT, Some(AGENT_IF), "GetSecrets", &args));
    let answer = match reply {
        Ok(message) => match message.body().deserialize::<(HashMap<String, HashMap<String, OwnedValue>>,)>() {
            Ok(values) => format!("ok {:?}", values.0),
            Err(e) => format!("ok unreadable {e}"),
        },
        Err(e) => format!("err {e}"),
    };
    shared.lock().expect("the state is free").answers.push(answer);
}

/// The values of a stranger's answer as text, for the tests.
fn describe(message: &zbus::Message) -> String {
    match message.body().deserialize::<(HashMap<String, HashMap<String, OwnedValue>>,)>() {
        Ok(values) => format!("{:?}", values.0),
        Err(e) => format!("unreadable {e}"),
    }
}

/// The program's agent under `name` as a caller that is not NetworkManager: a stranger's `GetSecrets`, for the test.
fn stranger_call(client: &Connection, agent: &str, object: &str, setting: &str) -> String {
    let args = (
        wifi_connection("Home", 0, ""),
        ObjectPath::try_from(object).expect("a path").into_owned(),
        setting.to_string(),
        Vec::<String>::new(),
        1u32,
    );
    match zbus::block_on(client.call_method(Some(agent), AGENT, Some(AGENT_IF), "GetSecrets", &args)) {
        Ok(message) => format!("ok {}", describe(&message)),
        Err(e) => format!("err {e}"),
    }
}

/// A test client of the private bus, connected to `address`.
fn client(address: &str) -> Connection {
    zbus::block_on(async { zbus::connection::Builder::address(address).build().await.expect("the test connects") })
}

/// Calls a method of the stand-in's test interface (`org.kachel.Test`) on its unique name, and waits for its answer.
fn test_call<B: serde::Serialize + zbus::zvariant::DynamicType>(s: &Setup, member: &str, body: &B) {
    let dest = s.shared.lock().expect("the state is free").own.clone();
    zbus::block_on(s.test.call_method(Some(dest.as_str()), TEST, Some(TEST_IF), member, body))
        .expect("the stand-in answers");
}

/// The private bus with the stand-in on it, and a test client of the bus.
struct Setup {
    bus: PrivateBus,
    shared: Shared,
    test: Connection,
    dir: PathBuf,
}

fn setup(name: &str, refuse_next: usize) -> Setup {
    let bus = PrivateBus::start();
    let shared: Shared = Arc::new(Mutex::new(Nm { refuse_next, ..Nm::default() }));
    serve_nm(bus.address.clone(), shared.clone());
    let test = client(&bus.address);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("network_agent_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the directory is made");
    Setup { bus, shared, test, dir }
}

/// The program's shell: a bar with a secret dialog (`TextField`), and the handler of questions that `show` is.
fn program(show: &str, main: &str) -> String {
    format!(
        r#"import "kachel/network"
import "kachel/shell"
import "std/time"

{show}

component Bar()
  state typed: string = ""
  TextField {{ id = "secret-field", secret = true, text = typed, on_change = fn(t) typed = t end }}
end

pub fn main()
{main}
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 30px}}, Bar {{}})
end
"#
    )
}

/// Starts the program of `setup` with its directory and both buses at the private bus.
fn start(s: &Setup, program: &str) -> Live {
    Live::start_on_buses_fake_clock(&s.dir, program, &s.bus.address, &s.bus.address)
}

/// Waits until `condition` holds, for 10 s. The program reads the bus on its fake clock, so the clock goes on meanwhile.
fn until(live: &Live, condition: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "{what} did not happen within 10 s; lines {:?}; stderr {}",
            live.lines(),
            live.stderr()
        );
        live.call("clock.advance", json!({"by": 50}));
        thread::sleep(Duration::from_millis(10));
    }
}

/// Gives the program its ticks for 200 ms of the fake clock, so that it has seen what the stand-in changed. Used only where
/// a wrong program would act in that time: the check after it is a negative one.
fn settle(live: &Live) {
    for _ in 0..20 {
        live.call("clock.advance", json!({"by": 50}));
        thread::sleep(Duration::from_millis(10));
    }
}

/// Waits until the program has printed `line`.
fn printed(live: &Live, line: &str) {
    until(live, || live.lines().iter().any(|l| l == line), &format!("the program prints `{line}`"));
}

const SHOW_PRINTS: &str = r#"fn show(q: network.Question)
  print("question {q.id} {q.subject}")
end
"#;

const SHOW_SAVES: &str = r#"fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.answer(q.id, ["made-up-secret-7Q"], network.Save, fn(r) print("answer {outcome(r)}") end)
end

fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end
"#;

const MAIN_HANDLES: &str = "  network.start()\n  network.on_question(show)\n  print(\"started\")\n";

/// The registrations are answered, so the program registers once; a refused one is undone and sent again.
#[test]
fn a_refused_registration_is_undone_and_sent_again_and_the_agent_is_accepted() {
    // B0 point 1 on the private bus: NetworkManager refuses the first registration (`AlreadyRegistered`). The program sends
    // `Unregister` and registers once more; the second one is accepted.
    let s = setup("refused_once", 1);
    let live = start(&s, &program(SHOW_PRINTS, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    let nm = s.shared.lock().expect("the state is free");
    assert_eq!(nm.registrations.len(), 2, "two registrations: {:?}", nm.registrations);
    assert_eq!(nm.unregistrations.len(), 1, "one Unregister between them");
    assert_eq!(nm.registrations[0], nm.registrations[1], "the same program registers both times");
    drop(nm);
    assert!(!live.stderr().contains("W0023"), "no second answer: {}", live.stderr());
}

/// A question is answered with the secret of the dialog, in the dictionary that NetworkManager takes.
#[test]
fn a_question_is_answered_with_the_secret_of_the_dialog() {
    // Point 7 on the private bus: `{802-11-wireless-security: {psk: secret}}`, and the answer is `ok`.
    let s = setup("answer", 0);
    let live = start(&s, &program(SHOW_SAVES, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "Home", WIFI_SECURITY, "", 1u32));
    until(&live, || !s.shared.lock().expect("the state is free").answers.is_empty(), "NetworkManager has an answer");
    let answers = s.shared.lock().expect("the state is free").answers.clone();
    assert_eq!(answers.len(), 1, "one answer: {answers:?}");
    assert!(answers[0].starts_with("ok "), "the answer is ok: {answers:?}");
    assert!(answers[0].contains("\"psk\":") && answers[0].contains(SECRET), "the psk is the secret: {answers:?}");
    printed(&live, "question 1 Home");
    printed(&live, "answer ok");
}

/// A refusal of the dialog reaches NetworkManager as `UserCanceled`.
#[test]
fn a_refusal_reaches_networkmanager_as_user_canceled() {
    let show = "fn show(q: network.Question)\n  network.refuse(q.id)\nend\n";
    let s = setup("refusal", 0);
    let live = start(&s, &program(show, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "Home", WIFI_SECURITY, "", 1u32));
    until(&live, || !s.shared.lock().expect("the state is free").answers.is_empty(), "NetworkManager has an answer");
    let answers = s.shared.lock().expect("the state is free").answers.clone();
    assert_eq!(answers.len(), 1, "one answer: {answers:?}");
    assert!(answers[0].starts_with("err ") && answers[0].contains("UserCanceled"), "the answer: {answers:?}");
}

/// NetworkManager's `CancelGetSecrets` ends the open question: its call gets `AgentCanceled`, once.
#[test]
fn a_cancel_of_networkmanager_gets_agent_canceled_once() {
    let s = setup("cancel", 0);
    let live = start(&s, &program(SHOW_PRINTS, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "Home", WIFI_SECURITY, "", 1u32));
    printed(&live, "question 1 Home");
    test_call(&s, "Cancel", &(ObjectPath::try_from(SET6).expect("a path"), WIFI_SECURITY));
    until(&live, || !s.shared.lock().expect("the state is free").answers.is_empty(), "NetworkManager has an answer");
    let answers = s.shared.lock().expect("the state is free").answers.clone();
    assert_eq!(answers.len(), 1, "one answer: {answers:?}");
    assert!(answers[0].contains("AgentCanceled"), "the answer: {answers:?}");
}

/// Without a handler the program registers no agent: NetworkManager has no registration from it.
#[test]
fn no_agent_is_registered_without_a_handler() {
    let s = setup("no_handler", 0);
    let live = start(&s, &program(SHOW_PRINTS, "  network.start()\n  print(\"started\")\n"));
    printed(&live, "started");
    // No registration may come, so this is a wait for the negative: for 2 s the clock goes on and the reads of `start` are
    // answered by the stand-in; a registration that a wrong program sends shows in that time.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        live.call("clock.advance", json!({"by": 50}));
        thread::sleep(Duration::from_millis(10));
    }
    let nm = s.shared.lock().expect("the state is free");
    assert!(nm.registrations.is_empty(), "no registration: {:?}", nm.registrations);
}

/// A call of another program is refused as `PermissionDenied`, and no question is shown for it.
#[test]
fn a_stranger_is_refused_with_permission_denied() {
    let s = setup("stranger", 0);
    let live = start(&s, &program(SHOW_PRINTS, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    let agent = s.shared.lock().expect("the state is free").registrations[0].clone();
    let stranger = client(&s.bus.address);
    let answer = stranger_call(&stranger, &agent, SET6, WIFI_SECURITY);
    assert!(answer.starts_with("err ") && answer.contains("PermissionDenied"), "the answer: {answer}");
    assert!(!live.lines().iter().any(|l| l.starts_with("question")), "no question is shown: {:?}", live.lines());
}

/// The `Update` of a choice is sent only once the connection is activated (state 2), with the flag of the choice and no
/// secret, and the settings are read once.
#[test]
fn the_update_of_a_choice_is_sent_once_the_connection_is_activated() {
    let show = r#"fn show(q: network.Question)
  network.answer(q.id, ["made-up-secret-7Q"], network.AskEachTime, fn(r) print("answer {outcome(r)}") end)
end

fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end
"#;
    let s = setup("update_after_state_2", 0);
    {
        let mut nm = s.shared.lock().expect("the state is free");
        nm.listed = true;
        nm.state = 1;
    }
    let live = start(&s, &program(show, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "Home", WIFI_SECURITY, "", 1u32));
    printed(&live, "answer ok");
    test_call(&s, "SetState", &3u32);
    // The connection is activating (state 3): no `Update` may come yet. The shell is given its ticks to see the state.
    settle(&live);
    assert!(s.shared.lock().expect("the state is free").updates.is_empty(), "no Update in state 3");
    test_call(&s, "SetState", &2u32);
    until(&live, || !s.shared.lock().expect("the state is free").updates.is_empty(), "the Update is sent");
    let nm = s.shared.lock().expect("the state is free");
    assert_eq!(nm.updates.len(), 1, "exactly one Update: {:?}", nm.updates);
    let update = &nm.updates[0];
    assert!(update.contains("state=2"), "the Update comes in state 2: {update}");
    assert!(update.contains("psk-flags") && update.contains("U32(2)"), "the flag is 2: {update}");
    assert!(!update.contains(SECRET), "no secret in the Update: {update}");
    assert_eq!(nm.get_settings, 1, "the settings are read once");
}

const SHOW_AND_WATCH: &str = r#"fn show(q: network.Question)
  print("question {q.id} {q.subject}")
end

-- prints `accepted` once NetworkManager has accepted the agent, so that a test can leave it afterwards
fn watch()
  if network.answers_questions() then print("accepted") else time.after(10ms, fn() watch() end) end
end
"#;

const MAIN_WATCHES: &str =
    "  network.start()\n  network.on_question(show)\n  time.after(10ms, fn() watch() end)\n  print(\"started\")\n";

/// NetworkManager leaves the bus, and comes back: the program registers its agent again, and sends no `Unregister`.
#[test]
fn the_agent_is_registered_again_after_networkmanager_returns() {
    let s = setup("returns", 0);
    let live = start(&s, &program(SHOW_AND_WATCH, MAIN_WATCHES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    printed(&live, "accepted");
    test_call(&s, "Leave", &());
    settle(&live);
    test_call(&s, "Return", &());
    until(&live, || s.shared.lock().expect("the state is free").registrations.len() == 2, "the agent registers again");
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted again");
    let nm = s.shared.lock().expect("the state is free");
    assert!(nm.unregistrations.is_empty(), "no Unregister while NetworkManager is gone: {:?}", nm.unregistrations);
}

/// NetworkManager restarts so quickly that its leaving and its coming back fall between two ticks of the program: the list of its
/// devices shows no change then, and the agent is registered again all the same.
#[test]
fn the_agent_is_registered_again_after_a_quick_restart_of_networkmanager() {
    let s = setup("restarts", 0);
    let live = start(&s, &program(SHOW_AND_WATCH, MAIN_WATCHES));
    printed(&live, "accepted");
    for round in 2..=6 {
        let before = s.shared.lock().expect("the state is free").registrations.len();
        test_call(&s, "Restart", &());
        until(
            &live,
            || {
                let nm = s.shared.lock().expect("the state is free");
                nm.registrations.len() > before && nm.agent.is_some()
            },
            &format!("registration {round}"),
        );
        settle(&live);
    }
}

/// A reload with a question open: NetworkManager gets exactly one `UserCanceled`, the program registers again, and the next
/// question works.
#[test]
fn a_reload_with_an_open_question_answers_it_once_and_the_next_question_works() {
    let s = setup("reload_open", 0);
    let live = start(&s, &program(SHOW_PRINTS, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "A", WIFI_SECURITY, "", 1u32));
    printed(&live, "question 1 A");
    live.reload_after(&program(SHOW_SAVES, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").registrations.len() == 2, "the agent registers again");
    until(&live, || s.shared.lock().expect("the state is free").answers.len() == 1, "the open question is answered");
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "B", WIFI_SECURITY, "", 1u32));
    until(&live, || s.shared.lock().expect("the state is free").answers.len() == 2, "the next question is answered");
    let nm = s.shared.lock().expect("the state is free");
    // The runtime answers the open call itself on a reload ("the shell was reloaded before it answered"): NetworkManager gets
    // one error for it, and no second answer follows.
    assert!(nm.answers[0].starts_with("err "), "the first is an error: {:?}", nm.answers);
    assert!(nm.answers[1].starts_with("ok ") && nm.answers[1].contains(SECRET), "the second: {:?}", nm.answers);
    assert_eq!(nm.unregistrations.len(), 1, "the old agent is unregistered once");
    drop(nm);
    assert!(!live.stderr().contains("W0023"), "no second answer: {}", live.stderr());
}

/// A second `start` while a question is open (not a reload): the open call is answered once with `UserCanceled`, and the
/// program does not answer it a second time.
#[test]
fn a_second_start_ends_the_open_question_once() {
    let show = r#"fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  time.after(500ms, fn() restart() end)
end

fn restart()
  network.start()
  print("restarted")
end
"#;
    let s = setup("second_start", 0);
    let live = start(&s, &program(show, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "Home", WIFI_SECURITY, "", 1u32));
    printed(&live, "question 1 Home");
    printed(&live, "restarted");
    until(&live, || !s.shared.lock().expect("the state is free").answers.is_empty(), "NetworkManager has an answer");
    settle(&live);
    let answers = s.shared.lock().expect("the state is free").answers.clone();
    assert_eq!(answers.len(), 1, "one answer: {answers:?}");
    assert!(answers[0].starts_with("err ") && answers[0].contains("UserCanceled"), "the answer: {answers:?}");
    assert!(!live.stderr().contains("W0023"), "no second answer: {}", live.stderr());
}

/// A reload that removes `on_question` leaves no agent registered.
#[test]
fn a_reload_without_a_handler_leaves_no_agent() {
    let s = setup("reload_none", 0);
    let live = start(&s, &program(SHOW_PRINTS, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    live.reload_after(&program(SHOW_PRINTS, "  network.start()\n  print(\"started\")\n"));
    until(
        &live,
        || s.shared.lock().expect("the state is free").unregistrations.len() == 1,
        "the agent is unregistered",
    );
    let nm = s.shared.lock().expect("the state is free");
    assert!(nm.agent.is_none(), "no agent is registered");
    assert_eq!(nm.registrations.len(), 1, "no registration after the reload");
}

/// A choice noted before a reload is still done after it: one `Update` once the connection is activated.
#[test]
fn a_note_is_still_done_after_a_reload() {
    let show = r#"fn show(q: network.Question)
  network.answer(q.id, ["made-up-secret-7Q"], network.AskEachTime, fn(r) print("answer {outcome(r)}") end)
end

fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end
"#;
    let s = setup("reload_note", 0);
    {
        let mut nm = s.shared.lock().expect("the state is free");
        nm.listed = true;
        nm.state = 1;
    }
    let show = format!("{show}\n-- prints `accepted` once NetworkManager has accepted the agent\nfn watch()\n  if network.answers_questions() then print(\"accepted\") else time.after(10ms, fn() watch() end) end\nend\n");
    let main =
        "  network.start()\n  network.on_question(show)\n  time.after(10ms, fn() watch() end)\n  print(\"started\")\n";
    let live = start(&s, &program(&show, main));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "Home", WIFI_SECURITY, "", 1u32));
    printed(&live, "answer ok");
    live.reload_after(&program(&show, main));
    // The state is set again until the Update is sent: the reloaded program may watch the state only after the reload.
    until(
        &live,
        || {
            test_call(&s, "SetState", &2u32);
            !s.shared.lock().expect("the state is free").updates.is_empty()
        },
        "the Update is sent after the reload",
    );
    let nm = s.shared.lock().expect("the state is free");
    assert_eq!(nm.updates.len(), 1, "exactly one Update: {:?}", nm.updates);
    assert!(nm.updates[0].contains("state=2"), "the Update comes in state 2: {:?}", nm.updates);
}

/// No secret leaks: neither the secret of the dialog nor the psk that NetworkManager sent (an existing secret) is in the
/// output, the errors, or the inspector's tree, while the question is open, after the answer and after a refused `Update`.
#[test]
fn no_secret_is_in_the_output_the_errors_or_the_inspector() {
    let show = r#"fn show(q: network.Question)
  print("question {q.id} {q.subject}")
  network.answer(q.id, ["made-up-secret-7Q"], network.AskEachTime, fn(r) print("answer {outcome(r)}") end)
end

fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end
"#;
    let s = setup("leaks", 0);
    {
        let mut nm = s.shared.lock().expect("the state is free");
        nm.listed = true;
        nm.state = 1;
        nm.fail_update = true;
    }
    let live = start(&s, &program(show, MAIN_HANDLES));
    until(&live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is accepted");
    // The question is open: NetworkManager sends its existing psk in the connection argument.
    test_call(&s, "Ask", &(ObjectPath::try_from(SET6).expect("a path"), "Home", WIFI_SECURITY, OLD_SECRET, 1u32));
    printed(&live, "question 1 Home");
    assert_inspector_clean(&live, "while the question is open");
    printed(&live, "answer ok");
    // The answer is given: the choice is noted; the activation makes the `Update`, which is refused.
    test_call(&s, "SetState", &2u32);
    until(&live, || !s.shared.lock().expect("the state is free").updates.is_empty(), "the Update is sent");
    assert_inspector_clean(&live, "after the refused Update");
    assert_no_secret(&live, "", "the output after the refused Update");
}

/// Checks the inspector of the program channel by channel: the tree, the state of the bar (`state.get`, all its states) and
/// the log. Each part is checked on its own, so a failure names the channel.
fn assert_inspector_clean(live: &Live, what: &str) {
    let tree = live.call("tree", json!({})).to_string();
    assert_no_secret(live, &tree, &format!("{what}: the tree"));
    let state = live.call("state.get", json!({"path": "Bar"})).to_string();
    assert_no_secret(live, &state, &format!("{what}: state.get"));
    let log = live.call("logs", json!({})).to_string();
    assert_no_secret(live, &log, &format!("{what}: the log"));
}

/// Fails the test when the secrets of the leak test appear in the output or the errors of the shell, or in `text`.
fn assert_no_secret(live: &Live, text: &str, what: &str) {
    let output = live.lines().join("\n");
    let errors = live.stderr();
    for secret in SECRETS {
        assert!(!output.contains(secret), "{what}: the output has the secret: {output}");
        assert!(!errors.contains(secret), "{what}: the errors have the secret: {errors}");
        assert!(!text.contains(secret), "{what}: the inspector has the secret: {text}");
    }
}

/// A program that saves the DNS servers of the saved connection `Home` (`Settings/6`) once, and prints `LABEL saved ...`.
const SAVE_FUNCS: &str = r#"fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

fn save_dns(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.save_profile({p with ipv4 = {p.ipv4 with dns = ["DNS"]}}, fn(s) print("LABEL saved {outcome(s)}") end)
    Err(e) => read_again(e)
  end
end

fn read_home()
  network.read_profile("/org/freedesktop/NetworkManager/Settings/6", fn(r) save_dns(r) end)
end

--- Right after a start or a reload NetworkManager may be unread: the program tries again.
fn read_again(e: network.Problem)
  match e.kind
    network.Missing => time.after(50ms, fn() read_home() end)
    _ => print("LABEL read err {e.text}")
  end
end
"#;

const MAIN_SAVE: &str = "  network.start()\n  time.after(10ms, fn() read_home() end)\n  print(\"started\")\n";

fn save_program(label: &str, dns: &str) -> String {
    program(&SAVE_FUNCS.replace("LABEL", label).replace("DNS", dns), MAIN_SAVE)
}

/// The `Update`s of the stand-in as text, in order.
fn updates_of(s: &Setup) -> Vec<String> {
    s.shared.lock().expect("the state is free").updates.clone()
}

/// A reload while a save waits for NetworkManager's answer to its `Update`: the answer comes after the reload. The old
/// save is not sent again (one `Update` for it), its callback does not run, and the next save of the reloaded program is sent
/// and answered.
#[test]
fn a_reload_during_a_save_sends_no_second_update_and_the_next_save_works() {
    let s = setup("reload_during_save", 0);
    test_call(&s, "HoldUpdate", &true);
    let live = start(&s, &save_program("first", "1.1.1.1"));
    until(&live, || updates_of(&s).len() == 1, "the first save sends its Update");
    test_call(&s, "HoldUpdate", &false);
    live.reload_after(&save_program("second", "9.9.9.9"));
    printed(&live, "second saved ok");
    test_call(&s, "ReleaseUpdate", &());
    settle(&live);
    let updates = updates_of(&s);
    assert_eq!(updates.len(), 2, "one Update for each save, none for the answer that came late: {updates:?}");
    assert!(updates[0].contains("1.1.1.1") && updates[1].contains("9.9.9.9"), "the two saves: {updates:?}");
    assert!(
        !live.lines().iter().any(|l| l.starts_with("first saved")),
        "the old save's callback does not run: {:?}",
        live.lines()
    );
}

/// A program that sets the Wi-Fi password of `Home` (`Settings/6`) to `secret` once, and prints `LABEL password ...` (#333).
fn password_program(label: &str, secret: &str) -> String {
    let funcs = r#"fn password_done(r: Result[(), network.Problem])
  match r
    Ok(_) => print("LABEL password ok")
    Err(p) => if p.kind == network.Missing or p.kind == network.NotFound then time.after(50ms, fn() set_it() end) else print("LABEL password err {p.text}") end
  end
end

fn set_it()
  network.set_password("/org/freedesktop/NetworkManager/Settings/6", "SECRET", fn(r) password_done(r) end)
end
"#;
    let main = "  network.start()\n  time.after(10ms, fn() set_it() end)\n  print(\"started\")\n";
    program(&funcs.replace("LABEL", label).replace("SECRET", secret), main)
}

/// A new password is in no channel of the inspector and in no output, while its `Update` is open and after it; and a reload
/// while a change of connections is open does not block the next change (#333).
#[test]
fn a_set_password_is_in_no_answer_of_the_inspector_and_a_reload_during_it_does_not_block_the_next() {
    let s = setup("reload_during_password", 0);
    s.shared.lock().expect("the state is free").saved_listed = true;
    test_call(&s, "HoldUpdate", &true);
    let live = start(&s, &password_program("first", SECRET));
    until(&live, || updates_of(&s).len() == 1, "the first password sends its Update");
    assert_inspector_clean(&live, "while the password's Update is open");
    test_call(&s, "HoldUpdate", &false);
    live.reload_after(&password_program("second", OLD_SECRET));
    printed(&live, "second password ok");
    test_call(&s, "ReleaseUpdate", &());
    settle(&live);
    assert_inspector_clean(&live, "after both passwords");
    let updates = updates_of(&s);
    assert_eq!(updates.len(), 2, "one Update for each password: {updates:?}");
    assert!(updates[0].contains(SECRET) && updates[1].contains(OLD_SECRET), "both passwords are sent: {updates:?}");
    assert!(
        !live.lines().iter().any(|l| l.starts_with("first password")),
        "the old callback does not run: {:?}",
        live.lines()
    );
}

/// A reload after a save has ended: the reloaded program saves again, and its `Update` is sent and answered once.
#[test]
fn a_reload_after_a_save_keeps_the_package_working() {
    let s = setup("reload_after_save", 0);
    let live = start(&s, &save_program("first", "1.1.1.1"));
    printed(&live, "first saved ok");
    live.reload_after(&save_program("second", "9.9.9.9"));
    printed(&live, "second saved ok");
    settle(&live);
    assert_eq!(updates_of(&s).len(), 2, "one Update for each save: {:?}", updates_of(&s));
    assert_eq!(live.lines().iter().filter(|l| l.starts_with("first saved")).count(), 1, "the first save answered once");
}

/// The change calls the stand-in has seen, in order (`Calls` of the test interface).
fn trial_calls(s: &Setup) -> Vec<String> {
    let dest = s.shared.lock().expect("the state is free").own.clone();
    let reply = zbus::block_on(s.test.call_method(Some(dest.as_str()), TEST, Some(TEST_IF), "Calls", &()))
        .expect("the stand-in answers");
    reply.body().deserialize().expect("the calls are a list of text")
}

/// Waits until the program has printed a line that starts with `prefix`, and gives it.
fn wait_line(live: &Live, prefix: &str) -> String {
    until(
        live,
        || live.lines().iter().any(|l| l.starts_with(prefix)),
        &format!("the program prints a line `{prefix}`"),
    );
    live.lines().into_iter().find(|l| l.starts_with(prefix)).expect("the line is there")
}

/// The functions of a trial program: it reads the cable (`Settings/6`, active on `eth0`) and tries a change of its DNS.
const TRIAL_SHOW: &str = r#"fn left(): string
  match network.trial()
    Some(t) => "{t.left} {t.survives}"
    None => "none"
  end
end

fn outcome(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

fn tried(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => try_it(p)
    Err(e) => print("read err {e.text}")
  end
end

fn try_it(p: network.Profile)
  network.try_profile({p with ipv4 = {p.ipv4 with dns = ["9.9.9.9"]}}, fn(r2) applied(r2) end)
end

--- Right after the start the adapters may be unread: the program tries again.
fn applied(r: Result[(), network.Problem])
  match r
    Err({kind = network.Missing}) => time.after(50ms, fn() read_cable() end)
    _ => print("apply {outcome(r)} left {left()}")
  end
end

fn read_cable()
  network.read_profile("/org/freedesktop/NetworkManager/Settings/6", fn(r) tried(r) end)
end

fn keep()
  network.keep_trial(fn(r) print("keep {outcome(r)}") end)
end

fn take_back()
  network.take_back(fn(r) print("take back {outcome(r)}") end)
end
"#;

/// Two seconds of the fake clock after the start the package has read the adapters by itself: no binding of the program reads them.
const MAIN_TRIAL: &str = "  network.start()\n  time.after(2s, fn() read_cable() end)\n  print(\"started\")\n";

/// After a reload the program prints the trial, then `END` acts on it at once.
const MAIN_RELOADED: &str = "  network.start()\n  print(\"reloaded {left()}\")\n  END\n";

fn trial_reloaded(end: &str) -> String {
    program(TRIAL_SHOW, &MAIN_RELOADED.replace("END", end))
}

/// A reload during a trial with a checkpoint: the trial is still there and goes on, its keep destroys the checkpoint, and
/// the checkpoint was made with 15 s before the change was written.
#[test]
fn a_reload_during_a_trial_with_a_checkpoint_keeps_the_trial() {
    let s = setup("trial_reload_checkpoint", 0);
    let live = start(&s, &program(TRIAL_SHOW, MAIN_TRIAL));
    assert!(wait_line(&live, "apply").starts_with("apply ok left "), "the trial runs");
    live.reload_after(&trial_reloaded("keep()"));
    assert!(
        wait_line(&live, "reloaded").starts_with("reloaded ") && !wait_line(&live, "reloaded").contains("none"),
        "the trial is still there"
    );
    assert_eq!(wait_line(&live, "keep"), "keep ok", "the keep of the reloaded program");
    let calls = trial_calls(&s);
    assert_eq!(
        calls,
        [format!("CheckpointCreate [\"{DEV}\"] 15 0"), "Update".into(), "Reapply".into(), "CheckpointDestroy".into()]
    );
}

/// A reload during a trial without a checkpoint: the trial is still there, and its take back writes the old settings back
/// (the second `Update` has no DNS of the trial) and applies them.
#[test]
fn a_reload_during_a_trial_without_a_checkpoint_takes_back_the_old_settings() {
    let s = setup("trial_reload_auth", 0);
    test_call(&s, "SetAuth", &true);
    let live = start(&s, &program(TRIAL_SHOW, MAIN_TRIAL));
    assert_eq!(wait_line(&live, "apply"), "apply ok left 15 false", "the trial runs without a checkpoint");
    live.reload_after(&trial_reloaded("take_back()"));
    assert_eq!(wait_line(&live, "take back"), "take back ok", "the take back of the reloaded program");
    settle(&live);
    assert_eq!(trial_calls(&s), ["Update", "Reapply", "Update", "Reapply"]);
    let updates = updates_of(&s);
    assert!(
        updates[0].contains("9.9.9.9") && !updates[1].contains("9.9.9.9"),
        "the old settings come back: {updates:?}"
    );
}

/// A shell killed during a trial with a checkpoint: the checkpoint was made (15 s) before the change was written, and the
/// killed shell sends nothing more; the checkpoint is NetworkManager's to roll back.
#[test]
fn a_shell_killed_during_a_trial_with_a_checkpoint_sends_nothing_more() {
    let s = setup("trial_kill", 0);
    let live = start(&s, &program(TRIAL_SHOW, MAIN_TRIAL));
    assert!(wait_line(&live, "apply").starts_with("apply ok left "), "the trial runs");
    drop(live);
    assert_eq!(trial_calls(&s), [format!("CheckpointCreate [\"{DEV}\"] 15 0"), "Update".into(), "Reapply".into()]);
}

/// Starts a trial whose `Update` the stand-in leaves unanswered.
fn held_trial(s: &Setup) -> Live {
    test_call(s, "HoldUpdate", &true);
    let live = start(s, &program(TRIAL_SHOW, MAIN_TRIAL));
    until(&live, || updates_of(s).len() == 1, "the trial sends its Update");
    test_call(s, "HoldUpdate", &false);
    live
}

/// A reload while a change with a checkpoint is being applied: the checkpoint is rolled back once, and the answer that comes
/// after it applies nothing.
#[test]
fn a_reload_while_a_change_with_a_checkpoint_is_applied_rolls_it_back() {
    let s = setup("trial_reload_applying", 0);
    let live = held_trial(&s);
    live.reload_after(&trial_reloaded(""));
    until(&live, || trial_calls(&s).contains(&"CheckpointRollback".to_string()), "the change is rolled back");
    test_call(&s, "ReleaseUpdate", &());
    settle(&live);
    assert_eq!(
        trial_calls(&s),
        [format!("CheckpointCreate [\"{DEV}\"] 15 0"), "Update".into(), "CheckpointRollback".into()]
    );
}

/// The same without a checkpoint: the old settings are written and applied, once.
#[test]
fn a_reload_while_a_change_without_a_checkpoint_is_applied_writes_the_old_settings() {
    let s = setup("trial_reload_applying_auth", 0);
    test_call(&s, "SetAuth", &true);
    let live = held_trial(&s);
    live.reload_after(&trial_reloaded(""));
    until(&live, || trial_calls(&s).contains(&"Reapply".to_string()), "the old settings are applied");
    test_call(&s, "ReleaseUpdate", &());
    settle(&live);
    assert_eq!(trial_calls(&s), ["Update", "Update", "Reapply"]);
    assert!(!updates_of(&s)[1].contains("9.9.9.9"), "the old settings come back: {:?}", updates_of(&s));
}

/// An `Update` that NetworkManager does not answer may still change the connection: it is taken back with the checkpoint, not
/// only given up, and the late answer applies nothing.
#[test]
fn a_change_that_networkmanager_does_not_answer_is_rolled_back_and_its_late_answer_does_nothing() {
    let s = setup("trial_unanswered", 0);
    let live = held_trial(&s);
    assert_eq!(
        wait_line(&live, "apply"),
        "apply err the connection refused: the call did not answer within its limit left none",
        "the trial ends"
    );
    test_call(&s, "ReleaseUpdate", &());
    settle(&live);
    assert_eq!(
        trial_calls(&s),
        [format!("CheckpointCreate [\"{DEV}\"] 15 0"), "Update".into(), "CheckpointRollback".into()]
    );
}

/// The number of calls that the stand-in holds.
fn held_count(s: &Setup) -> u32 {
    test_reply(s, "HeldCount", &())
}

/// The text of each held call as the stand-in received it (its secrets included: the control of a test).
fn received_of(s: &Setup) -> Vec<String> {
    test_reply(s, "Received", &())
}

/// Calls a method of the stand-in's test interface and gives its answer.
fn test_reply<
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: serde::de::DeserializeOwned + zbus::zvariant::Type,
>(
    s: &Setup,
    member: &str,
    body: &B,
) -> R {
    let dest = s.shared.lock().expect("the state is free").own.clone();
    let reply = zbus::block_on(s.test.call_method(Some(dest.as_str()), TEST, Some(TEST_IF), member, body))
        .expect("the stand-in answers");
    reply.body().deserialize().expect("the answer has its type")
}

/// The functions of the joins and of the WireGuard calls: each prints one line `LABEL ok` or `LABEL err TEXT`.
const WG_FUNCS: &str = r#"fn record(): network.WireGuard
  {name = "wgm", private_key = "WG_KEY", port = 0, fwmark = 0, mtu = 0, table = 0, peer_routes = true, addresses = [],
    dns = [], search = [], peers = [{public_key = "WG_PUBLIC", endpoint = "", allowed = [], keepalive = 0, preshared_key = "WG_PSK"}]}
end

fn go()
  network.add_wireguard(record(), fn(r) print("add {added(r)}") end)
end

fn added(r: Result[string, network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end
"#;

const SAVE_WG_FUNCS: &str = r#"fn record(): network.WireGuard
  {name = "Home", private_key = "WG_KEY", port = 0, fwmark = 0, mtu = 0, table = 0, peer_routes = true, addresses = [],
    dns = [], search = [], peers = [{public_key = "WG_PUBLIC", endpoint = "", allowed = [], keepalive = 0, preshared_key = "WG_PSK"}]}
end

fn done(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

fn go()
  network.save_wireguard("/org/freedesktop/NetworkManager/Settings/6", record(), fn(r) print("save {done(r)}") end)
end
"#;

const JOIN_HIDDEN_FUNCS: &str = r#"fn done(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

fn wait_scan()
  if len(network.networks()) > 0 then go() else time.after(50ms, fn() wait_scan() end) end
end

fn go()
  network.join_hidden("", "Office", network.WpaPassword("HIDDEN_PASS"), fn(r) print("join hidden {done(r)}") end)
end
"#;

const JOIN_ENTERPRISE_FUNCS: &str = r#"fn done(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

fn wait_scan()
  if len(network.networks()) > 0 then go() else time.after(50ms, fn() wait_scan() end) end
end

fn go()
  network.join_enterprise("", "Office", {network.login with user = "anna", password = "ENT_PASS"}, fn(r) print("join enterprise {done(r)}") end)
end
"#;

/// The program of a case: its functions with the secrets filled in, and `go` after the start of the network.
fn secret_program(funcs: &str) -> String {
    let main = if funcs.contains("wait_scan") {
        "  network.start()\n  time.after(10ms, fn() wait_scan() end)\n  print(\"started\")\n"
    } else {
        "  network.start()\n  time.after(10ms, fn() go() end)\n  print(\"started\")\n"
    };
    let funcs = funcs
        .replace("WG_KEY", WG_KEY)
        .replace("WG_PSK", WG_PSK)
        .replace("WG_PUBLIC", WG_PUBLIC)
        .replace("HIDDEN_PASS", HIDDEN_PASS)
        .replace("ENT_PASS", ENT_PASS);
    program(&funcs, main)
}

/// One call of the packages, held by the stand-in on NetworkManager's `member`, and answered `ok` or with an error. Before the
/// answer and after it, the inspector and the output hold no secret, and the stand-in did receive the secrets (the control).
fn held_case(name: &str, funcs: &str, member: &str, wifi: bool, marks: &[&str], label: &str, ok: bool) {
    let s = setup(name, 0);
    if wifi {
        s.shared.lock().expect("the state is free").wifi = true;
    }
    test_call(&s, "HoldMember", &member.to_string());
    let live = start(&s, &secret_program(funcs));
    until(&live, || held_count(&s) == 1, &format!("the {member} call is held"));
    let received = received_of(&s);
    for mark in marks {
        assert!(
            received.iter().any(|r| r.contains(mark)),
            "the stand-in did not receive the secret of {label}: {received:?}"
        );
    }
    assert_inspector_clean(&live, &format!("{label}: while the {member} call is open"));
    test_call(&s, "ReleaseHeld", &ok);
    let line = wait_line(&live, label);
    assert_inspector_clean(&live, &format!("{label}: after its answer (ok = {ok}): {line}"));
}

/// `add_wireguard` sends the private key and the preshared key of the record in `AddConnection`; neither is in an answer.
#[test]
fn a_wireguard_add_keeps_its_keys_out_of_the_inspector_and_the_output() {
    for ok in [true, false] {
        held_case(&format!("wg_add_{ok}"), WG_FUNCS, "AddConnection", false, &[WG_KEY, WG_PSK], "add ", ok);
    }
}

/// `save_wireguard` with a new private key: the key is asked for by `GetSecrets` and sent in `Update`. While the secrets are asked
/// for and while the `Update` is open, and after the answer, no output and no inspector answer holds it.
#[test]
fn a_wireguard_save_with_a_new_key_keeps_it_out_of_the_inspector_and_the_output() {
    for ok in [true, false] {
        let s = setup(&format!("wg_save_{ok}"), 0);
        test_call(&s, "HoldUpdate", &true);
        test_call(&s, "HoldMember", &"GetSecrets".to_string());
        let live = start(&s, &secret_program(SAVE_WG_FUNCS));
        until(&live, || held_count(&s) == 1, "the GetSecrets of the save is held");
        assert_inspector_clean(&live, "while the secrets of the save are asked");
        test_call(&s, "ReleaseHeld", &ok);
        if ok {
            until(&live, || updates_of(&s).len() == 1, "the save sends its Update");
            let updates = updates_of(&s);
            assert!(
                updates[0].contains(WG_KEY) && updates[0].contains(WG_PSK),
                "the stand-in did receive the keys: {updates:?}"
            );
            assert_inspector_clean(&live, "while the Update of the save is open");
            test_call(&s, "HoldUpdate", &false);
            test_call(&s, "ReleaseUpdate", &());
        }
        let line = wait_line(&live, "save ");
        assert_inspector_clean(&live, &format!("after the answer of the save (ok = {ok}): {line}"));
    }
}

/// `join_hidden` sends its WPA password in `AddAndActivateConnection`.
#[test]
fn a_hidden_join_keeps_its_password_out_of_the_inspector_and_the_output() {
    for ok in [true, false] {
        held_case(
            &format!("hidden_{ok}"),
            JOIN_HIDDEN_FUNCS,
            "AddAndActivateConnection",
            true,
            &[HIDDEN_PASS],
            "join hidden ",
            ok,
        );
    }
}

/// `join_enterprise` sends its 802.1X password in `AddAndActivateConnection`.
#[test]
fn an_enterprise_join_keeps_its_password_out_of_the_inspector_and_the_output() {
    for ok in [true, false] {
        held_case(
            &format!("enterprise_{ok}"),
            JOIN_ENTERPRISE_FUNCS,
            "AddAndActivateConnection",
            true,
            &[ENT_PASS],
            "join enterprise ",
            ok,
        );
    }
}
