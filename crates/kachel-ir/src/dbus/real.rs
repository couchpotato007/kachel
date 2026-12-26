//! The real bus of `--real dbus` and of a `kachel run` that calls D-Bus or watches it (ADR 0102, point 7, #263). Each bus
//! has one thread, which starts at the first command to it and lives as long as the process. The thread takes the
//! commands of its queue in order: a call is sent and its reply is posted to the loop (`News::Reply`); a watch or an
//! unwatch goes to the protocol (`follow.rs`), which says what to send and which update to post (`News::Update`). The
//! thread also reads the messages of the connection, and it is the only one that touches the connection. The loop is
//! never blocked by it, and it never touches the words of the runtime. The limit of a call is not the library's: the
//! loop answers `NoReply` when it has passed (`Calls::open`).
//!
//! The library is zbus 6 with its own runtime and no tokio (`default-rt`). Its body is written here from `Value` by
//! serde, and read back from the reply's structure, so that every D-Bus type goes through the same checks as the fake.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::future::{poll_fn, Future};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};
use std::thread;

use calloop::channel::Sender;
use serde::ser::{Error as _, SerializeMap, SerializeSeq, SerializeStruct, SerializeTuple};
use serde::{Serialize, Serializer};
use zbus::export::futures_core::Stream;
use zbus::wire::{Array, Dict, Signature, Structure, Variant};
use zbus::{Connection, DynamicType, Message, MessageStream};

use super::follow::{Answer, Call, Follow, Input, Out, Signal};
use super::value::{self, Value};
use super::watch::{Update, Watch};
use super::{Backend, Outcome, Reply, Request, DISCONNECTED, INCONSISTENT_MESSAGE};

const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// What a bus thread tells the loop: the reply of a call, the update of a watch, or that a bus cannot be reached (W0021,
/// once per run and bus, with the error of the connection).
pub enum News {
    Reply(u64, Reply),
    Update(u64, Update),
    Unreachable { bus: u64, message: String },
}

/// The real backend. Its commands go to the thread of their bus, and what the thread says comes back on `news`.
pub struct RealBus {
    news: Sender<News>,
    /// The bus of each open watch: its unwatch goes to the same thread.
    buses: BTreeMap<u64, usize>,
}

impl RealBus {
    /// The backend of one generation of the run: its news go to `news`, the channel of its loop.
    pub fn new(news: Sender<News>) -> RealBus {
        RealBus { news, buses: BTreeMap::new() }
    }
}

impl Backend for RealBus {
    fn call(&mut self, id: u64, request: &Request) -> Outcome {
        let bus = usize::from(request.bus != 0);
        let job = Job { id, request: request.clone(), news: self.news.clone() };
        push(bus, Command::Call(job));
        Outcome::Later
    }

    fn connected(&self) -> bool {
        true
    }

    /// The value the watch knows at once: none for a property, no names, and nothing for a signal. The rest comes later.
    fn watch(&mut self, id: u64, watch: &Watch) -> Option<Update> {
        // `owns` is answered here until the real bus follows the owners of names (#265, part B): false, no match.
        if let Watch::Owns { .. } = watch {
            return Some(Update::Owns(false));
        }
        let bus = usize::from(watch.bus() != 0);
        self.buses.insert(id, bus);
        push(bus, Command::Watch { id, watch: watch.clone(), news: self.news.clone() });
        match watch {
            Watch::Property { .. } => Some(Update::Property(None)),
            Watch::Names { .. } => Some(Update::Names(Vec::new())),
            Watch::Signal { .. } | Watch::Owns { .. } => None,
        }
    }

    fn unwatch(&mut self, id: u64) {
        if let Some(bus) = self.buses.remove(&id) {
            push(bus, Command::Unwatch(id));
        }
    }
}

/// The end of a generation (a hot reload, the end of the run) ends its watches, so that their matches do not stay on the
/// connection, which goes on.
impl Drop for RealBus {
    fn drop(&mut self) {
        for (id, bus) in std::mem::take(&mut self.buses) {
            push(bus, Command::Unwatch(id));
        }
    }
}

/// A call on its way to the thread of its bus, with the channel its reply goes to.
struct Job {
    id: u64,
    request: Request,
    news: Sender<News>,
}

/// What the loop asks of a bus thread, in the order it asked.
enum Command {
    Call(Job),
    Watch { id: u64, watch: Watch, news: Sender<News> },
    Unwatch(u64),
}

/// The commands of each bus that its thread has not taken yet, and the waker of the thread while it waits.
struct Queue {
    commands: Vec<Command>,
    waker: Option<Waker>,
    started: bool,
}

/// The queue of each bus: 0 is the session bus, 1 the system bus.
static QUEUES: [Mutex<Queue>; 2] =
    [const { Mutex::new(Queue { commands: Vec::new(), waker: None, started: false }) }; 2];

/// Puts `command` on the queue of `bus`, starts the thread of the bus at its first command, and wakes the thread.
fn push(bus: usize, command: Command) {
    let mut queue = QUEUES[bus].lock().expect("the queue is not poisoned");
    queue.commands.push(command);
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
}

/// What the futures of a thread hand back to it: an answer of the bus, a lost connection (by its generation), or an
/// unwatch of a watch whose news can no longer be sent.
enum Inbound {
    Answer(Answer),
    Lost(u64),
    Unwatch(u64),
}

/// The inbox of a thread, filled by its futures and emptied by the thread.
type Inbox = Rc<RefCell<VecDeque<Inbound>>>;

/// A connection and its message stream: the connection of a generation. A generation is lost as one.
struct Link {
    generation: u64,
    connection: Connection,
    messages: MessageStream,
}

/// The state of a bus thread: its protocol, its connection, the requests and replies that are still open, and the news
/// channel of each watch.
struct Serve {
    bus: usize,
    follow: Follow,
    link: Option<Link>,
    generations: u64,
    /// The open requests, polled in the order they were made: each sends its request on its first poll.
    open: Vec<Pin<Box<dyn Future<Output = ()>>>>,
    inbox: Inbox,
    news: BTreeMap<u64, Sender<News>>,
}

/// What woke the thread.
enum Event {
    Commands(Vec<Command>),
    Inbox,
    Message(Message),
    Lost(u64),
}

/// The thread of `bus`. An open request is polled before the queue, the inbox and the messages are looked at, so each
/// round sees the answers that came. The messages are read in every round: while they are not read, the connection
/// stops reading the bus, and no answer comes.
async fn serve(bus: usize) {
    let mut serve = Serve {
        bus,
        follow: Follow::new(),
        link: None,
        generations: 0,
        open: Vec::new(),
        inbox: Inbox::default(),
        news: BTreeMap::new(),
    };
    loop {
        let event = poll_fn(|cx| serve.poll(cx)).await;
        serve.handle(event).await;
    }
}

impl Serve {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Event> {
        self.open.retain_mut(|call| call.as_mut().poll(cx).is_pending());
        {
            let mut queue = QUEUES[self.bus].lock().expect("the queue is not poisoned");
            if !queue.commands.is_empty() {
                return Poll::Ready(Event::Commands(std::mem::take(&mut queue.commands)));
            }
            queue.waker = Some(cx.waker().clone());
        }
        if !self.inbox.borrow().is_empty() {
            return Poll::Ready(Event::Inbox);
        }
        if let Some(link) = self.link.as_mut() {
            match Pin::new(&mut link.messages).poll_next(cx) {
                Poll::Ready(Some(Ok(message))) => return Poll::Ready(Event::Message(message)),
                Poll::Ready(_) => return Poll::Ready(Event::Lost(link.generation)),
                Poll::Pending => {}
            }
        }
        Poll::Pending
    }

    async fn handle(&mut self, event: Event) {
        match event {
            Event::Commands(commands) => {
                for command in commands {
                    self.command(command).await;
                }
            }
            Event::Inbox => {
                let inbound: Vec<Inbound> = self.inbox.borrow_mut().drain(..).collect();
                for item in inbound {
                    match item {
                        Inbound::Answer(answer) => self.feed(Input::Answer(answer)),
                        Inbound::Lost(generation) => self.lose(generation),
                        Inbound::Unwatch(id) => self.unwatch(id),
                    }
                }
            }
            Event::Message(message) => self.message(&message),
            Event::Lost(generation) => self.lose(generation),
        }
    }

    async fn command(&mut self, command: Command) {
        match command {
            Command::Call(job) => {
                let Job { id, request, news } = job;
                match self.ensure().await {
                    Ok(()) => {
                        let link = self.link.as_ref().expect("a connection is made");
                        let (connection, generation) = (link.connection.clone(), link.generation);
                        let inbox = Rc::clone(&self.inbox);
                        self.open.push(Box::pin(async move {
                            let (reply, transport) = perform(&connection, &request).await;
                            if transport {
                                inbox.borrow_mut().push_back(Inbound::Lost(generation));
                            }
                            let _ = news.send(News::Reply(id, reply));
                        }));
                    }
                    Err(message) => {
                        let _ = news.send(News::Reply(id, Reply::error(DISCONNECTED, &message)));
                    }
                }
            }
            Command::Watch { id, watch, news } => {
                self.news.insert(id, news.clone());
                if let Err(message) = self.ensure().await {
                    let _ = news.send(News::Unreachable { bus: self.bus as u64, message });
                }
                self.feed(Input::Watch(id, watch));
            }
            Command::Unwatch(id) => self.unwatch(id),
        }
    }

    /// Ends the watch `id` in the protocol and forgets its news channel.
    fn unwatch(&mut self, id: u64) {
        self.news.remove(&id);
        self.feed(Input::Unwatch(id));
    }

    /// Makes the connection of the bus if there is none. A new connection tells the protocol, which makes its matches and
    /// its reads again.
    async fn ensure(&mut self) -> Result<(), String> {
        if self.link.is_some() {
            return Ok(());
        }
        let connection = connect(self.bus).await?;
        self.generations += 1;
        let messages = MessageStream::from(&connection);
        self.link = Some(Link { generation: self.generations, connection, messages });
        self.feed(Input::Connected);
        Ok(())
    }

    /// The connection of `generation` is lost, if it is still the one of the thread: the values are absent. A lost
    /// connection of an earlier generation is no news.
    fn lose(&mut self, generation: u64) {
        if self.link.as_ref().is_some_and(|link| link.generation == generation) {
            self.link = None;
            self.feed(Input::Lost);
        }
    }

    /// A signal of the bus: a message of a signal is handed to the protocol, the other messages are not for us.
    fn message(&mut self, message: &Message) {
        if message.message_type() != zbus::message::Type::Signal {
            return;
        }
        let header = message.header();
        let (Some(path), Some(interface), Some(member), Some(sender)) =
            (header.path(), header.interface(), header.member(), header.sender())
        else {
            return;
        };
        let Ok(args) = values_of(message) else {
            return;
        };
        let signal = Signal {
            sender: sender.to_string(),
            path: path.to_string(),
            interface: interface.to_string(),
            name: member.to_string(),
            args,
        };
        self.feed(Input::Signal(signal));
    }

    /// Gives one input to the protocol and does what it asks.
    fn feed(&mut self, input: Input) {
        let outs = self.follow.step(input);
        for out in outs {
            match out {
                Out::Send(call) => {
                    let Some(link) = self.link.as_ref() else {
                        continue;
                    };
                    let (connection, generation) = (link.connection.clone(), link.generation);
                    let inbox = Rc::clone(&self.inbox);
                    self.open.push(Box::pin(follow_send(connection, call, inbox, generation)));
                }
                Out::Emit(id, update) => {
                    let delivered = self.news.get(&id).is_some_and(|news| news.send(News::Update(id, update)).is_ok());
                    if !delivered {
                        self.inbox.borrow_mut().push_back(Inbound::Unwatch(id));
                    }
                }
            }
        }
    }
}

/// Makes the connection of `bus`: the session bus or the system bus, at its address (see `address`).
async fn connect(bus: usize) -> Result<Connection, String> {
    let name = if bus == 0 { "session" } else { "system" };
    let address = address(bus)?;
    zbus::connection::Builder::address(address.as_str())
        .build()
        .await
        .map_err(|e| format!("cannot connect to the {name} bus at `{address}`: {e}"))
}

/// Makes the request of the protocol `call` and puts its answer in the inbox of the thread. A request whose connection is
/// lost puts the loss there, for the generation it was sent on.
async fn follow_send(connection: Connection, call: Call, inbox: Inbox, generation: u64) {
    let result = match call {
        Call::AddMatch(rule) => settle(call_bus(&connection, "AddMatch", &rule).await).map(|_| None),
        Call::RemoveMatch(rule) => settle(call_bus(&connection, "RemoveMatch", &rule).await).map(|_| None),
        Call::GetNameOwner { service, gen } => {
            let reply = call_bus(&connection, "GetNameOwner", &service).await;
            settle(reply).map(|message| {
                let owner = message.and_then(|m| owner_of(&m));
                Some(Answer::Owner { service, gen, owner })
            })
        }
        Call::Get { watch, num, owner, path, interface, name } => {
            let body = (interface.as_str(), name.as_str());
            let reply =
                connection.call_method(Some(owner.as_str()), path.as_str(), Some(PROPERTIES), "Get", &body).await;
            settle(reply).map(|message| {
                let value = message.and_then(|m| variant_of(&m));
                Some(Answer::Property { watch, num, value })
            })
        }
        Call::ListNames { watch, num } => {
            let reply = call_bus(&connection, "ListNames", &()).await;
            settle(reply).map(|message| {
                let names = message.map(|m| names_of(&m)).unwrap_or_default();
                Some(Answer::Names { watch, num, names })
            })
        }
    };
    match result {
        Ok(Some(answer)) => inbox.borrow_mut().push_back(Inbound::Answer(answer)),
        Ok(None) => {}
        Err(_) => inbox.borrow_mut().push_back(Inbound::Lost(generation)),
    }
}

/// A method call on the bus itself.
async fn call_bus<B: Serialize + DynamicType>(
    connection: &Connection,
    member: &str,
    body: &B,
) -> zbus::Result<Message> {
    connection.call_method(Some(BUS), BUS_PATH, Some(BUS), member, body).await
}

/// A reply, or the error of a call: a failure of the connection is an `Err`, any other failure is `Ok(None)`.
fn settle(reply: zbus::Result<Message>) -> zbus::Result<Option<Message>> {
    match reply {
        Ok(message) => Ok(Some(message)),
        Err(error) if is_transport(&error) => Err(error),
        Err(_) => Ok(None),
    }
}

/// The unique name that a `GetNameOwner` reply names, if there is one.
fn owner_of(message: &Message) -> Option<String> {
    match values_of(message).ok()?.into_iter().next() {
        Some(Value::Str(owner)) if !owner.is_empty() => Some(owner),
        _ => None,
    }
}

/// The value that a `Get` reply holds: its variant, taken off.
fn variant_of(message: &Message) -> Option<Value> {
    match values_of(message).ok()?.into_iter().next() {
        Some(Value::Variant(inner)) => Some(*inner),
        _ => None,
    }
}

/// The strings of a `ListNames` reply.
fn names_of(message: &Message) -> Vec<String> {
    match values_of(message).ok().and_then(|values| values.into_iter().next()) {
        Some(Value::Array(_, items)) => {
            items.into_iter().filter_map(|item| if let Value::Str(name) = item { Some(name) } else { None }).collect()
        }
        _ => Vec::new(),
    }
}

/// Makes the call of `request` and returns its reply, and whether the connection is lost by it: the values of the answer,
/// or the error of the call. The body is written from the arguments.
async fn perform(connection: &Connection, request: &Request) -> (Reply, bool) {
    let sent = if request.args.is_empty() {
        send(connection, request, &()).await
    } else {
        send(connection, request, &Args(&request.args)).await
    };
    match sent {
        Ok(message) => match values_of(&message) {
            Ok(values) => (Reply { name: String::new(), message: String::new(), values }, false),
            Err(why) => (Reply::error(INCONSISTENT_MESSAGE, &format!("the answer is not well formed: {why}")), false),
        },
        Err(error) => {
            let transport = is_transport(&error);
            (error_reply(error), transport)
        }
    }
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

/// Asks `service` for its introspection XML at `path` on the session bus, or on the system bus with `system`. It has its
/// own connection and waits at most 10 s. A bus that cannot be reached is `Disconnected` with the address it tried; the
/// service's own errors are the D-Bus errors of its answer. This is an explicit request of `kachel dbus`, so an
/// activatable service may start.
pub fn introspect(system: bool, service: &str, path: &str) -> Result<String, Reply> {
    let bus = usize::from(system);
    let (service, path) = (service.to_string(), path.to_string());
    let (sender, receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let answer = zbus::block_on(introspect_on(bus, &service, &path));
        let _ = sender.send(answer);
    });
    match receiver.recv_timeout(std::time::Duration::from_secs(10)) {
        Ok(answer) => answer,
        Err(_) => Err(Reply::error(super::NO_REPLY, "the service did not answer within 10 s")),
    }
}

async fn introspect_on(bus: usize, service: &str, path: &str) -> Result<String, Reply> {
    let connection = connect(bus).await.map_err(|message| Reply::error(DISCONNECTED, &message))?;
    let reply = connection
        .call_method(Some(service), path, Some("org.freedesktop.DBus.Introspectable"), "Introspect", &())
        .await
        .map_err(error_reply)?;
    reply
        .body()
        .deserialize::<String>()
        .map_err(|e| Reply::error(INCONSISTENT_MESSAGE, &format!("the answer is not a text: {e}")))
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
