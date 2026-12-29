//! The thread of `kachel/audio` (ADR 0113, #287). One thread, `kachel-audio`, owns the connection, the proxies and the waiting.
//! PipeWire has its own thread loop: its callbacks change the model, queue the binding of new nodes and wake this thread, and
//! do nothing else. This thread binds, destroys and publishes; it waits in `poll` on a stop eventfd, a wake eventfd and an
//! inotify watch of the runtime directory (for the socket). At rest it does not wake at all.
//!
//! Failures: a library that cannot be opened gives one W0026 warning and no retry. A lost connection (a core error with -EPIPE)
//! empties the listing and tears everything down in order. A change of the runtime directory starts a new round of tries, and
//! so does a lost connection, because the socket of systemd's `pipewire.socket` stays when PipeWire is restarted. A round
//! has a few tries with growing pauses ([`Tries`]) and then ends: without PipeWire the thread does not wake either.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use calloop::channel::Sender;

use super::ffi::{
    self, ClientEvents, ClientInfo, CoreEvents, Library, MetadataEvents, NodeEvents, NodeInfo, RegistryEvents, SpaDict,
    SpaHook, SpaPod,
};
use super::model::{Event, Listing, Model};

/// The thread's name, and the name of the thread loop.
const THREAD_NAME: &str = "kachel-audio";
/// `-EPIPE`: the core error of a lost connection.
const EPIPE: c_int = 32;
/// The largest Props POD that is read (a real one is a few hundred bytes).
const MAX_POD: usize = 1 << 20;

/// The pause before the second try of a round; each further one is twice as long.
const FIRST_PAUSE: Duration = Duration::from_millis(100);
/// How many tries a round has: the last one comes 6.3 s after the first.
const TRIES: u32 = 7;
/// A connection that held this long was a working one: losing it starts a new round. One that is lost sooner continues the
/// round, so a PipeWire that ends at every connection is not asked for ever.
const HELD: Duration = Duration::from_secs(10);

/// When to try to connect.
struct Tries {
    made: u32,
    due: Option<Instant>,
}

impl Tries {
    /// A new round, with the first try now.
    fn round(now: Instant) -> Tries {
        Tries { made: 0, due: Some(now) }
    }

    /// Whether a try is due now; it then counts as made.
    fn take(&mut self, now: Instant) -> bool {
        let due = self.due.is_some_and(|due| due <= now);
        if due {
            self.made += 1;
            self.due = None;
        }
        due
    }

    /// The last try gave no lasting connection: the next one of the round, if there is one left.
    fn again(&mut self, now: Instant) {
        self.due = (self.made < TRIES).then(|| now + FIRST_PAUSE * (1 << self.made.saturating_sub(1)));
    }

    /// The timeout for `poll` in milliseconds, rounded up; -1 when no try is planned.
    fn timeout(&self, now: Instant) -> c_int {
        self.due.map_or(-1, |due| due.saturating_duration_since(now).as_millis() as c_int + 1)
    }
}

/// The state the callbacks and the thread share. Callbacks reach it through a raw pointer that stays valid while the thread
/// lives: the thread holds an `Arc` and ends the thread loop before it drops it.
pub(crate) struct Shared {
    model: Mutex<Model>,
    /// Work for the thread: nodes to bind, the metadata to bind, proxies to destroy.
    pending: Mutex<Vec<Pending>>,
    /// The listing as the owner reads it; written only when it changed.
    published: Mutex<Listing>,
    /// The owners that listen (`listen`): each change is sent to all of them, and one whose receiver is gone is dropped.
    listeners: Mutex<Vec<Sender<Listing>>>,
    /// Set by a core error that ends the connection; the thread takes it.
    lost: AtomicBool,
    /// The sequence number that the core returned for the first sync (PipeWire chooses it); its `done` marks the connection up.
    sync_seq: AtomicI32,
    /// Why the library could not be opened (kept for the owner and its tests).
    open_error: Mutex<Option<String>>,
    /// An eventfd that the callbacks write to wake the thread.
    wake: OwnedFd,
}

/// Work that a callback queues for the thread.
#[derive(Debug, Clone, PartialEq)]
enum Pending {
    Node {
        id: u32,
    },
    /// The client of a stream: native programs give their binary only there.
    Client {
        id: u32,
    },
    Metadata {
        id: u32,
    },
    Removed {
        id: u32,
    },
}

impl Shared {
    fn new() -> std::io::Result<Shared> {
        // SAFETY: eventfd takes two flags and an initial value; a negative result is handled below.
        let raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `raw` is a new descriptor that nothing else owns.
        let wake = unsafe { OwnedFd::from_raw_fd(raw) };
        Ok(Shared {
            model: Mutex::new(Model::new()),
            pending: Mutex::new(Vec::new()),
            published: Mutex::new(Listing::default()),
            listeners: Mutex::new(Vec::new()),
            lost: AtomicBool::new(false),
            sync_seq: AtomicI32::new(0),
            open_error: Mutex::new(None),
            wake,
        })
    }

    fn wake(&self) {
        let one: u64 = 1;
        // SAFETY: the buffer is eight bytes, as an eventfd write needs; the descriptor is ours.
        unsafe { libc::write(self.wake.as_raw_fd(), (&one as *const u64).cast(), 8) };
    }

    fn drain_wake(&self) {
        let mut value: u64 = 0;
        // SAFETY: the buffer is eight bytes; the descriptor is non-blocking, so a read with nothing in it just fails.
        unsafe { libc::read(self.wake.as_raw_fd(), (&mut value as *mut u64).cast(), 8) };
    }

    fn model(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn apply(&self, event: Event) {
        self.model().apply(event);
    }

    fn queue(&self, work: Pending) {
        self.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(work);
    }
}

/// A table of callbacks as a static: it holds raw pointers, which are fine to share because they are only read.
struct Table<T>(T);
// SAFETY: the tables are immutable and hold only function pointers and null pointers.
unsafe impl<T> Sync for Table<T> {}

static CORE_EVENTS: Table<CoreEvents> = Table(CoreEvents {
    version: ffi::VERSION_CORE_EVENTS,
    info: null(),
    done: Some(core_done),
    ping: null(),
    error: Some(core_error),
    remove_id: null(),
    bound_id: null(),
    add_mem: null(),
    remove_mem: null(),
    bound_props: null(),
});
static REGISTRY_EVENTS: Table<RegistryEvents> =
    Table(RegistryEvents { version: 0, global: Some(registry_global), global_remove: Some(registry_global_remove) });
static NODE_EVENTS: Table<NodeEvents> =
    Table(NodeEvents { version: 0, info: Some(node_info), param: Some(node_param) });
static CLIENT_EVENTS: Table<ClientEvents> =
    Table(ClientEvents { version: 0, info: Some(client_info), permissions: null() });
static METADATA_EVENTS: Table<MetadataEvents> = Table(MetadataEvents { version: 0, property: Some(metadata_property) });

/// Runs a callback's body; a panic stops there and does not unwind into the C library.
fn guarded(body: impl FnOnce()) {
    let _ = catch_unwind(AssertUnwindSafe(body));
}

/// The shared state behind a callback's data pointer.
///
/// # Safety
/// `data` is the `Arc::as_ptr` of a `Shared` that the thread keeps alive.
unsafe fn shared_of<'a>(data: *mut c_void) -> &'a Shared {
    &*(data as *const Shared)
}

unsafe extern "C" fn core_done(data: *mut c_void, _id: u32, seq: c_int) {
    guarded(|| {
        if seq != 0 && seq == shared_of(data).sync_seq.load(Ordering::SeqCst) {
            shared_of(data).apply(Event::Connected);
            shared_of(data).wake();
        }
    });
}

unsafe extern "C" fn core_error(data: *mut c_void, id: u32, _seq: c_int, res: c_int, _message: *const c_char) {
    guarded(|| {
        if id == ffi::ID_CORE && res == -EPIPE {
            shared_of(data).lost.store(true, Ordering::SeqCst);
            shared_of(data).wake();
        }
    });
}

unsafe extern "C" fn registry_global(
    data: *mut c_void,
    id: u32,
    _permissions: u32,
    kind: *const c_char,
    _version: u32,
    props: *const SpaDict,
) {
    guarded(|| {
        let shared = shared_of(data);
        let kind = if kind.is_null() { String::new() } else { CStr::from_ptr(kind).to_string_lossy().into_owned() };
        let props = dict_props(props);
        let get = |key: &str| props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        match kind.as_str() {
            "PipeWire:Interface:Node" => {
                shared.apply(Event::Node { id, props: props.clone() });
                if is_audio_class(get("media.class").unwrap_or("")) {
                    shared.queue(Pending::Node { id });
                }
                if get("media.class").is_some_and(|class| class.starts_with("Stream/") && is_audio_class(class)) {
                    if let Some(client) = get("client.id").and_then(|client| client.parse().ok()) {
                        shared.queue(Pending::Client { id: client });
                    }
                }
            }
            "PipeWire:Interface:Metadata" if get("metadata.name") == Some("default") => {
                shared.queue(Pending::Metadata { id });
            }
            _ => return,
        }
        shared.wake();
    });
}

unsafe extern "C" fn registry_global_remove(data: *mut c_void, id: u32) {
    guarded(|| {
        let shared = shared_of(data);
        shared.apply(Event::Removed { id });
        shared.queue(Pending::Removed { id });
        shared.wake();
    });
}

unsafe extern "C" fn node_info(data: *mut c_void, info: *const NodeInfo) {
    guarded(|| {
        if info.is_null() || (*info).props.is_null() {
            return;
        }
        let ctx = &*(data as *const NodeCtx);
        let shared = &*ctx.shared;
        shared.apply(Event::Info { id: ctx.id, props: dict_props((*info).props) });
        shared.wake();
    });
}

unsafe extern "C" fn client_info(data: *mut c_void, info: *const ClientInfo) {
    guarded(|| {
        if info.is_null() || (*info).props.is_null() {
            return;
        }
        let ctx = &*(data as *const NodeCtx);
        let shared = &*ctx.shared;
        shared.apply(Event::Client { id: ctx.id, props: dict_props((*info).props) });
        shared.wake();
    });
}

unsafe extern "C" fn node_param(
    data: *mut c_void,
    _seq: c_int,
    param_id: u32,
    _index: u32,
    _next: u32,
    param: *const SpaPod,
) {
    guarded(|| {
        if param_id != ffi::PARAM_PROPS || param.is_null() {
            return;
        }
        let ctx = &*(data as *const NodeCtx);
        let size = (*param).size as usize;
        if size > MAX_POD {
            return;
        }
        let bytes = std::slice::from_raw_parts(param.cast::<u8>(), 8 + size).to_vec();
        let shared = &*ctx.shared;
        shared.apply(Event::Props { id: ctx.id, pod: bytes });
        shared.wake();
    });
}

unsafe extern "C" fn metadata_property(
    data: *mut c_void,
    _subject: u32,
    key: *const c_char,
    _kind: *const c_char,
    value: *const c_char,
) -> c_int {
    guarded(|| {
        if key.is_null() {
            return;
        }
        let key = CStr::from_ptr(key).to_string_lossy().into_owned();
        if !key.starts_with("default.audio.") {
            return;
        }
        let value = (!value.is_null()).then(|| CStr::from_ptr(value).to_string_lossy().into_owned());
        let shared = shared_of(data);
        shared.apply(Event::Default { key, value });
        shared.wake();
    });
    0
}

/// The media classes that are listed: devices and streams.
fn is_audio_class(class: &str) -> bool {
    matches!(
        class,
        "Audio/Sink"
            | "Audio/Duplex"
            | "Audio/Source"
            | "Audio/Source/Virtual"
            | "Stream/Output/Audio"
            | "Stream/Input/Audio"
    )
}

/// The properties of a global's dictionary.
///
/// # Safety
/// `dict` is null or a dictionary that PipeWire gave to a callback.
unsafe fn dict_props(dict: *const SpaDict) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if dict.is_null() || (*dict).items.is_null() {
        return out;
    }
    let items = std::slice::from_raw_parts((*dict).items, (*dict).n_items as usize);
    for item in items {
        if item.key.is_null() || item.value.is_null() {
            continue;
        }
        out.push((
            CStr::from_ptr(item.key).to_string_lossy().into_owned(),
            CStr::from_ptr(item.value).to_string_lossy().into_owned(),
        ));
    }
    out
}

/// The callback data of a node or client proxy: which object it is, and the shared state.
struct NodeCtx {
    shared: *const Shared,
    id: u32,
}

/// A bound proxy with its listener. The hook and the context must outlive the proxy.
struct Proxy {
    object: *mut c_void,
    _hook: Box<SpaHook>,
    _ctx: Option<Box<NodeCtx>>,
}

fn new_hook() -> Box<SpaHook> {
    Box::new(SpaHook {
        link: ffi::SpaList { next: null_mut(), prev: null_mut() },
        cb: ffi::SpaCallbacks { funcs: null(), data: null_mut() },
        removed: None,
        priv_data: null_mut(),
    })
}

/// One connection to PipeWire and what it has bound.
struct Session {
    context: *mut c_void,
    core: *mut c_void,
    registry: *mut c_void,
    _core_hook: Box<SpaHook>,
    _registry_hook: Box<SpaHook>,
    nodes: HashMap<u32, Proxy>,
    clients: HashMap<u32, Proxy>,
    metadata: Option<(u32, Proxy)>,
}

/// The configuration of the context: quiet and light (ADR 0113). No rtkit and no D-Bus: a shell does not need either to read
/// and set volumes.
const CONTEXT_PROPERTIES: &CStr = c"support.dbus=false module.rt=false";

impl Session {
    /// Connects and asks for the registry; the thread loop must be locked. `None` when the socket does not accept.
    ///
    /// # Safety
    /// `lib` is loaded, `thread_loop` is a started thread loop, `shared` outlives the session.
    unsafe fn connect(lib: &Library, thread_loop: *mut c_void, shared: &Shared) -> Option<Session> {
        let props = (lib.properties_new_string)(CONTEXT_PROPERTIES.as_ptr());
        let context = (lib.context_new)((lib.thread_loop_get_loop)(thread_loop), props, 0);
        if context.is_null() {
            return None;
        }
        let core = (lib.context_connect)(context, null_mut(), 0);
        if core.is_null() {
            (lib.context_destroy)(context);
            return None;
        }
        let data = shared as *const Shared as *mut c_void;
        let core_hook = new_hook();
        let mut core_hook = core_hook;
        ffi::core_add_listener(core, &mut *core_hook, &CORE_EVENTS.0, data);
        let registry = ffi::core_get_registry(core);
        let mut registry_hook = new_hook();
        ffi::registry_add_listener(registry, &mut *registry_hook, &REGISTRY_EVENTS.0, data);
        // The lock is held here, so the `done` of this sync cannot run before the sequence number is stored.
        let seq = ffi::core_sync(core, ffi::ID_CORE, 0);
        shared.sync_seq.store(seq, Ordering::SeqCst);
        Some(Session {
            context,
            core,
            registry,
            _core_hook: core_hook,
            _registry_hook: registry_hook,
            nodes: HashMap::new(),
            clients: HashMap::new(),
            metadata: None,
        })
    }

    /// Binds what the callbacks asked for, or destroys a proxy that went away; the thread loop must be locked.
    ///
    /// # Safety
    /// As [`Session::connect`].
    unsafe fn bind(&mut self, lib: &Library, shared: &Shared, work: Pending) {
        match work {
            Pending::Node { id } => {
                if self.nodes.contains_key(&id) {
                    return;
                }
                let object =
                    ffi::registry_bind(self.registry, id, c"PipeWire:Interface:Node".as_ptr(), ffi::VERSION_NODE);
                if object.is_null() {
                    return;
                }
                let ctx = Box::new(NodeCtx { shared: shared as *const Shared, id });
                let mut hook = new_hook();
                let ctx_ptr = &*ctx as *const NodeCtx as *mut c_void;
                ffi::node_add_listener(object, &mut *hook, &NODE_EVENTS.0, ctx_ptr);
                let mut ids = [ffi::PARAM_PROPS];
                ffi::node_subscribe_params(object, ids.as_mut_ptr(), 1);
                self.nodes.insert(id, Proxy { object, _hook: hook, _ctx: Some(ctx) });
            }
            Pending::Client { id } => {
                if self.clients.contains_key(&id) {
                    return;
                }
                let object =
                    ffi::registry_bind(self.registry, id, c"PipeWire:Interface:Client".as_ptr(), ffi::VERSION_CLIENT);
                if object.is_null() {
                    return;
                }
                let ctx = Box::new(NodeCtx { shared: shared as *const Shared, id });
                let mut hook = new_hook();
                let ctx_ptr = &*ctx as *const NodeCtx as *mut c_void;
                ffi::client_add_listener(object, &mut *hook, &CLIENT_EVENTS.0, ctx_ptr);
                self.clients.insert(id, Proxy { object, _hook: hook, _ctx: Some(ctx) });
            }
            Pending::Metadata { id } => {
                if self.metadata.is_some() {
                    return;
                }
                let object = ffi::registry_bind(
                    self.registry,
                    id,
                    c"PipeWire:Interface:Metadata".as_ptr(),
                    ffi::VERSION_METADATA,
                );
                if object.is_null() {
                    return;
                }
                let mut hook = new_hook();
                ffi::metadata_add_listener(
                    object,
                    &mut *hook,
                    &METADATA_EVENTS.0,
                    shared as *const Shared as *mut c_void,
                );
                self.metadata = Some((id, Proxy { object, _hook: hook, _ctx: None }));
            }
            Pending::Removed { id } => {
                if let Some(proxy) = self.nodes.remove(&id).or_else(|| self.clients.remove(&id)) {
                    (lib.proxy_destroy)(proxy.object);
                }
                if self.metadata.as_ref().is_some_and(|(meta_id, _)| *meta_id == id) {
                    if let Some((_, proxy)) = self.metadata.take() {
                        (lib.proxy_destroy)(proxy.object);
                    }
                }
            }
        }
    }
}

/// Tears a session down in order: the proxies, the registry, the core, the context. The thread loop must be locked.
///
/// # Safety
/// As [`Session::connect`]; the session is not used afterwards.
unsafe fn teardown(lib: &Library, session: Session) {
    let Session { context, core, registry, _core_hook, _registry_hook, nodes, clients, metadata } = session;
    for (_, proxy) in nodes.into_iter().chain(clients) {
        (lib.proxy_destroy)(proxy.object);
    }
    if let Some((_, proxy)) = metadata {
        (lib.proxy_destroy)(proxy.object);
    }
    (lib.proxy_destroy)(registry);
    (lib.core_disconnect)(core);
    (lib.context_destroy)(context);
    // The hooks go last: their proxies and the core are gone now.
    drop((_core_hook, _registry_hook));
}

/// The directory where the socket is, and the socket's name (`PIPEWIRE_RUNTIME_DIR` or `XDG_RUNTIME_DIR`, `PIPEWIRE_REMOTE` or
/// `pipewire-0`).
fn socket_path() -> Option<PathBuf> {
    let dir = std::env::var_os("PIPEWIRE_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))?;
    let name = std::env::var_os("PIPEWIRE_REMOTE").filter(|v| !v.is_empty()).unwrap_or_else(|| "pipewire-0".into());
    Some(PathBuf::from(dir).join(name))
}

/// An inotify watch of the runtime directory; `None` when there is no such directory or no inotify.
fn watch_runtime_dir() -> Option<OwnedFd> {
    let socket = socket_path()?;
    let dir = socket.parent()?.to_path_buf();
    let dir = CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: inotify_init1 takes flags and returns a descriptor or -1.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    // SAFETY: `fd` is ours; `dir` is a NUL-terminated path.
    let mask = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_ATTRIB;
    if unsafe { libc::inotify_add_watch(fd, dir.as_ptr(), mask) } < 0 {
        // SAFETY: `fd` is a descriptor this function made and nothing else holds.
        unsafe { libc::close(fd) };
        return None;
    }
    // SAFETY: `fd` is a new descriptor that nothing else owns.
    Some(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Drains the inotify records; true when there were any.
fn drain_inotify(fd: &OwnedFd) -> bool {
    let mut buf = [0u8; 4096];
    let mut any = false;
    loop {
        // SAFETY: the buffer is valid for its length; the descriptor is ours and non-blocking.
        let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            return any;
        }
        any = true;
    }
}

/// Whether the socket path exists (a socket that is there may still refuse).
fn socket_exists() -> bool {
    socket_path().is_some_and(|path| path.exists())
}

/// Publishes the listing when it changed since the last publication.
fn publish(shared: &Shared, published: &mut Listing) {
    let listing = shared.model().listing();
    if listing != *published {
        *published = listing.clone();
        *shared.published.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = listing.clone();
        let mut listeners = shared.listeners.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        listeners.retain(|listener| listener.send(listing.clone()).is_ok());
    }
}

/// The thread's body. Ends when `stop` becomes readable.
fn run(library: String, shared: Arc<Shared>, stop: c_int) {
    let lib = match Library::open(&library) {
        Ok(lib) => lib,
        Err(error) => {
            let message = error.to_string();
            crate::logged_eprintln!("warning[W0026]: kachel/audio cannot load libpipewire: {message}");
            *shared.open_error.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(message);
            return;
        }
    };
    // SAFETY: the library is loaded and its functions have the signatures of `ffi`. The thread loop is locked for every
    // call into the context and the proxies, and the callbacks take only the model's lock.
    unsafe {
        // Nothing of PipeWire writes to the shell's stderr: its log is set to none (the warnings of Kachel say what failed).
        (lib.log_set_level)(0);
        (lib.init)(null_mut(), null_mut());
        let name = CString::new(THREAD_NAME).expect("no NUL in the name");
        let thread_loop = (lib.thread_loop_new)(name.as_ptr(), null());
        if thread_loop.is_null() || (lib.thread_loop_start)(thread_loop) < 0 {
            crate::logged_eprintln!("warning[W0026]: kachel/audio cannot start its thread loop");
            return;
        }
        let inotify = watch_runtime_dir();
        let mut session: Option<Session> = None;
        let mut connected_at = Instant::now();
        let mut tries = Tries::round(connected_at);
        let mut published = Listing::default();
        loop {
            // Before the connecting: a change of the directory that came before the loss is then not forgotten.
            if shared.lost.swap(false, Ordering::SeqCst) {
                if let Some(old) = session.take() {
                    (lib.thread_loop_lock)(thread_loop);
                    teardown(&lib, old);
                    (lib.thread_loop_unlock)(thread_loop);
                }
                shared.apply(Event::Disconnected);
                // The ids of the lost connection mean nothing in the next one.
                shared.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clear();
                let now = Instant::now();
                if now.duration_since(connected_at) >= HELD {
                    tries = Tries::round(now);
                } else if tries.due.is_none() {
                    tries.again(now);
                }
            }
            // Without a socket nothing is tried: its coming changes the directory.
            if session.is_none() && tries.take(Instant::now()) && socket_exists() {
                (lib.thread_loop_lock)(thread_loop);
                session = Session::connect(&lib, thread_loop, &shared);
                (lib.thread_loop_unlock)(thread_loop);
                connected_at = Instant::now();
                if session.is_none() {
                    tries.again(connected_at);
                }
            }
            let work: Vec<Pending> =
                std::mem::take(&mut *shared.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
            if let Some(current) = session.as_mut() {
                if !work.is_empty() {
                    (lib.thread_loop_lock)(thread_loop);
                    for item in work {
                        current.bind(&lib, &shared, item);
                    }
                    (lib.thread_loop_unlock)(thread_loop);
                }
            }
            publish(&shared, &mut published);

            let mut fds = vec![
                libc::pollfd { fd: stop, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: shared.wake.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            ];
            if let Some(fd) = &inotify {
                fds.push(libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            }
            let timeout = if session.is_none() { tries.timeout(Instant::now()) } else { -1 };
            // SAFETY: `fds` is a valid array of pollfd; -1 waits without a timeout.
            let ready = libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout);
            if ready < 0 {
                continue;
            }
            if fds[0].revents != 0 {
                break;
            }
            if fds[1].revents != 0 {
                shared.drain_wake();
            }
            if let Some(fd) = &inotify {
                if drain_inotify(fd) {
                    tries = Tries::round(Instant::now());
                }
            }
        }
        if let Some(old) = session.take() {
            (lib.thread_loop_lock)(thread_loop);
            teardown(&lib, old);
            (lib.thread_loop_unlock)(thread_loop);
        }
        (lib.thread_loop_stop)(thread_loop);
        (lib.thread_loop_destroy)(thread_loop);
    }
}

/// The audio service of one run: opened at the first use (`ensure_started`), read with `listing`, ended by dropping it.
pub struct Audio {
    library: String,
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
}

struct Running {
    handle: JoinHandle<()>,
    stop: OwnedFd,
}

impl Audio {
    /// The service for libpipewire-0.3 (not started yet).
    pub fn new() -> std::io::Result<Audio> {
        Audio::with_library(ffi::LIBRARY)
    }

    /// The service for the library called `library`; the tests give a name that does not exist.
    pub fn with_library(library: &str) -> std::io::Result<Audio> {
        Ok(Audio { library: library.to_owned(), shared: Arc::new(Shared::new()?), running: Mutex::new(None) })
    }

    /// Starts the thread, once. Nothing happens on later calls.
    pub fn ensure_started(&self) -> std::io::Result<()> {
        let mut running = self.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if running.is_some() {
            return Ok(());
        }
        // SAFETY: eventfd takes two flags and an initial value; a negative result is an error, returned below.
        let raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `raw` is a new descriptor that nothing else owns.
        let stop = unsafe { OwnedFd::from_raw_fd(raw) };
        let (library, shared, stop_raw) = (self.library.clone(), self.shared.clone(), stop.as_raw_fd());
        let handle =
            std::thread::Builder::new().name(THREAD_NAME.into()).spawn(move || run(library, shared, stop_raw))?;
        *running = Some(Running { handle, stop });
        Ok(())
    }

    /// Adds a listener: it gets the listing as it is now at once, and each later change until its receiver is gone.
    pub fn listen(&self, sender: Sender<Listing>) {
        // The lock comes first: a change that `publish` sends after the read below reaches this listener.
        let mut listeners = self.shared.listeners.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = sender.send(self.listing());
        listeners.push(sender);
    }

    /// The listing as it is now: empty and not connected until PipeWire has answered.
    pub fn listing(&self) -> Listing {
        self.shared.published.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// Why the library could not be opened, once the thread has tried.
    pub fn open_error(&self) -> Option<String> {
        self.shared.open_error.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        let running = self.running.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
        if let Some(running) = running {
            let one: u64 = 1;
            // SAFETY: the buffer is eight bytes; the descriptor is ours and stays open until the join below.
            unsafe { libc::write(running.stop.as_raw_fd(), (&one as *const u64).cast(), 8) };
            let _ = running.handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_round_of_tries_has_growing_pauses_and_ends() {
        let start = Instant::now();
        let mut tries = Tries::round(start);
        let mut now = start;
        let mut at = Vec::new();
        while let Some(due) = tries.due {
            assert!(due == now || !tries.take(now), "not before it is due");
            now = due;
            assert!(tries.take(now));
            at.push(now.duration_since(start).as_millis());
            tries.again(now);
        }
        assert_eq!(at, [0, 100, 300, 700, 1500, 3100, 6300]);
        assert_eq!(tries.timeout(now), -1);
    }

    #[test]
    fn a_try_is_taken_once() {
        let now = Instant::now();
        let mut tries = Tries::round(now);
        assert!(tries.take(now));
        assert!(!tries.take(now));
    }

    /// The listings that a channel holds after one dispatch of an event loop (a channel buffers them until then).
    fn received(channel: calloop::channel::Channel<Listing>) -> Vec<Listing> {
        let mut event_loop: calloop::EventLoop<Vec<Listing>> = calloop::EventLoop::try_new().unwrap();
        event_loop
            .handle()
            .insert_source(channel, |event, _, out| {
                if let calloop::channel::Event::Msg(listing) = event {
                    out.push(listing);
                }
            })
            .unwrap();
        let mut out = Vec::new();
        event_loop.dispatch(Some(Duration::from_millis(20)), &mut out).unwrap();
        out
    }

    #[test]
    fn a_listener_gets_the_current_listing_at_once() {
        let audio = Audio::with_library("no-such-library-kachel").unwrap();
        let (sender, channel) = calloop::channel::channel::<Listing>();
        audio.listen(sender);
        assert_eq!(received(channel), vec![Listing::default()]);
    }

    #[test]
    fn a_change_goes_to_every_listener_and_a_listener_that_is_gone_is_dropped() {
        let shared = Shared::new().unwrap();
        let (kept, kept_channel) = calloop::channel::channel::<Listing>();
        let (gone, gone_channel) = calloop::channel::channel::<Listing>();
        shared.listeners.lock().unwrap().push(kept);
        shared.listeners.lock().unwrap().push(gone);
        drop(gone_channel);
        shared.apply(Event::Connected);
        let mut published = Listing::default();
        publish(&shared, &mut published);
        assert_eq!(shared.listeners.lock().unwrap().len(), 1, "the listener whose receiver is gone is forgotten");
        let got = received(kept_channel);
        assert_eq!(got.len(), 1);
        assert!(got[0].connected);
    }
}
