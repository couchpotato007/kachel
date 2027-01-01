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
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::{poll_fn, Future};
use std::os::fd::OwnedFd;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread;

use calloop::channel::Sender;
use serde::ser::{Error as _, SerializeMap, SerializeSeq, SerializeStruct, SerializeTuple};
use serde::{Serialize, Serializer};
use zbus::export::futures_core::Stream;
use zbus::wire::{Array, Dict, Signature, Structure, Variant};
use zbus::{Connection, DynamicType, Message, MessageStream};

use super::follow::{Answer, Call, Follow, Input, Out, Signal};
use super::serve::Call as Incoming;
use super::state::{BusState, Step, OPEN_CALLS};
use super::value::{self, Value};
use super::watch::{Update, Watch};
use super::Descriptor;
use super::{Backend, Outcome, Reply, Request, DISCONNECTED, INCONSISTENT_MESSAGE, INVALID_ARGS, LIMITS_EXCEEDED};

const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// What a bus thread tells the loop: the reply of a call, the update of a watch, or that a bus cannot be reached (W0021,
/// once per run and bus, with the error of the connection).
pub enum News {
    Reply(u64, Reply),
    Update(u64, Update),
    Unreachable {
        bus: u64,
        message: String,
    },
    /// A method call of another program, under its token of the bus `bus` (0 session, 1 system): the loop answers it with
    /// `Backend::reply` (#265, part B; #297).
    Called {
        bus: u64,
        token: u64,
        call: Incoming,
    },
    /// A warning of the bus thread, with its code: the loop writes it (W0021, W0022).
    Warn {
        code: &'static str,
        message: String,
    },
}

/// The numbers of the generations of the runs of this process: a generation is one program, as a hot reload makes it.
static GENERATIONS: AtomicU64 = AtomicU64::new(0);

/// The names that the shell owns, as the bus thread of the session bus has them. An owner watch starts with it.
static OWNED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Whether the shell owns `name` now (see `OWNED`).
fn owned_now(name: &str) -> bool {
    OWNED.lock().expect("the names are not poisoned").contains(name)
}

/// Records that the shell owns `name` (or not), as the bus thread learns it.
fn set_owned(name: &str, owned: bool) {
    let mut names = OWNED.lock().expect("the names are not poisoned");
    if owned {
        names.insert(name.to_string());
    } else {
        names.remove(name);
    }
}

/// The real backend. Its commands go to the thread of their bus, and what the thread says comes back on `news`.
pub struct RealBus {
    news: Sender<News>,
    /// The bus of each open watch: its unwatch goes to the same thread.
    buses: BTreeMap<u64, usize>,
    /// The number of this generation: the thread gives it the calls, and takes its answers and names from it.
    generation: u64,
}

impl RealBus {
    /// The backend of one generation of the run: its news go to `news`, the channel of its loop. The generation is
    /// attached to the session bus thread, which gives it the calls once its main has returned (`ready`).
    pub fn new(news: Sender<News>) -> RealBus {
        let generation = GENERATIONS.fetch_add(1, Ordering::Relaxed) + 1;
        push_quiet(0, Command::Attach { generation, news: news.clone() });
        push_quiet(1, Command::Attach { generation, news: news.clone() });
        RealBus { news, buses: BTreeMap::new(), generation }
    }
}

impl Backend for RealBus {
    fn call(&mut self, id: u64, request: &Request) -> Outcome {
        if super::nmcli::is_ours(request) {
            return super::nmcli::call(id, request, self.news.clone());
        }
        let bus = usize::from(request.bus != 0);
        let job = Job { id, request: request.clone(), news: self.news.clone() };
        push(bus, Command::Call(job));
        Outcome::Later
    }

    fn connected(&self) -> bool {
        true
    }

    /// The value the watch knows at once: none for a property, no names, nothing for a signal, and for an owner the
    /// name's state. The rest comes later.
    fn watch(&mut self, id: u64, watch: &Watch) -> Option<Update> {
        let bus = usize::from(watch.bus() != 0);
        self.buses.insert(id, bus);
        push(bus, Command::Watch { id, watch: watch.clone(), news: self.news.clone() });
        match watch {
            Watch::Property { .. } => Some(Update::Property(None)),
            Watch::Names { .. } => Some(Update::Names(Vec::new())),
            Watch::Owns { name } => Some(Update::Owns(owned_now(name))),
            Watch::Signal { .. } => None,
        }
    }

    fn own(&mut self, name: &str) -> Vec<(u64, Update)> {
        push(0, Command::Own { name: name.to_string(), news: self.news.clone() });
        Vec::new()
    }

    fn reply(&mut self, bus: u64, token: u64, reply: Reply) {
        push(usize::from(bus != 0), Command::Reply { generation: self.generation, token, reply });
    }

    fn emit(&mut self, bus: u64, path: &str, interface: &str, name: &str, args: &[Value]) {
        let command = Command::Emit {
            path: path.to_string(),
            interface: interface.to_string(),
            name: name.to_string(),
            args: args.to_vec(),
        };
        push_quiet(usize::from(bus != 0), command);
    }

    fn serve_on(&mut self, bus: u64) {
        if bus != 0 {
            push(1, Command::Connect { news: self.news.clone() });
        }
    }

    fn owns_name(&self, name: &str) -> bool {
        owned_now(name)
    }

    fn ready(&mut self) -> Vec<(u64, Update)> {
        push_quiet(0, Command::Ready(self.generation));
        push_quiet(1, Command::Ready(self.generation));
        Vec::new()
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
        // The calls that this generation has no answer for are held again by the thread, for the next one.
        push_quiet(0, Command::Detach(self.generation));
        push_quiet(1, Command::Detach(self.generation));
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
    Watch {
        id: u64,
        watch: Watch,
        news: Sender<News>,
    },
    Unwatch(u64),
    /// A generation starts, with the channel of its loop.
    Attach {
        generation: u64,
        news: Sender<News>,
    },
    /// The main of the generation has returned.
    Ready(u64),
    /// The generation ends (a hot reload, or the end of the run).
    Detach(u64),
    /// The connection of the bus is made for its served objects (`serve_on`, #297); a failure is news (W0021).
    Connect {
        news: Sender<News>,
    },
    /// The shell asks for a name (`own`); the news of the generation that asked go with it.
    Own {
        name: String,
        news: Sender<News>,
    },
    /// The answer of the generation to the call `token`.
    Reply {
        generation: u64,
        token: u64,
        reply: Reply,
    },
    /// A signal of a served object.
    Emit {
        path: String,
        interface: String,
        name: String,
        args: Vec<Value>,
    },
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
    enqueue(bus, command, true);
}

/// Puts `command` on the queue of `bus` without starting its thread: a run that makes no call starts no thread, so the
/// commands of a generation (its attach, its main's return, its end) wait for the first command that does.
fn push_quiet(bus: usize, command: Command) {
    enqueue(bus, command, false);
}

fn enqueue(bus: usize, command: Command, start: bool) {
    let mut queue = QUEUES[bus].lock().expect("the queue is not poisoned");
    queue.commands.push(command);
    if start && !queue.started {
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

/// What the futures of a thread hand back to it: an answer of the bus, a lost connection (by its generation), an
/// unwatch of a watch whose news can no longer be sent, or the answer of the bus to a `RequestName` of the shell.
enum Inbound {
    Answer(Answer),
    Lost(u64),
    Unwatch(u64),
    Name { generation: u64, name: String, code: Result<u32, String> },
}

/// The inbox of a thread, filled by its futures and emptied by the thread.
type Inbox = Rc<RefCell<VecDeque<Inbound>>>;

/// A queue of sends that go out one after another, in the order they were made. The thread has two of them: `outbox`
/// (replies and signals, which do not wait for each other's answers) and `names` (the `RequestName` and `ReleaseName`
/// calls, each waiting for the bus's answer before the next one goes out, so that a release is never overtaken by a
/// later request of the same name). zbus does not keep the order of sends that wait together: a send that is polled
/// later can take the connection's lock first. `running` is set while the future that works the queue is in `open`.
#[derive(Default)]
struct OutboxState {
    queue: VecDeque<Pin<Box<dyn Future<Output = ()>>>>,
    running: bool,
}

type Outbox = Rc<RefCell<OutboxState>>;

/// A connection and its message stream: the connection of a generation. A generation is lost as one.
struct Link {
    generation: u64,
    connection: Connection,
    messages: MessageStream,
}

/// The state of a bus thread: its protocol, its connection, the requests and replies that are still open, the news
/// channel of each watch, and (on the session bus) the calls and names of the generations (`state.rs`).
struct Serve {
    bus: usize,
    follow: Follow,
    /// The calls and names of the shell, with the generations that they belong to (one state per bus thread, #297).
    state: BusState,
    /// The calls that have no answer yet, by token, with the message to answer and the call as the loop gets it.
    messages: BTreeMap<u64, (Message, Incoming)>,
    link: Option<Link>,
    /// The number of the connections made so far by this thread.
    links: u64,
    /// The open requests, polled in the order they were made: each sends its request on its first poll.
    open: Vec<Pin<Box<dyn Future<Output = ()>>>>,
    /// The replies and signals, sent one after another in the order the thread made them (`in_order`). A reply or a
    /// signal never waits for an answer of the bus, nor for a name: `names` is a queue of its own.
    outbox: Outbox,
    /// The `RequestName` and `ReleaseName` calls, sent one after another, each after the answer of the one before (so
    /// the order of requests and releases of one name holds). They do not hold up `outbox`.
    names: Outbox,
    inbox: Inbox,
    news: BTreeMap<u64, Sender<News>>,
    /// The news channel of each attached generation.
    generations: BTreeMap<u64, Sender<News>>,
    /// The owner watches (`Watch::Owns`) by number, with the name each one watches.
    owns: BTreeMap<u64, String>,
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
        state: BusState::new(),
        messages: BTreeMap::new(),
        link: None,
        links: 0,
        open: Vec::new(),
        outbox: Outbox::default(),
        names: Outbox::default(),
        inbox: Inbox::default(),
        news: BTreeMap::new(),
        generations: BTreeMap::new(),
        owns: BTreeMap::new(),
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
                        Inbound::Name { generation, name, code } => self.named(generation, &name, code),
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
                // An owner watch is kept here: its state is sent at once, and then at each change of the name.
                if let Watch::Owns { name } = &watch {
                    let _ = news.send(News::Update(id, Update::Owns(self.state.owns(name))));
                    self.news.insert(id, news);
                    self.owns.insert(id, name.clone());
                    return;
                }
                self.news.insert(id, news.clone());
                if let Err(message) = self.ensure().await {
                    let _ = news.send(News::Unreachable { bus: self.bus as u64, message });
                }
                self.feed(Input::Watch(id, watch));
            }
            Command::Unwatch(id) => {
                self.owns.remove(&id);
                self.unwatch(id);
            }
            Command::Attach { generation, news } => {
                if let Some(old) = self.state.current() {
                    self.generations.remove(&old);
                }
                self.generations.insert(generation, news);
                let steps = self.state.attach(generation);
                self.apply(steps);
            }
            Command::Ready(generation) => {
                let steps = self.state.ready(generation);
                self.apply(steps);
            }
            Command::Detach(generation) => {
                self.state.detach(generation);
                self.generations.remove(&generation);
            }
            Command::Connect { news } => {
                if let Err(message) = self.ensure().await {
                    let _ = news.send(News::Unreachable { bus: self.bus as u64, message });
                }
            }
            Command::Own { name, news } => {
                // Requested at once when there is a connection; else when the connection is made (`ensure`).
                let steps = self.state.own(&name);
                self.apply(steps);
                if let Err(message) = self.ensure().await {
                    let _ = news.send(News::Unreachable { bus: self.bus as u64, message });
                }
            }
            Command::Reply { generation, token, reply } => {
                // A call that is given to another generation (or to none) is not answered here: it stays where it is.
                if let Some(send) = self.state.answer(generation, token) {
                    if let Some((message, _)) = self.messages.remove(&token) {
                        if send {
                            self.reply_on_link(message, reply);
                        }
                    }
                }
            }
            Command::Emit { path, interface, name, args } => self.emit(&path, &interface, &name, &args),
        }
    }

    /// Ends the watch `id` in the protocol and forgets its news channel.
    fn unwatch(&mut self, id: u64) {
        self.news.remove(&id);
        self.feed(Input::Unwatch(id));
    }

    /// The names of the attached generation are the bus's: a request that is answered for a connection that is gone is
    /// no news.
    fn named(&mut self, generation: u64, name: &str, code: Result<u32, String>) {
        if self.link.as_ref().is_some_and(|link| link.generation == generation) {
            let steps = self.state.request_reply(name, code);
            self.apply(steps);
        }
    }

    /// Makes the connection of the bus if there is none. A new connection tells the protocol, which makes its matches and
    /// its reads again.
    async fn ensure(&mut self) -> Result<(), String> {
        if self.link.is_some() {
            return Ok(());
        }
        let connection = connect(self.bus).await?;
        self.links += 1;
        let messages = MessageStream::from(&connection);
        self.link = Some(Link { generation: self.links, connection, messages });
        self.feed(Input::Connected);
        let steps = self.state.connected();
        self.apply(steps);
        Ok(())
    }

    /// The connection of `generation` is lost, if it is still the one of the thread: the values are absent. A lost
    /// connection of an earlier generation is no news.
    fn lose(&mut self, generation: u64) {
        if self.link.as_ref().is_some_and(|link| link.generation == generation) {
            self.link = None;
            self.feed(Input::Lost);
            // The calls that were open are dropped with the connection: their callers are gone.
            self.messages.clear();
            let steps = self.state.lost();
            self.apply(steps);
        }
    }

    /// A message of the connection: a method call of another program is served (`incoming`), a signal goes to the
    /// protocol (`signal`), and the other messages are not for us.
    fn message(&mut self, message: &Message) {
        match message.message_type() {
            zbus::message::Type::MethodCall => self.incoming(message),
            zbus::message::Type::Signal => self.signal(message),
            _ => {}
        }
    }

    /// A method call of another program. A body that cannot be read is answered here; any other call gets a token of its
    /// bus and goes to the loop when a generation is ready for it (`state.rs`). A call with `NoReplyExpected` gets no
    /// answer.
    fn incoming(&mut self, message: &Message) {
        let header = message.header();
        let no_reply = header.primary().flags().contains(zbus::message::Flags::NO_REPLY_EXPECTED);
        let values = match values_of(message) {
            Ok(values) => values,
            Err(why) => {
                if !no_reply {
                    let reply = Reply::error(INVALID_ARGS, &format!("the arguments cannot be read: {why}"));
                    self.reply_on_link(message.clone(), reply);
                }
                return;
            }
        };
        let text = |field: Option<String>| field.unwrap_or_default();
        let call = Incoming {
            sender: text(header.sender().map(ToString::to_string)),
            path: text(header.path().map(ToString::to_string)),
            interface: text(header.interface().map(ToString::to_string)),
            member: text(header.member().map(ToString::to_string)),
            args: values,
        };
        let (token, steps) = self.state.arrive(!no_reply);
        self.messages.insert(token, (message.clone(), call));
        self.apply(steps);
    }

    /// Answers `message` on the connection with `reply`: its values, or its error. A reply that cannot be sent is a
    /// failed connection, which the message stream reports.
    fn reply_on_link(&mut self, message: Message, reply: Reply) {
        let Some(link) = self.link.as_ref() else {
            return;
        };
        let connection = link.connection.clone();
        self.in_order(
            Rc::clone(&self.outbox),
            Box::pin(async move {
                let header = message.header();
                let _ = if !reply.name.is_empty() {
                    connection.reply_error(&header, reply.name.as_str(), &reply.message.as_str()).await
                } else if reply.values.is_empty() {
                    connection.reply(&header, &()).await
                } else {
                    connection.reply(&header, &Args(&reply.values)).await
                };
            }),
        );
    }

    /// Queues `send` on `outbox` behind the sends made before it: they go out one after another, as the thread made
    /// them. The queue is worked by one request in `open`, which is started when the queue was empty.
    fn in_order(&mut self, outbox: Outbox, send: Pin<Box<dyn Future<Output = ()>>>) {
        let start = {
            let mut state = outbox.borrow_mut();
            state.queue.push_back(send);
            !std::mem::replace(&mut state.running, true)
        };
        if start {
            self.open.push(Box::pin(async move {
                loop {
                    let next = {
                        let mut state = outbox.borrow_mut();
                        let next = state.queue.pop_front();
                        if next.is_none() {
                            state.running = false;
                        }
                        next
                    };
                    match next {
                        Some(send) => send.await,
                        None => break,
                    }
                }
            }));
        }
    }

    /// Sends the signal `name` of `path` and `interface` on the connection, after the signals and replies made before.
    fn emit(&mut self, path: &str, interface: &str, name: &str, args: &[Value]) {
        let Some(link) = self.link.as_ref() else {
            return;
        };
        let connection = link.connection.clone();
        let (path, interface, name, args) = (path.to_string(), interface.to_string(), name.to_string(), args.to_vec());
        self.in_order(
            Rc::clone(&self.outbox),
            Box::pin(async move {
                let _ = if args.is_empty() {
                    connection.emit_signal(None::<&str>, path.as_str(), interface.as_str(), name.as_str(), &()).await
                } else {
                    connection
                        .emit_signal(None::<&str>, path.as_str(), interface.as_str(), name.as_str(), &Args(&args))
                        .await
                };
            }),
        );
    }

    /// Asks the bus for the name `name` without flags: the bus answers 1 (owned), 2 (queued) or 4 (already owned), and
    /// the answer comes back as `Inbound::Name`.
    fn request_name(&mut self, name: String) {
        let Some(link) = self.link.as_ref() else {
            return;
        };
        let (connection, generation) = (link.connection.clone(), link.generation);
        let inbox = Rc::clone(&self.inbox);
        self.in_order(
            Rc::clone(&self.names),
            Box::pin(async move {
                match call_bus(&connection, "RequestName", &(name.as_str(), 0u32)).await {
                    Ok(message) => {
                        let code = match values_of(&message) {
                            Ok(values) => match values.first() {
                                Some(Value::UInt32(n)) => {
                                    u32::try_from(*n).map_err(|_| "the bus answered a number too large".to_string())
                                }
                                _ => Err("the bus answered no number".to_string()),
                            },
                            Err(why) => Err(why),
                        };
                        inbox.borrow_mut().push_back(Inbound::Name { generation, name, code });
                    }
                    Err(error) if is_transport(&error) => inbox.borrow_mut().push_back(Inbound::Lost(generation)),
                    Err(error) => {
                        let reply = error_reply(error);
                        let code = Err(format!("{}: {}", reply.name, reply.message));
                        inbox.borrow_mut().push_back(Inbound::Name { generation, name, code });
                    }
                }
            }),
        );
    }

    /// Gives the name `name` back to the bus (`ReleaseName`), or takes back its request while it is queued.
    fn release_name(&mut self, name: String) {
        let Some(link) = self.link.as_ref() else {
            return;
        };
        let connection = link.connection.clone();
        self.in_order(
            Rc::clone(&self.names),
            Box::pin(async move {
                let body = name.as_str();
                let _ = call_bus(&connection, "ReleaseName", &body).await;
            }),
        );
    }

    /// Does what the state of the bus asks: the calls go to the loop of their generation, the names are asked for and
    /// released, the owner watches of a name are told of its owner, and the warnings are written by the loop.
    fn apply(&mut self, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Give { token, generation } => {
                    let call = self.messages.get(&token).map(|(_, call)| call.clone());
                    if let (Some(call), Some(news)) = (call, self.generations.get(&generation)) {
                        let _ = news.send(News::Called { bus: self.bus as u64, token, call });
                    }
                }
                Step::Request(name) => self.request_name(name),
                Step::Release(name) => self.release_name(name),
                Step::Owned(name, owned) => {
                    set_owned(&name, owned);
                    for (id, watched) in &self.owns {
                        if *watched == name {
                            if let Some(news) = self.news.get(id) {
                                let _ = news.send(News::Update(*id, Update::Owns(owned)));
                            }
                        }
                    }
                }
                Step::Warn { code, message } => {
                    if let Some(news) = self.state.current().and_then(|g| self.generations.get(&g)) {
                        let _ = news.send(News::Warn { code, message });
                    }
                }
                Step::Refuse { token, reply } => {
                    if let Some((message, _)) = self.messages.remove(&token) {
                        if reply {
                            let text = format!("the program has {OPEN_CALLS} calls without an answer");
                            self.reply_on_link(message, Reply::error(LIMITS_EXCEEDED, &text));
                        }
                    }
                }
            }
        }
    }

    /// A signal of the bus: the names that the bus says it gave or took are the state's; a message of another signal is
    /// handed to the protocol.
    fn signal(&mut self, message: &Message) {
        let header = message.header();
        // The bus tells the shell which names it owns: `NameAcquired` and `NameLost` are sent to the name's owner only.
        let from_bus = header.sender().is_some_and(|sender| sender.to_string() == BUS);
        if from_bus && header.interface().is_some_and(|i| i.to_string() == BUS) {
            let member = header.member().map(|m| m.to_string()).unwrap_or_default();
            if member == "NameAcquired" || member == "NameLost" {
                if let Ok(name) = message.body().deserialize::<String>() {
                    let steps = if member == "NameAcquired" {
                        self.state.name_acquired(&name)
                    } else {
                        self.state.name_lost(&name)
                    };
                    self.apply(steps);
                }
                return;
            }
        }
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
        Ok(message) => match values_and_descriptors(&message, true) {
            Ok((values, descriptors)) => {
                (Reply { name: String::new(), message: String::new(), values, descriptors }, false)
            }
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

/// The address of the system bus, as `address` gives it: the one the tests set, or the socket of the machine.
pub fn system_bus_address() -> String {
    address(1).unwrap_or_default()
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
        zbus::Error::MethodError(name, detail, _) => Reply {
            name: name.to_string(),
            message: detail.unwrap_or_default(),
            values: Vec::new(),
            descriptors: Vec::new(),
        },
        zbus::Error::FDO(error) => Reply {
            name: error.name().to_string(),
            message: error.description().unwrap_or("").to_string(),
            values: Vec::new(),
            descriptors: Vec::new(),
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
    Ok(values_and_descriptors(message, false)?.0)
}

/// The values of the reply `message`, and with `descriptors` the descriptors that it brings: each is a duplicate that the
/// answer owns, close-on-exec (ADR 0116). Without them, a descriptor is `Fd(0)`.
fn values_and_descriptors(message: &Message, descriptors: bool) -> Result<(Vec<Value>, Vec<Descriptor>), String> {
    let body = message.body();
    if body.signature() == &Signature::Unit || body.signature().to_string().is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let fields: Structure<'_> = body.deserialize().map_err(|e| e.to_string())?;
    let mut list = Vec::new();
    let mut values = Vec::new();
    for field in fields.fields() {
        values.push(value_of(field, descriptors.then_some(&mut list))?);
    }
    Ok((values, list))
}

/// The `Value` of a variant that was read from the wire. An unsigned 64-bit integer above the largest `int` is the
/// largest `int` (ADR 0102); an array of bytes is `Bytes`, never an `Array`.
fn value_of(variant: &Variant<'_>, fds: Option<&mut Vec<Descriptor>>) -> Result<Value, String> {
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
        Variant::Variant(inner) => Value::Variant(Box::new(value_of(inner, fds)?)),
        Variant::Array(array) => array_of(array, fds)?,
        Variant::Dict(dict) => dict_of(dict, fds)?,
        Variant::Structure(structure) => {
            let mut fields = Vec::new();
            let mut fds = fds;
            for field in structure.fields() {
                fields.push(value_of(field, fds.as_deref_mut())?);
            }
            Value::Struct(fields)
        }
        // The number of the descriptor means nothing in this process (`value.rs`): the program gets the number of the
        // duplicate that the answer holds, or `Fd(0)` where no answer holds one.
        Variant::Fd(fd) => match fds {
            Some(list) => match fd.try_to_owned().ok().and_then(|owned| OwnedFd::try_from(owned).ok()) {
                Some(owned) => {
                    list.push(Descriptor::Real(Arc::new(owned)));
                    Value::Fd(list.len() as i64)
                }
                None => Value::Fd(0),
            },
            None => Value::Fd(0),
        },
        #[allow(unreachable_patterns)]
        other => return Err(format!("a value of the wire has no kachel type: {other:?}")),
    })
}

/// An array as a `Value`: `Bytes` for `ay`, else `Array` with the signature of its elements (kept for an empty one).
fn array_of(array: &Array<'_>, fds: Option<&mut Vec<Descriptor>>) -> Result<Value, String> {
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
    let mut items = Vec::new();
    let mut fds = fds;
    for item in array.inner() {
        items.push(value_of(item, fds.as_deref_mut())?);
    }
    Ok(Value::Array(element, items))
}

/// A dict as a `Value`: the signatures of its key and value, and its entries in order.
fn dict_of(dict: &Dict<'_, '_>, fds: Option<&mut Vec<Descriptor>>) -> Result<Value, String> {
    let (key, value) = match dict.signature() {
        Signature::Dict { key, value } => (key.to_string(), value.to_string()),
        other => return Err(format!("a dict has the signature {other}")),
    };
    let mut entries = Vec::new();
    let mut fds = fds;
    for (k, v) in dict.iter() {
        let key = value_of(k, fds.as_deref_mut())?;
        let item = value_of(v, fds.as_deref_mut())?;
        entries.push((key, item));
    }
    Ok(Value::Dict(key, value, entries))
}

/// Whether the system bus can be reached: a connection of its own, closed at once. Blocks, so it is called on a thread. The
/// refusal is the one of a call to a bus that is not there.
pub fn system_bus_reachable() -> Result<(), Reply> {
    zbus::block_on(connect(1)).map(drop).map_err(|message| Reply::error(DISCONNECTED, &message))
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
    fn a_received_descriptor_is_fd_zero_where_no_answer_holds_it() {
        let (end, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        let fd = Variant::Fd(zbus::Fd::from(std::os::fd::OwnedFd::from(end)));
        assert_eq!(value_of(&fd, None), Ok(Value::Fd(0)), "the number of the descriptor is not sent to the program");
    }

    #[test]
    fn an_answers_descriptor_is_a_close_on_exec_duplicate_with_its_number_in_the_list() {
        use std::os::fd::AsRawFd;
        let (end, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        let raw = end.as_raw_fd();
        let fd = Variant::Fd(zbus::Fd::from(std::os::fd::OwnedFd::from(end)));
        let mut list = Vec::new();
        assert_eq!(value_of(&fd, Some(&mut list)), Ok(Value::Fd(1)), "the value names the first descriptor");
        let Descriptor::Real(owned) = &list[0] else { panic!("a real descriptor") };
        assert_ne!(owned.as_raw_fd(), raw, "the answer holds a duplicate, not the descriptor of the message");
        let flags = unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_GETFD) };
        assert_ne!(flags & libc::FD_CLOEXEC, 0, "the duplicate is close-on-exec");
    }

    #[test]
    fn a_session_without_an_address_names_both_variables() {
        let why = with(0, &[]).expect_err("no address is known");
        assert!(why.contains("DBUS_SESSION_BUS_ADDRESS") && why.contains("XDG_RUNTIME_DIR"), "{why}");
    }
}
