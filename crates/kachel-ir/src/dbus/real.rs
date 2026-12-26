//! The real bus of `--real dbus` and of a `kachel run` that calls D-Bus (ADR 0102, point 7). Each bus has one thread,
//! which starts at the first call to it and lives as long as the process. It connects, sends the calls in the order they
//! were made, waits for all their answers together, and posts each `Reply` to the loop by a channel
//! (`Sched::dbus_answer`). The loop is never blocked by it, and the thread never touches the words of the runtime: it
//! takes a `Request` and gives a `Reply`. The limit of a call is not the library's: the loop answers `NoReply` when it
//! has passed (`Calls::open`).
//!
//! The library is zbus 6 with its own runtime and no tokio (`default-rt`). Its body is written here from `Value` by
//! serde, and read back from the reply's structure, so that every D-Bus type goes through the same checks as the fake.

use std::cell::RefCell;
use std::future::{poll_fn, Future};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Mutex;
use std::task::{Poll, Waker};
use std::thread;

use calloop::channel::Sender;
use serde::ser::{Error as _, SerializeMap, SerializeSeq, SerializeStruct, SerializeTuple};
use serde::{Serialize, Serializer};
use zbus::wire::{Array, Dict, Signature, Structure, Variant};
use zbus::{Connection, DynamicType, Message};

use super::value::{self, Value};
use super::{Backend, Outcome, Reply, Request, DISCONNECTED, INCONSISTENT_MESSAGE};

/// The real backend: a call goes to the thread of its bus, and its reply comes back on `answers`, tagged with the
/// call's number.
pub struct RealBus {
    answers: Sender<(u64, Reply)>,
}

impl RealBus {
    /// The backend of one generation of the run: its replies go to `answers`, the channel of its loop.
    pub fn new(answers: Sender<(u64, Reply)>) -> RealBus {
        RealBus { answers }
    }
}

impl Backend for RealBus {
    fn call(&mut self, id: u64, request: &Request) -> Outcome {
        let bus = usize::from(request.bus != 0);
        let job = Job { id, request: request.clone(), answers: self.answers.clone() };
        let mut queue = QUEUES[bus].lock().expect("the queue is not poisoned");
        queue.jobs.push(job);
        if !queue.started {
            thread::Builder::new()
                .name(format!("kachel-dbus-{bus}"))
                .spawn(move || zbus::block_on(serve(bus)))
                .expect("the thread of the bus starts");
            queue.started = true;
        }
        if let Some(waker) = queue.waker.take() {
            waker.wake();
        }
        Outcome::Later
    }
}

/// A call on its way to the thread of its bus, with the channel its reply goes to.
struct Job {
    id: u64,
    request: Request,
    answers: Sender<(u64, Reply)>,
}

/// The calls the thread of a bus has not taken yet, in the order they were made, and the waker of the thread while it
/// waits.
struct Queue {
    jobs: Vec<Job>,
    waker: Option<Waker>,
    started: bool,
}

/// The queue of each bus: 0 is the session bus, 1 the system bus.
static QUEUES: [Mutex<Queue>; 2] = [const { Mutex::new(Queue { jobs: Vec::new(), waker: None, started: false }) }; 2];

/// The connection of a bus, once a call has made it. A lost connection is taken out, so the next call connects again
/// (ADR 0102, point 7).
type Kept = Rc<RefCell<Option<Connection>>>;

/// The thread of `bus`: takes the calls from its queue and answers each one. The open calls are polled in the order
/// they were made, so they are sent in that order.
async fn serve(bus: usize) {
    let kept = Kept::default();
    let mut open: Vec<Pin<Box<dyn Future<Output = ()>>>> = Vec::new();
    loop {
        let jobs = poll_fn(|cx| {
            open.retain_mut(|call| call.as_mut().poll(cx).is_pending());
            let mut queue = QUEUES[bus].lock().expect("the queue is not poisoned");
            if queue.jobs.is_empty() {
                queue.waker = Some(cx.waker().clone());
                return Poll::Pending;
            }
            Poll::Ready(std::mem::take(&mut queue.jobs))
        })
        .await;
        for Job { id, request, answers } in jobs {
            // A reply to a loop that has ended (a hot reload, the end of the run) has no one to go to.
            match connection(bus, &kept).await {
                Ok(connection) => {
                    let kept = Rc::clone(&kept);
                    open.push(Box::pin(async move {
                        let _ = answers.send((id, perform(&connection, &kept, &request).await));
                    }));
                }
                Err(message) => {
                    let _ = answers.send((id, Reply::error(DISCONNECTED, &message)));
                }
            }
        }
    }
}

/// Makes the call of `request` on `connection` and returns its reply: the values of the answer, or the error of the
/// call. A connection that turns out to be lost is no longer `kept`.
async fn perform(connection: &Connection, kept: &Kept, request: &Request) -> Reply {
    let sent = if request.args.is_empty() {
        send(connection, request, &()).await
    } else {
        send(connection, request, &Args(&request.args)).await
    };
    match sent {
        Ok(message) => match values_of(&message) {
            Ok(values) => Reply { name: String::new(), message: String::new(), values },
            Err(why) => Reply::error(INCONSISTENT_MESSAGE, &format!("the answer is not well formed: {why}")),
        },
        Err(error) => {
            if is_transport(&error) {
                kept.borrow_mut().take();
            }
            error_reply(error)
        }
    }
}

/// The connection of `bus`, which is made if none is `kept`.
async fn connection(bus: usize, kept: &Kept) -> Result<Connection, String> {
    if let Some(connection) = kept.borrow().clone() {
        return Ok(connection);
    }
    let name = if bus == 0 { "session" } else { "system" };
    let address = address(bus)?;
    let connection = zbus::connection::Builder::address(address.as_str())
        .build()
        .await
        .map_err(|e| format!("cannot connect to the {name} bus at `{address}`: {e}"))?;
    *kept.borrow_mut() = Some(connection.clone());
    Ok(connection)
}

/// The address of the bus: the session bus from `DBUS_SESSION_BUS_ADDRESS`, else `$XDG_RUNTIME_DIR/bus`; the system bus
/// from `DBUS_SYSTEM_BUS_ADDRESS`, else its socket. Nothing is started: there is no autolaunch.
fn address(slot: usize) -> Result<String, String> {
    address_with(slot, |name| std::env::var(name).ok())
}

/// `address`, with the variables given by `var`.
fn address_with(slot: usize, var: impl Fn(&str) -> Option<String>) -> Result<String, String> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    if slot == 1 {
        return Ok(
            set("DBUS_SYSTEM_BUS_ADDRESS").unwrap_or_else(|| "unix:path=/run/dbus/system_bus_socket".to_string())
        );
    }
    if let Some(address) = set("DBUS_SESSION_BUS_ADDRESS") {
        return Ok(address);
    }
    match set("XDG_RUNTIME_DIR") {
        Some(dir) => Ok(format!("unix:path={dir}/bus")),
        None => Err("no session bus: DBUS_SESSION_BUS_ADDRESS and XDG_RUNTIME_DIR are not set".to_string()),
    }
}

/// Whether an error means that the connection itself is gone or was never made.
fn is_transport(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::InputOutput(_) | zbus::Error::Handshake(_) | zbus::Error::Address(_))
}

/// The reply of a failed call: the error's name and its message. A reply of the service is its own error, with its
/// first string as the message; a connection that is lost or never made is `Disconnected`; anything else that the wire
/// does not allow is `InconsistentMessage`.
fn error_reply(error: zbus::Error) -> Reply {
    use zbus::DBusError as _;
    match error {
        zbus::Error::MethodError(name, detail, _) => {
            Reply { name: name.to_string(), message: detail.unwrap_or_default(), values: Vec::new() }
        }
        zbus::Error::FDO(error) => Reply {
            name: error.name().to_string(),
            message: error.description().unwrap_or("").to_string(),
            values: Vec::new(),
        },
        other if is_transport(&other) => {
            Reply::error(DISCONNECTED, &format!("the connection to the bus failed: {other}"))
        }
        other => Reply::error(INCONSISTENT_MESSAGE, &format!("the message does not match the wire: {other}")),
    }
}

/// Sends the call of `request` with `body` and waits for its reply.
async fn send<B: Serialize + DynamicType>(
    connection: &Connection,
    request: &Request,
    body: &B,
) -> zbus::Result<Message> {
    connection
        .call_method(
            Some(request.service.as_str()),
            request.path.as_str(),
            Some(request.interface.as_str()),
            request.method.as_str(),
            body,
        )
        .await
}

/// The arguments of a call as a D-Bus body: the arguments in order, without a structure around them.
struct Args<'a>(&'a [Value]);

impl DynamicType for Args<'_> {
    fn signature(&self) -> Signature {
        // The checks of the call (`value::check_call`) make every argument a signature: a refused one is never sent.
        let text: String = self.0.iter().map(|v| value::signature_of(v).unwrap_or_default()).collect();
        Signature::try_from(format!("({text})").as_str()).expect("the arguments have a signature")
    }
}

impl Serialize for Args<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(self.0.len())?;
        for value in self.0 {
            tuple.serialize_element(&Wire(value))?;
        }
        tuple.end()
    }
}

/// A value as the wire writes it, by the signature of the value: a `Variant` is written with its signature, as zbus
/// does.
struct Wire<'a>(&'a Value);

impl Serialize for Wire<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Bool(b) => serializer.serialize_bool(*b),
            Value::Byte(n) => serializer.serialize_u8(*n as u8),
            Value::Int16(n) => serializer.serialize_i16(*n as i16),
            Value::UInt16(n) => serializer.serialize_u16(*n as u16),
            Value::Int32(n) => serializer.serialize_i32(*n as i32),
            Value::UInt32(n) => serializer.serialize_u32(*n as u32),
            Value::Int64(n) => serializer.serialize_i64(*n),
            Value::UInt64(n) => serializer.serialize_u64(*n as u64),
            Value::Double(d) => serializer.serialize_f64(*d),
            Value::Str(text) | Value::Path(text) | Value::Signature(text) => serializer.serialize_str(text),
            Value::Bytes(bytes) => serializer.serialize_bytes(bytes),
            Value::Array(_, items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(&Wire(item))?;
                }
                seq.end()
            }
            Value::Dict(_, _, entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(&Wire(key), &Wire(value))?;
                }
                map.end()
            }
            Value::Struct(fields) => {
                let mut tuple = serializer.serialize_tuple(fields.len())?;
                for field in fields {
                    tuple.serialize_element(&Wire(field))?;
                }
                tuple.end()
            }
            Value::Variant(inner) => {
                let signature = value::signature_of(inner).map_err(S::Error::custom)?;
                let signature = Signature::try_from(signature.as_str()).map_err(S::Error::custom)?;
                let mut fields = serializer.serialize_struct("Variant", 2)?;
                fields.serialize_field("signature", &signature)?;
                fields.serialize_field("value", &Wire(inner))?;
                fields.end()
            }
            Value::Fd(_) => Err(S::Error::custom("a file descriptor cannot be sent")),
        }
    }
}

/// The values of the reply `message`, read by its signature. A file descriptor that comes in is closed with the
/// message.
fn values_of(message: &Message) -> Result<Vec<Value>, String> {
    let body = message.body();
    if body.signature() == &Signature::Unit || body.signature().to_string().is_empty() {
        return Ok(Vec::new());
    }
    let fields: Structure<'_> = body.deserialize().map_err(|e| e.to_string())?;
    fields.fields().iter().map(value_of).collect()
}

/// The `Value` of a variant that was read from the wire. An unsigned 64-bit integer above the largest `int` is the
/// largest `int` (ADR 0102); an array of bytes is `Bytes`, never an `Array`.
fn value_of(variant: &Variant<'_>) -> Result<Value, String> {
    Ok(match variant {
        Variant::Bool(b) => Value::Bool(*b),
        Variant::U8(n) => Value::Byte(i64::from(*n)),
        Variant::I16(n) => Value::Int16(i64::from(*n)),
        Variant::U16(n) => Value::UInt16(i64::from(*n)),
        Variant::I32(n) => Value::Int32(i64::from(*n)),
        Variant::U32(n) => Value::UInt32(i64::from(*n)),
        Variant::I64(n) => Value::Int64(*n),
        Variant::U64(n) => Value::UInt64(i64::try_from(*n).unwrap_or(i64::MAX)),
        Variant::F64(d) => Value::Double(*d),
        Variant::Str(text) => Value::Str(text.to_string()),
        Variant::Signature(signature) => Value::Signature(signature.to_string()),
        Variant::ObjectPath(path) => Value::Path(path.to_string()),
        Variant::Variant(inner) => Value::Variant(Box::new(value_of(inner)?)),
        Variant::Array(array) => array_of(array)?,
        Variant::Dict(dict) => dict_of(dict)?,
        Variant::Structure(structure) => {
            Value::Struct(structure.fields().iter().map(value_of).collect::<Result<_, _>>()?)
        }
        Variant::Fd(fd) => Value::Fd(i64::from(std::os::fd::AsRawFd::as_raw_fd(fd))),
        #[allow(unreachable_patterns)]
        other => return Err(format!("a value of the wire has no kachel type: {other:?}")),
    })
}

/// An array as a `Value`: `Bytes` for `ay`, else `Array` with the signature of its elements (kept for an empty one).
fn array_of(array: &Array<'_>) -> Result<Value, String> {
    let element = array.element_signature().to_string();
    if element == "y" {
        let bytes = array
            .inner()
            .iter()
            .map(|v| match v {
                Variant::U8(n) => Ok(*n),
                _ => Err("an array of bytes holds a non-byte".to_string()),
            })
            .collect::<Result<Vec<u8>, String>>()?;
        return Ok(Value::Bytes(bytes));
    }
    let items = array.inner().iter().map(value_of).collect::<Result<Vec<_>, _>>()?;
    Ok(Value::Array(element, items))
}

/// A dict as a `Value`: the signatures of its key and value, and its entries in order.
fn dict_of(dict: &Dict<'_, '_>) -> Result<Value, String> {
    let (key, value) = match dict.signature() {
        Signature::Dict { key, value } => (key.to_string(), value.to_string()),
        other => return Err(format!("a dict has the signature {other}")),
    };
    let entries = dict.iter().map(|(k, v)| Ok((value_of(k)?, value_of(v)?))).collect::<Result<Vec<_>, String>>()?;
    Ok(Value::Dict(key, value, entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The address of `slot` with the variables `pairs`, and nothing else set.
    fn with(slot: usize, pairs: &[(&str, &str)]) -> Result<String, String> {
        address_with(slot, |name| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn the_session_bus_is_the_variable_or_the_runtime_directory_socket() {
        assert_eq!(with(0, &[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/a")]), Ok("unix:path=/a".to_string()));
        assert_eq!(with(0, &[("XDG_RUNTIME_DIR", "/run/user/7")]), Ok("unix:path=/run/user/7/bus".to_string()));
        assert!(with(0, &[("DBUS_SESSION_BUS_ADDRESS", "")]).is_err(), "an empty variable is no address");
    }

    #[test]
    fn the_system_bus_is_its_variable_or_its_socket_and_nothing_is_started() {
        assert_eq!(with(1, &[]), Ok("unix:path=/run/dbus/system_bus_socket".to_string()));
        assert_eq!(with(1, &[("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/b")]), Ok("unix:path=/b".to_string()));
    }

    #[test]
    fn a_session_without_an_address_names_both_variables() {
        let why = with(0, &[]).expect_err("no address is known");
        assert!(why.contains("DBUS_SESSION_BUS_ADDRESS") && why.contains("XDG_RUNTIME_DIR"), "{why}");
    }
}
