//! The thread of `kachel/audio` (ADR 0113, #287). One thread, `kachel-audio`, owns the connection, the proxies and the waiting.
//! PipeWire has its own thread loop: its callbacks change the model, queue the binding of new nodes and wake this thread, and
//! do nothing else. This thread binds, destroys and publishes; it waits in `poll` on a stop eventfd, a wake eventfd and an
//! inotify watch of the runtime directory (for the socket). At rest it does not wake at all.
//!
//! Failures: a library that cannot be opened gives one W0026 warning and no retry. A lost connection (a core error with -EPIPE)
//! empties the listing and tears everything down in order. A change of the runtime directory starts a new round of tries, and
//! so does a lost connection, because the socket of systemd's `pipewire.socket` stays when PipeWire is restarted. A round
//! has a few tries with growing pauses ([`Tries`]) and then ends: without PipeWire the thread does not wake either.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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

use super::capture::{self, Readers, Spectrum, SpectrumFrame};
use super::ffi::{
    self, ClientEvents, ClientInfo, CoreEvents, DeviceEvents, DeviceInfo, Library, MetadataEvents, NodeEvents,
    NodeInfo, RegistryEvents, SpaDict, SpaHook, SpaParamInfo, SpaPod,
};
use super::model::{check_route, CurrentRoute, EnumRoute, Event, Listing, Model, Plug, Profile, Route, Want};
use super::pod;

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
        self.due.map_or(-1, |due| until(due, now))
    }
}

/// The milliseconds from `now` to `due`, rounded up; zero when it is due.
fn until(due: Instant, now: Instant) -> c_int {
    due.saturating_duration_since(now).as_millis() as c_int + 1
}

/// The smaller of two `poll` timeouts, where -1 means none.
fn shorter(a: c_int, b: c_int) -> c_int {
    match (a, b) {
        (-1, b) => b,
        (a, -1) => a,
        (a, b) => a.min(b),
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
    /// The params of the devices that are enumerated under way (see [`Enums`]).
    enums: Mutex<Enums>,
    /// The owners that listen (`listen`): each change is sent to all of them, and one whose receiver is gone is dropped.
    listeners: Mutex<Vec<Sender<Listing>>>,
    /// Set by a core error that ends the connection; the thread takes it.
    lost: AtomicBool,
    /// The sequence number that the core returned for the first sync (PipeWire chooses it); its `done` marks the connection up.
    sync_seq: AtomicI32,
    /// The sequence number of the sync after the last sets; its `done` clears `under_way`.
    set_seq: AtomicI32,
    /// Set while the sets of the last round are not answered yet: the thread sends nothing new until then.
    under_way: AtomicBool,
    /// Whether the `default` metadata is bound: the defaults can only be set then.
    has_metadata: AtomicBool,
    /// The readers of the spectrum (see `capture`); the loop reads them and starts or stops the stream.
    spectrum: Mutex<Readers>,
    /// Why the library could not be opened (kept for the owner and its tests).
    open_error: Mutex<Option<String>>,
    /// An eventfd that the callbacks write to wake the thread.
    wake: OwnedFd,
}

/// The params of a device that the thread reads (ADR 0113, #330): its profiles, active profile, routes and current routes, each
/// read as a whole. A refresh enumerates the changed ones of one device and ends with a sync; its answers are the `param` events
/// that come for the device before that sync's `done`. The client library gives its answers other sequence numbers than the
/// ones it was asked with, so an answer belongs to the one refresh that is in flight for its device, and there is only one per
/// device: a newer change of a device is kept and read when the refresh is done.
#[derive(Default)]
struct Enums {
    /// Per device: the refresh under way.
    in_flight: HashMap<u32, Refresh>,
    /// Per sync: the device whose refresh it ends.
    by_sync: HashMap<i32, u32>,
    /// The devices whose params changed during their refresh: checked again when that refresh is done.
    again: HashSet<u32>,
}

/// The params of each device that must be read again. Every info of a device updates the flags last seen for its params, and a
/// param whose flags differ from those is read: so a change that came during a refresh is kept, even when the next one changes
/// the flags back (SERIAL is a toggle). Pure, so that it is tested without PipeWire (ADR 0113, #330).
#[derive(Default)]
struct ParamChanges {
    /// Per device: the flags of each param as the last info said them.
    seen: HashMap<u32, HashMap<u32, u32>>,
    /// Per device: the readable params whose flags changed since they were last read.
    to_read: HashMap<u32, BTreeSet<u32>>,
}

impl ParamChanges {
    /// An info of a device with the flags of its params: a readable param of `params` whose flags differ from the last seen is
    /// to be read.
    fn seen(&mut self, device: u32, flags: &[(u32, u32)], params: &[u32]) {
        let last = self.seen.entry(device).or_default();
        for &(param, flag) in flags.iter().filter(|(param, _)| params.contains(param)) {
            let changed = last.get(&param) != Some(&flag);
            last.insert(param, flag);
            if changed && flag & ffi::PARAM_INFO_READ != 0 {
                self.to_read.entry(device).or_default().insert(param);
            }
        }
    }

    /// The params to read for a device now, in order; they are no longer to be read.
    fn take(&mut self, device: u32) -> Vec<u32> {
        self.to_read.remove(&device).map(|params| params.into_iter().collect()).unwrap_or_default()
    }

    /// The device is gone: nothing of it is seen or to be read.
    fn forget(&mut self, device: u32) {
        self.seen.remove(&device);
        self.to_read.remove(&device);
    }
}

/// Notes an info of a device in `changes`, also while a refresh of the device runs (`refreshing`): a change that came then is
/// read after the refresh. Returns whether the params are to be read now.
fn note_info(changes: &mut ParamChanges, device: u32, flags: &[(u32, u32)], refreshing: bool) -> bool {
    changes.seen(device, flags, &DEVICE_PARAMS);
    !refreshing
}

/// A refresh of a device's params: the device, the params it enumerates, the sync that ends it, and the answers so far (param
/// id, POD bytes).
struct Refresh {
    device: u32,
    params: Vec<u32>,
    sync: i32,
    answers: Vec<(u32, Vec<u8>)>,
}

/// The params that a device's listing is made of, in the order of their events.
const DEVICE_PARAMS: [u32; 4] = [ffi::PARAM_ENUM_PROFILE, ffi::PARAM_PROFILE, ffi::PARAM_ENUM_ROUTE, ffi::PARAM_ROUTE];

/// Work that a callback queues for the thread.
#[derive(Debug, Clone, PartialEq)]
enum Pending {
    /// A device's info said its params changed: the params and their flags now. The thread enumerates those that changed.
    Params {
        id: u32,
        flags: Vec<(u32, u32)>,
    },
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
    /// The device of a node (its `device.id`): its routes are bound, so that a volume can be set on them.
    Device {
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
            enums: Mutex::new(Enums::default()),
            lost: AtomicBool::new(false),
            sync_seq: AtomicI32::new(0),
            set_seq: AtomicI32::new(0),
            under_way: AtomicBool::new(false),
            has_metadata: AtomicBool::new(false),
            spectrum: Mutex::new(Readers::default()),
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

    fn enums(&self) -> MutexGuard<'_, Enums> {
        self.enums.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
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
static DEVICE_EVENTS: Table<DeviceEvents> =
    Table(DeviceEvents { version: 0, info: Some(device_info), param: Some(device_param) });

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
        } else if seq != 0 && seq == shared_of(data).set_seq.load(Ordering::SeqCst) {
            shared_of(data).under_way.store(false, Ordering::SeqCst);
            shared_of(data).wake();
        } else {
            // The guard is released before the refresh is finished, which takes the lock again.
            let ended = {
                let mut enums = shared_of(data).enums();
                let device = enums.by_sync.remove(&seq);
                device.and_then(|device| {
                    let refresh = enums.in_flight.remove(&device)?;
                    Some((refresh, enums.again.remove(&device)))
                })
            };
            if let Some((refresh, again)) = ended {
                finish_refresh(shared_of(data), refresh, again);
            }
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
            "PipeWire:Interface:Link" => {
                // A link's global has its two nodes in its properties; nothing else is needed from it.
                let node = |key: &str| get(key).and_then(|value| value.parse().ok());
                let (Some(output), Some(input)) = (node("link.output.node"), node("link.input.node")) else {
                    return;
                };
                shared.apply(Event::Link { id, output, input });
            }
            "PipeWire:Interface:Device" if get("media.class") == Some("Audio/Device") => {
                shared.queue(Pending::Device { id });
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
        let props = dict_props((*info).props);
        if let Some(device) = props.iter().find(|(key, _)| key == "device.id").and_then(|(_, value)| value.parse().ok())
        {
            shared.queue(Pending::Device { id: device });
        }
        shared.apply(Event::Info { id: ctx.id, props });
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

/// The info of a device: its properties, and (when its params changed) the params with their flags, which the thread reads.
unsafe extern "C" fn device_info(data: *mut c_void, info: *const DeviceInfo) {
    guarded(|| {
        if info.is_null() {
            return;
        }
        let ctx = &*(data as *const NodeCtx);
        let shared = &*ctx.shared;
        let info = &*info;
        // The properties are sent only when they changed (an info of the params alone has an empty dictionary).
        if info.change_mask & ffi::DEVICE_CHANGE_PROPS != 0 && !info.props.is_null() {
            shared.apply(Event::DeviceInfo { id: ctx.id, props: dict_props(info.props) });
        }
        if info.change_mask & ffi::DEVICE_CHANGE_PARAMS != 0 && !info.params.is_null() {
            let params: &[SpaParamInfo] = std::slice::from_raw_parts(info.params, info.n_params as usize);
            let flags = params.iter().map(|param| (param.id, param.flags)).collect();
            shared.queue(Pending::Params { id: ctx.id, flags });
        }
        shared.wake();
    });
}

/// An answer to an enumeration of a device's params: kept by the refresh under way for the device, dropped otherwise.
unsafe extern "C" fn device_param(
    data: *mut c_void,
    _seq: c_int,
    param_id: u32,
    _index: u32,
    _next: u32,
    param: *const SpaPod,
) {
    guarded(|| {
        if param.is_null() {
            return;
        }
        let size = (*param).size as usize;
        if size > MAX_POD {
            return;
        }
        let bytes = std::slice::from_raw_parts(param.cast::<u8>(), 8 + size).to_vec();
        let ctx = &*(data as *const NodeCtx);
        // An answer with no refresh under way for its device is late: it is dropped.
        if let Some(refresh) = (&*ctx.shared).enums().in_flight.get_mut(&ctx.id) {
            refresh.answers.push((param_id, bytes));
        }
    });
}

/// The end of a refresh: the answers of each of its params replace what the model had for them. A param whose enumeration
/// has no answers (a card that is off has no Route) gets an empty list. A change that came meanwhile is read again, as a
/// queued work of the thread.
fn finish_refresh(shared: &Shared, refresh: Refresh, again: bool) {
    let events: Vec<Event> =
        refresh.params.iter().filter_map(|&param| device_event(refresh.device, param, &refresh.answers)).collect();
    for event in events {
        shared.apply(event);
    }
    if again {
        // No flags: the device's changes are checked again, with the ones that were kept since.
        shared.queue(Pending::Params { id: refresh.device, flags: Vec::new() });
    }
    shared.wake();
}

/// The model event of one enumerated param of a device, from its answers (the objects of its param id); `None` when the
/// param is not one of the four.
fn device_event(device: u32, param: u32, answers: &[(u32, Vec<u8>)]) -> Option<Event> {
    let objects = || answers.iter().filter(move |(id, _)| *id == param).map(|(_, bytes)| bytes.as_slice());
    match param {
        ffi::PARAM_ENUM_PROFILE => {
            Some(Event::Profiles { device, profiles: objects().filter_map(parse_profile).collect() })
        }
        ffi::PARAM_PROFILE => Some(Event::ActiveProfile { device, index: objects().find_map(parse_profile_index) }),
        ffi::PARAM_ENUM_ROUTE => {
            Some(Event::EnumRoutes { device, routes: objects().filter_map(parse_enum_route).collect() })
        }
        ffi::PARAM_ROUTE => Some(Event::Routes {
            device,
            routes: objects()
                .filter_map(parse_route)
                .map(|route| CurrentRoute { index: route.index, device: route.profile_device })
                .collect(),
        }),
        _ => None,
    }
}

/// The index of a Profile param (the active profile); `None` for anything else.
fn parse_profile_index(bytes: &[u8]) -> Option<u32> {
    let (value, _) = pod::split(bytes)?;
    let object = pod::object(value)?;
    if object.kind != pod::OBJECT_PARAM_PROFILE {
        return None;
    }
    u32::try_from(pod::int(object_prop(&object, pod::PROFILE_INDEX)?)?).ok()
}

/// A profile of an EnumProfile param: its index and name are needed, its title is the description (else the name), and it
/// is available unless PipeWire says `no`. `None` for anything else.
fn parse_profile(bytes: &[u8]) -> Option<Profile> {
    let (value, _) = pod::split(bytes)?;
    let object = pod::object(value)?;
    if object.kind != pod::OBJECT_PARAM_PROFILE {
        return None;
    }
    let index = u32::try_from(pod::int(object_prop(&object, pod::PROFILE_INDEX)?)?).ok()?;
    let name = pod::string(object_prop(&object, pod::PROFILE_NAME)?)?;
    let title = object_prop(&object, pod::PROFILE_DESCRIPTION).and_then(pod::string).filter(|t| !t.is_empty());
    let available = object_prop(&object, pod::PROFILE_AVAILABLE).and_then(pod::id) != Some(AVAILABLE_NO);
    Some(Profile { index, title: title.unwrap_or_else(|| name.clone()), name, available })
}

/// `SPA_PARAM_AVAILABILITY_no`.
const AVAILABLE_NO: u32 = 1;
/// `SPA_PARAM_AVAILABILITY_yes`.
const AVAILABLE_YES: u32 = 2;
/// `SPA_DIRECTION_OUTPUT`.
const DIRECTION_OUTPUT: u32 = 1;

/// A route of an EnumRoute param. Its index, name and direction are needed; without devices it belongs to none, without
/// profiles it is for every profile. `None` for anything else.
fn parse_enum_route(bytes: &[u8]) -> Option<EnumRoute> {
    let (value, _) = pod::split(bytes)?;
    let object = pod::object(value)?;
    if object.kind != pod::OBJECT_PARAM_ROUTE {
        return None;
    }
    let index = u32::try_from(pod::int(object_prop(&object, pod::ROUTE_INDEX)?)?).ok()?;
    let output = pod::id(object_prop(&object, pod::ROUTE_DIRECTION)?)? == DIRECTION_OUTPUT;
    let name = pod::string(object_prop(&object, pod::ROUTE_NAME)?)?;
    let title = object_prop(&object, pod::ROUTE_DESCRIPTION).and_then(pod::string).filter(|t| !t.is_empty());
    let plug = match object_prop(&object, pod::ROUTE_AVAILABLE).and_then(pod::id) {
        Some(AVAILABLE_YES) => Plug::Plugged,
        Some(AVAILABLE_NO) => Plug::Unplugged,
        _ => Plug::Unknown,
    };
    let numbers = |key: u32| {
        object_prop(&object, key)
            .and_then(pod::ints)
            .map(|v| v.into_iter().filter_map(|n| u32::try_from(n).ok()).collect::<Vec<u32>>())
    };
    Some(EnumRoute {
        index,
        title: title.unwrap_or_else(|| name.clone()),
        name,
        output,
        plug,
        devices: numbers(pod::ROUTE_DEVICES).unwrap_or_default(),
        profiles: numbers(pod::ROUTE_PROFILES),
    })
}

/// The value of the property `key` of an object.
fn object_prop<'a>(object: &pod::Object<'a>, key: u32) -> Option<pod::Pod<'a>> {
    object.props.iter().find(|prop| prop.key == key).map(|prop| prop.value)
}

/// A Route param as the events give it: its index, and the card profile device it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RouteParam {
    index: u32,
    profile_device: u32,
}

/// The index and the profile device of a Route param (`SPA_TYPE_OBJECT_ParamRoute`); `None` for anything else, or for a
/// value that is not a non-negative Int.
fn parse_route(bytes: &[u8]) -> Option<RouteParam> {
    let (value, _) = pod::split(bytes)?;
    let object = pod::object(value)?;
    if object.kind != pod::OBJECT_PARAM_ROUTE {
        return None;
    }
    let int = |key: u32| -> Option<u32> {
        let prop = object.props.iter().find(|prop| prop.key == key)?;
        if prop.value.kind != pod::TYPE_INT {
            return None;
        }
        let raw = i32::from_le_bytes(prop.value.body.get(0..4)?.try_into().ok()?);
        u32::try_from(raw).ok()
    };
    Some(RouteParam { index: int(pod::ROUTE_INDEX)?, profile_device: int(pod::ROUTE_DEVICE)? })
}

unsafe extern "C" fn metadata_property(
    data: *mut c_void,
    subject: u32,
    key: *const c_char,
    _kind: *const c_char,
    value: *const c_char,
) -> c_int {
    guarded(|| {
        if key.is_null() {
            return;
        }
        let key = CStr::from_ptr(key).to_string_lossy().into_owned();
        let value = (!value.is_null()).then(|| CStr::from_ptr(value).to_string_lossy().into_owned());
        let shared = shared_of(data);
        // The global subject holds the defaults; a stream's subject holds its target (ADR 0113, #330).
        if subject == 0 && key.starts_with("default.audio.") {
            shared.apply(Event::Default { key, value });
        } else if subject != 0 && (key == "target.object" || key == "target.node") {
            shared.apply(Event::Target { subject, key, value });
        } else {
            return;
        }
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
    devices: HashMap<u32, Proxy>,
    metadata: Option<(u32, Proxy)>,
    /// The params of each device that must be read again, from the flags of every info (see [`ParamChanges`]).
    changes: ParamChanges,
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
            devices: HashMap::new(),
            metadata: None,
            changes: ParamChanges::default(),
        })
    }

    /// Reads the params of a device whose flags changed since they were last read (readable ones only): one enumeration each,
    /// then one sync whose `done` ends the refresh. While a refresh of the device is under way the flags are kept for after it.
    /// The thread loop must be locked.
    ///
    /// # Safety
    /// As [`Session::connect`].
    unsafe fn enumerate(&mut self, shared: &Shared, id: u32, flags: &[(u32, u32)]) {
        if !self.devices.contains_key(&id) {
            return;
        }
        if !note_info(&mut self.changes, id, flags, shared.enums().in_flight.contains_key(&id)) {
            // Read when the refresh under way is done: its changes are kept in `changes` until then.
            shared.enums().again.insert(id);
            return;
        }
        self.read_changed(shared, id);
    }

    /// Starts the refresh of the params of a device that changed (and are not read yet).
    unsafe fn read_changed(&mut self, shared: &Shared, id: u32) {
        let Some(proxy) = self.devices.get(&id) else {
            return;
        };
        let object = proxy.object;
        let wanted = self.changes.take(id);
        if wanted.is_empty() {
            return;
        }
        {
            shared
                .enums()
                .in_flight
                .insert(id, Refresh { device: id, params: wanted.clone(), sync: 0, answers: Vec::new() });
            for &param in &wanted {
                ffi::device_enum_params(object, 0, param, 0, u32::MAX, null());
            }
            let sync = ffi::core_sync(self.core, ffi::ID_CORE, 0);
            let mut enums = shared.enums();
            if let Some(refresh) = enums.in_flight.get_mut(&id) {
                refresh.sync = sync;
            }
            enums.by_sync.insert(sync, id);
        }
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
            Pending::Device { id } => {
                if self.devices.contains_key(&id) {
                    return;
                }
                let object =
                    ffi::registry_bind(self.registry, id, c"PipeWire:Interface:Device".as_ptr(), ffi::VERSION_DEVICE);
                if object.is_null() {
                    return;
                }
                let ctx = Box::new(NodeCtx { shared: shared as *const Shared, id });
                let mut hook = new_hook();
                let ctx_ptr = &*ctx as *const NodeCtx as *mut c_void;
                ffi::device_add_listener(object, &mut *hook, &DEVICE_EVENTS.0, ctx_ptr);
                self.devices.insert(id, Proxy { object, _hook: hook, _ctx: Some(ctx) });
            }
            Pending::Params { id, flags } => {
                self.enumerate(shared, id, &flags);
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
                shared.has_metadata.store(true, Ordering::SeqCst);
            }
            Pending::Removed { id } => {
                self.changes.forget(id);
                {
                    let mut enums = shared.enums();
                    enums.in_flight.remove(&id);
                    enums.again.remove(&id);
                    enums.by_sync.retain(|_, device| *device != id);
                }
                let gone =
                    self.nodes.remove(&id).or_else(|| self.clients.remove(&id)).or_else(|| self.devices.remove(&id));
                if let Some(proxy) = gone {
                    (lib.proxy_destroy)(proxy.object);
                }
                if self.metadata.as_ref().is_some_and(|(meta_id, _)| *meta_id == id) {
                    if let Some((_, proxy)) = self.metadata.take() {
                        (lib.proxy_destroy)(proxy.object);
                    }
                    shared.has_metadata.store(false, Ordering::SeqCst);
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
    let Session { context, core, registry, _core_hook, _registry_hook, nodes, clients, devices, metadata, .. } =
        session;
    for (_, proxy) in nodes.into_iter().chain(clients).chain(devices) {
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

/// Publishes the listing when it changed since the last publication. The listeners' lock is taken first and held to the end, so
/// that a call of `listen` and this thread cannot overtake each other. The order of the locks is always the same: listeners,
/// then the model, then the published listing; a callback takes only the model.
fn publish(shared: &Shared) {
    let mut listeners = shared.listeners.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let listing = shared.model().listing(Instant::now());
    let mut published = shared.published.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if listing != *published {
        *published = listing.clone();
        listeners.retain(|listener| listener.send(listing.clone()).is_ok());
    }
}

/// The sets that the unsent wanted values make, as PipeWire takes them. The volume and the mute of one node are one Props
/// object. A node whose route is on a device that is bound is set through that route; any other node is set on itself. The
/// defaults are properties of the metadata.
fn plan(model: &Model, unsent: &[Want], device_bound: impl Fn(u32) -> bool) -> Vec<Send> {
    let mut sends = Vec::new();
    let mut nodes: BTreeMap<u32, NodeSet> = BTreeMap::new();
    for want in unsent {
        match want {
            Want::Volume { id, volume } => {
                // The channels of a node are made once, from the volume and the balance together (see below).
                let entry = nodes.entry(*id).or_default();
                entry.wants.push(want.clone());
                entry.volume = Some(volume * volume * volume);
            }
            Want::Mute { id, muted } => {
                let entry = nodes.entry(*id).or_default();
                entry.wants.push(want.clone());
                entry.props.push((pod::PROP_MUTE, pod::build_bool(*muted)));
            }
            Want::Default { input, name } => {
                let key = if *input { "default.configured.audio.source" } else { "default.configured.audio.sink" };
                let value = serde_json::json!({ "name": name }).to_string();
                sends.push(Send { wants: vec![want.clone()], destination: Destination::Property { key, value } });
            }
            Want::StreamDevice { stream, device } => {
                // The device is named by its object serial; None removes the target of the stream.
                let object = match device {
                    Some(device) => match model.serial_of(*device) {
                        Some(serial) => Some(serial),
                        None => continue,
                    },
                    None => None,
                };
                sends.push(Send {
                    wants: vec![want.clone()],
                    destination: Destination::Target { subject: *stream, object },
                });
            }
            Want::Balance { device, .. } => {
                // The balance is the channel volumes of the device, made with its volume (see below).
                let entry = nodes.entry(*device).or_default();
                entry.wants.push(want.clone());
                entry.balance = true;
            }
            Want::Profile { card, profile } => {
                if device_bound(*card) {
                    let pod = pod::build_profile_set(*profile as i32, true);
                    sends.push(Send {
                        wants: vec![want.clone()],
                        destination: Destination::Profile { card: *card, pod },
                    });
                }
            }
            Want::Port { device, port } => {
                // A port is a Route of its card, on the card profile device of the node.
                if let Some((card, profile)) = model.card_and_profile_of(*device) {
                    if device_bound(card) {
                        let pod = pod::build_route_set(*port as i32, profile as i32, true);
                        sends.push(Send {
                            wants: vec![want.clone()],
                            destination: Destination::Route { device: card, pod },
                        });
                    }
                }
            }
        }
    }
    for (id, NodeSet { wants, mut props, volume, balance }) in nodes {
        // One set of channel volumes for a volume and a balance, wanted or sent, together (ADR 0113, #330).
        if volume.is_some() || balance {
            match model.target_channels(id) {
                Some(channels) => props.insert(0, (pod::PROP_CHANNEL_VOLUMES, pod::build_float_array(&channels))),
                None => {
                    if let Some(target) = volume {
                        props.insert(0, (pod::PROP_VOLUME, pod::build_float(target as f32)));
                    }
                }
            }
        }
        let object = pod::build_object(pod::OBJECT_PROPS, 2, &props);
        let destination = match (model.route_of(id), model.profile_device_of(id)) {
            (Some((device, index)), Some(profile)) if device_bound(device) => {
                Destination::Route { device, pod: pod::build_route(index as i32, profile as i32, object, true) }
            }
            _ => Destination::Node { id, pod: object },
        };
        sends.push(Send { wants, destination });
    }
    sends
}

/// The wanted values of one node, and the Props that they make.
#[derive(Default)]
struct NodeSet {
    wants: Vec<Want>,
    props: Vec<(u32, Vec<u8>)>,
    /// The wanted linear volume of the node, if one waits.
    volume: Option<f64>,
    /// Whether a balance waits.
    balance: bool,
}

/// One call to PipeWire: the wanted values that it sends, and where it goes.
#[derive(Debug, Clone, PartialEq)]
struct Send {
    wants: Vec<Want>,
    destination: Destination,
}

/// Where a send goes, with its POD bytes (or the strings of a property).
#[derive(Debug, Clone, PartialEq)]
enum Destination {
    /// The Props of a node, set on the node's proxy.
    Node { id: u32, pod: Vec<u8> },
    /// The Route of a device, set on the device's proxy.
    Route { device: u32, pod: Vec<u8> },
    /// The Profile of a card, set on the card's proxy.
    Profile { card: u32, pod: Vec<u8> },
    /// The target of a stream in the `default` metadata: its `target.object` as the serial of the device, or both keys removed.
    Target { subject: u32, object: Option<u32> },
    /// A key of the `default` metadata, set on the metadata's proxy.
    Property { key: &'static str, value: String },
}

/// Sets (or, for None, removes) a key of a stream's subject in the `default` metadata. A serial is a `Spa:Id`.
fn metadata_target(metadata: *mut c_void, subject: u32, key: &CStr, value: Option<&str>) {
    let value = value.and_then(|value| CString::new(value).ok());
    let kind = c"Spa:Id";
    let value_ptr = value.as_ref().map_or(std::ptr::null(), |value| value.as_ptr());
    unsafe { ffi::metadata_set_property(metadata, subject, key.as_ptr(), kind.as_ptr(), value_ptr) };
}

/// The bytes of a POD in a buffer of 8-byte words, so that the pointer is aligned for a `SpaPod`.
fn aligned_words(bytes: &[u8]) -> Vec<u64> {
    let mut words = vec![0u64; bytes.len().div_ceil(8)];
    // SAFETY: `words` has room for `bytes.len()` bytes; the two ranges do not overlap.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), words.as_mut_ptr().cast::<u8>(), bytes.len()) };
    words
}

/// Sends the unsent wanted values and marks each one as sent at `now`, then syncs the core: the `done` of that sync ends the
/// wait ([`Shared::under_way`]). The thread loop must be locked.
///
/// # Safety
/// As [`Session::connect`].
unsafe fn send_unsent(session: &Session, shared: &Shared, now: Instant) {
    let sends = {
        let model = shared.model();
        plan(&model, &model.unsent(), |device| session.devices.contains_key(&device))
    };
    for send in sends {
        match &send.destination {
            Destination::Node { id, pod } => {
                if let Some(proxy) = session.nodes.get(id) {
                    let words = aligned_words(pod);
                    ffi::node_set_param(proxy.object, ffi::PARAM_PROPS, 0, words.as_ptr().cast::<SpaPod>());
                }
            }
            Destination::Route { device, pod } => {
                if let Some(proxy) = session.devices.get(device) {
                    let words = aligned_words(pod);
                    ffi::device_set_param(proxy.object, ffi::PARAM_ROUTE, 0, words.as_ptr().cast::<SpaPod>());
                }
            }
            Destination::Profile { card, pod } => {
                if let Some(proxy) = session.devices.get(card) {
                    let words = aligned_words(pod);
                    ffi::device_set_param(proxy.object, ffi::PARAM_PROFILE, 0, words.as_ptr().cast::<SpaPod>());
                }
            }
            Destination::Target { subject, object } => {
                if let Some((_, proxy)) = &session.metadata {
                    match object {
                        Some(serial) => {
                            metadata_target(proxy.object, *subject, c"target.object", Some(&serial.to_string()));
                        }
                        None => {
                            metadata_target(proxy.object, *subject, c"target.object", None);
                            metadata_target(proxy.object, *subject, c"target.node", None);
                        }
                    }
                }
            }
            Destination::Property { key, value } => {
                if let (Some((_, proxy)), Ok(key), Ok(value)) =
                    (&session.metadata, CString::new(*key), CString::new(value.as_str()))
                {
                    ffi::metadata_set_property(
                        proxy.object,
                        0,
                        key.as_ptr(),
                        c"Spa:String:JSON".as_ptr(),
                        value.as_ptr(),
                    );
                }
            }
        }
        let mut model = shared.model();
        for want in &send.wants {
            model.mark_sent(want, now);
        }
    }
    let seq = ffi::core_sync(session.core, ffi::ID_CORE, 0);
    shared.set_seq.store(seq, Ordering::SeqCst);
    shared.under_way.store(true, Ordering::SeqCst);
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
        let mut spectrum = Spectrum::default();
        let mut session: Option<Session> = None;
        let mut connected_at = Instant::now();
        let mut tries = Tries::round(connected_at);
        loop {
            // Before the connecting: a change of the directory that came before the loss is then not forgotten.
            if shared.lost.swap(false, Ordering::SeqCst) {
                if let Some(old) = session.take() {
                    (lib.thread_loop_lock)(thread_loop);
                    teardown(&lib, old);
                    (lib.thread_loop_unlock)(thread_loop);
                }
                shared.apply(Event::Disconnected);
                *shared.enums() = Enums::default();
                shared.under_way.store(false, Ordering::SeqCst);
                shared.has_metadata.store(false, Ordering::SeqCst);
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
            if let Some(current) = session.as_ref() {
                if !shared.under_way.load(Ordering::SeqCst) && !shared.model().unsent().is_empty() {
                    (lib.thread_loop_lock)(thread_loop);
                    send_unsent(current, &shared, Instant::now());
                    (lib.thread_loop_unlock)(thread_loop);
                }
            }
            shared.model().expire(Instant::now());
            publish(&shared);

            // The spectrum: the stream runs while a reader exists; its values are sent as they are due.
            (lib.thread_loop_lock)(thread_loop);
            let spectrum_wait = spectrum.tick(&lib, thread_loop, &shared.spectrum, session.is_some(), Instant::now());
            (lib.thread_loop_unlock)(thread_loop);
            let spectrum_timeout = capture::poll_millis(spectrum_wait);

            let mut fds = vec![
                libc::pollfd { fd: stop, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: shared.wake.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            ];
            if let Some(fd) = &inotify {
                fds.push(libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            }
            let now = Instant::now();
            let tries_timeout = if session.is_none() { tries.timeout(now) } else { -1 };
            let deadline_timeout = shared.model().next_deadline().map_or(-1, |due| until(due, now));
            let timeout = shorter(shorter(tries_timeout, deadline_timeout), spectrum_timeout);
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
        (lib.thread_loop_lock)(thread_loop);
        spectrum.stop();
        (lib.thread_loop_unlock)(thread_loop);
        (lib.thread_loop_stop)(thread_loop);
        (lib.thread_loop_destroy)(thread_loop);
    }
}

/// The connection and the id, in this order: the errors of a set on a missing device or stream.
fn target(listing: &Listing, id: u32) -> Result<(), String> {
    if !listing.connected {
        return Err("PipeWire is not connected".to_string());
    }
    if !listing.devices.iter().any(|d| d.id == id) && !listing.streams.iter().any(|s| s.id == id) {
        return Err(format!("there is no device or stream with the id {id}"));
    }
    Ok(())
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
    /// Sets the volume of a device or a stream (the number that `wpctl` shows, limited to 0 to 1.5), shown at once and sent to PipeWire.
    pub fn set_volume(&self, id: u32, volume: f64) -> Result<(), String> {
        self.want(|listing| {
            target(listing, id)?;
            if volume.is_nan() {
                return Err("the volume is not a number".to_string());
            }
            Ok(Want::Volume { id, volume: volume.clamp(0.0, 1.5) })
        })
    }

    /// Mutes or unmutes a device or a stream; shown at once and sent to PipeWire. The volume stays.
    pub fn set_muted(&self, id: u32, muted: bool) -> Result<(), String> {
        self.want(|listing| {
            target(listing, id)?;
            Ok(Want::Mute { id, muted })
        })
    }

    /// Sets the balance of a device (-1.0 left, 0.0 even, 1.0 right), after the checks of `check_route`; shown at once and sent
    /// as its channel volumes. A silent device or one without a left and a right channel is refused.
    pub fn set_balance(&self, device: u32, balance: f64) -> Result<(), String> {
        self.want(|listing| {
            // A balance outside -1..1 is limited, as in the fake (ADR 0113, #330); NaN stays and is refused by the check.
            let balance = balance.clamp(-1.0, 1.0);
            check_route(listing, &Route::Balance { device: i64::from(device), balance })?;
            Ok(Want::Balance { device, balance })
        })
    }

    /// Sets the device of a stream (`None` follows the default), after the checks of `check_route`; shown until the links say
    /// so (ADR 0113, #330).
    pub fn set_stream_device(&self, stream: u32, device: Option<u32>) -> Result<(), String> {
        self.want(|listing| {
            check_route(listing, &Route::StreamDevice { stream: i64::from(stream), device: device.map(i64::from) })?;
            Ok(Want::StreamDevice { stream, device })
        })
    }

    /// Sets the active profile of a card, after the checks of `check_route`; shown at once and sent to PipeWire. A headset's
    /// profile can be unavailable: it can still be chosen (ADR 0113, #330).
    pub fn set_profile(&self, card: u32, profile: u32) -> Result<(), String> {
        self.want(|listing| {
            check_route(listing, &Route::Profile { card: i64::from(card), profile: i64::from(profile) })?;
            Ok(Want::Profile { card, profile })
        })
    }

    /// Sets the port of a device (an output or a microphone), after the checks of `check_route`; shown at once and sent to
    /// PipeWire, as the route of its card.
    pub fn set_port(&self, device: u32, port: u32) -> Result<(), String> {
        self.want(|listing| {
            check_route(listing, &Route::Port { device: i64::from(device), port: i64::from(port) })?;
            Ok(Want::Port { device, port })
        })
    }

    /// Makes a device the default of its kind (an output or a microphone); a stream cannot be one.
    pub fn set_default(&self, id: u32) -> Result<(), String> {
        self.want(|listing| {
            target(listing, id)?;
            let Some(device) = listing.devices.iter().find(|d| d.id == id) else {
                return Err(format!("the stream {id} cannot be a default device"));
            };
            if !self.shared.has_metadata.load(Ordering::SeqCst) {
                return Err("PipeWire has no default devices".to_string());
            }
            Ok(Want::Default { input: device.input, name: device.name.clone() })
        })
    }

    /// Checks a set against the listing as it is now, records the wanted value under the model's lock, then publishes the
    /// listing and wakes the thread, which sends it.
    fn want(&self, check: impl FnOnce(&Listing) -> Result<Want, String>) -> Result<(), String> {
        {
            let mut model = self.shared.model();
            let want = check(&model.listing(Instant::now()))?;
            model.want(want);
        }
        publish(&self.shared);
        self.shared.wake();
        Ok(())
    }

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
        let listing = self.listing();
        // The listeners that are gone are dropped here too, as `publish` drops them. A live listener gets the same listing again.
        listeners.retain(|listener| listener.send(listing.clone()).is_ok());
        let _ = sender.send(listing);
        listeners.push(sender);
    }

    /// The listing as it is now: empty and not connected until PipeWire has answered.
    pub fn listing(&self) -> Listing {
        self.shared.published.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// Adds a reader of the spectrum: `bands` values, `rate` a second, sent to `sender` under the returned key. The stream of
    /// the default output runs while there is a reader (ADR 0113, #355). The thread must be started.
    pub fn spectrum_listen(&self, bands: usize, rate: u32, sender: Sender<SpectrumFrame>) -> u64 {
        let key = self.shared.spectrum.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).add(bands, rate, sender);
        self.shared.wake();
        key
    }

    /// Removes the reader `key`; the stream stops within the next turn of the loop, when it has no reader left.
    pub fn spectrum_unlisten(&self, key: u64) {
        self.shared.spectrum.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(key);
        self.shared.wake();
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
    use super::super::pod;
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
    fn a_listener_that_is_gone_is_dropped_by_the_next_listen() {
        let audio = Audio::with_library("no-such-library-kachel").unwrap();
        for _ in 0..3 {
            let (sender, channel) = calloop::channel::channel::<Listing>();
            drop(channel);
            audio.listen(sender);
        }
        assert_eq!(audio.shared.listeners.lock().unwrap().len(), 1, "only the last listener is kept");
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
        publish(&shared);
        assert_eq!(shared.listeners.lock().unwrap().len(), 1, "the listener whose receiver is gone is forgotten");
        let got = received(kept_channel);
        assert_eq!(got.len(), 1);
        assert!(got[0].connected);
    }

    #[test]
    fn a_route_param_gives_its_index_and_its_profile_device() {
        let props = super::super::pod::build_object(
            super::super::pod::OBJECT_PROPS,
            2,
            &[(super::super::pod::PROP_VOLUME, super::super::pod::build_float(0.75))],
        );
        let bytes = super::super::pod::build_route(5, 3, props, true);
        assert_eq!(parse_route(&bytes), Some(RouteParam { index: 5, profile_device: 3 }));
    }

    #[test]
    fn a_route_param_that_is_not_a_route_is_refused() {
        let bytes = super::super::pod::build_int(5);
        assert_eq!(parse_route(&bytes), None);
    }

    /// A model with node 32 (a sink on device 7, profile device 3) that has its Props at volume 1.0.
    fn model_of_node(routed: bool) -> Model {
        let mut model = Model::new();
        model.apply(Event::Connected);
        let props = [
            ("media.class", "Audio/Sink"),
            ("node.name", "speakers"),
            ("device.id", "7"),
            ("card.profile.device", "3"),
        ];
        model.apply(Event::Node { id: 32, props: props.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() });
        model.apply(Event::Props {
            id: 32,
            pod: pod::build_object(pod::OBJECT_PROPS, 2, &[(pod::PROP_VOLUME, pod::build_float(1.0))]),
        });
        if routed {
            model.apply(Event::Routes { device: 7, routes: vec![CurrentRoute { index: 5, device: 3 }] });
        }
        model
    }

    /// The keys of the properties of an object POD.
    fn keys_of(bytes: &[u8]) -> Vec<u32> {
        let (value, _) = pod::split(bytes).expect("a POD");
        pod::object(value).expect("an object").props.iter().map(|p| p.key).collect()
    }

    #[test]
    fn a_volume_and_a_mute_of_one_node_go_in_one_props_object() {
        let mut model = model_of_node(false);
        model.want(Want::Volume { id: 32, volume: 0.5 });
        model.want(Want::Mute { id: 32, muted: true });
        let sends = plan(&model, &model.unsent(), |_| true);
        assert_eq!(sends.len(), 1, "one send for both values");
        assert_eq!(sends[0].wants.len(), 2);
        match &sends[0].destination {
            Destination::Node { id, pod } => {
                assert_eq!(*id, 32);
                assert_eq!(keys_of(pod), vec![pod::PROP_VOLUME, pod::PROP_MUTE]);
            }
            other => panic!("expected a node send, got {other:?}"),
        }
    }

    #[test]
    fn a_volume_is_sent_as_its_cube() {
        let mut model = model_of_node(false);
        model.want(Want::Volume { id: 32, volume: 0.5 });
        let sends = plan(&model, &model.unsent(), |_| true);
        let Destination::Node { pod, .. } = &sends[0].destination else { panic!("expected a node send") };
        let (value, _) = pod::split(pod).expect("a POD");
        let object = pod::object(value).expect("an object");
        assert_eq!(pod::float(object.props[0].value), Some(0.125));
    }

    #[test]
    fn a_volume_of_a_routed_node_goes_to_its_route_on_the_device() {
        let mut model = model_of_node(true);
        model.want(Want::Volume { id: 32, volume: 0.5 });
        let sends = plan(&model, &model.unsent(), |device| device == 7);
        assert_eq!(sends.len(), 1);
        match &sends[0].destination {
            Destination::Route { device, pod } => {
                assert_eq!(*device, 7);
                assert_eq!(parse_route(pod), Some(RouteParam { index: 5, profile_device: 3 }));
            }
            other => panic!("expected a route send, got {other:?}"),
        }
    }

    #[test]
    fn a_routed_node_whose_device_is_not_bound_is_set_on_the_node() {
        let mut model = model_of_node(true);
        model.want(Want::Volume { id: 32, volume: 0.5 });
        let sends = plan(&model, &model.unsent(), |_| false);
        assert!(matches!(sends[0].destination, Destination::Node { id: 32, .. }));
    }

    #[test]
    fn a_node_without_a_route_is_set_on_the_node() {
        let mut model = model_of_node(false);
        model.want(Want::Mute { id: 32, muted: false });
        let sends = plan(&model, &model.unsent(), |_| true);
        assert!(matches!(sends[0].destination, Destination::Node { id: 32, .. }));
    }

    #[test]
    fn a_default_is_a_configured_property_with_its_name_as_json() {
        let model = model_of_node(false);
        let sends = plan(
            &model,
            &[
                Want::Default { input: false, name: "speakers".into() },
                Want::Default { input: true, name: "mic".into() },
            ],
            |_| true,
        );
        let properties: Vec<(&str, String)> = sends
            .iter()
            .map(|send| match &send.destination {
                Destination::Property { key, value } => (*key, value.clone()),
                other => panic!("expected a property, got {other:?}"),
            })
            .collect();
        assert_eq!(properties[0].0, "default.configured.audio.sink");
        assert_eq!(properties[1].0, "default.configured.audio.source");
        let json: serde_json::Value = serde_json::from_str(&properties[0].1).expect("JSON");
        assert_eq!(json["name"], "speakers");
    }

    #[test]
    fn a_set_on_an_audio_that_is_not_connected_is_refused() {
        let audio = Audio::with_library("no-such-library-kachel").unwrap();
        assert_eq!(audio.set_volume(32, 0.5), Err("PipeWire is not connected".to_string()));
        assert_eq!(audio.set_muted(32, true), Err("PipeWire is not connected".to_string()));
        assert_eq!(audio.set_default(32), Err("PipeWire is not connected".to_string()));
        assert_eq!(audio.listing(), Listing::default(), "a refused set leaves nothing wanted");
    }

    /// A POD object of `kind` with the given (key, value POD) pairs.
    fn object_of(kind: u32, props: &[(u32, Vec<u8>)]) -> Vec<u8> {
        pod::build_object(kind, 0, props)
    }

    #[test]
    fn a_profile_param_parses_its_index_name_title_and_availability() {
        let bytes = object_of(
            pod::OBJECT_PARAM_PROFILE,
            &[
                (1, pod::build_int(2)),
                (2, pod::build_string("headset")),
                (3, pod::build_string("Headset")),
                (5, pod::build_id(1)),
            ],
        );
        assert_eq!(
            parse_profile(&bytes),
            Some(Profile { index: 2, name: "headset".into(), title: "Headset".into(), available: false })
        );
    }

    #[test]
    fn a_profile_without_a_description_is_titled_by_its_name_and_unknown_availability_is_available() {
        let bytes = object_of(
            pod::OBJECT_PARAM_PROFILE,
            &[(1, pod::build_int(0)), (2, pod::build_string("off")), (5, pod::build_id(0))],
        );
        assert_eq!(
            parse_profile(&bytes),
            Some(Profile { index: 0, name: "off".into(), title: "off".into(), available: true })
        );
    }

    #[test]
    fn a_profile_without_index_or_name_or_of_another_type_is_refused() {
        assert_eq!(parse_profile(&object_of(pod::OBJECT_PARAM_PROFILE, &[(2, pod::build_string("x"))])), None);
        assert_eq!(parse_profile(&object_of(pod::OBJECT_PARAM_PROFILE, &[(1, pod::build_int(0))])), None);
        assert_eq!(
            parse_profile(&object_of(pod::OBJECT_PARAM_ROUTE, &[(1, pod::build_int(0)), (2, pod::build_string("x"))])),
            None
        );
        assert_eq!(parse_profile(&pod::build_int(3)), None);
    }

    #[test]
    fn an_enum_route_parses_its_direction_plug_devices_and_profiles() {
        let bytes = object_of(
            pod::OBJECT_PARAM_ROUTE,
            &[
                (1, pod::build_int(4)),
                (2, pod::build_id(1)),
                (4, pod::build_string("headphones")),
                (5, pod::build_string("Headphones")),
                (7, pod::build_id(1)),
                (9, pod::build_int_array(&[1, 2])),
                (11, pod::build_int_array(&[0])),
            ],
        );
        assert_eq!(
            parse_enum_route(&bytes),
            Some(EnumRoute {
                index: 4,
                name: "headphones".into(),
                title: "Headphones".into(),
                output: true,
                plug: Plug::Unplugged,
                devices: vec![0],
                profiles: Some(vec![1, 2]),
            })
        );
    }

    #[test]
    fn an_enum_route_without_profiles_is_for_every_profile_and_an_input_is_not_output() {
        let bytes = object_of(
            pod::OBJECT_PARAM_ROUTE,
            &[
                (1, pod::build_int(0)),
                (2, pod::build_id(0)),
                (4, pod::build_string("mic")),
                (7, pod::build_id(2)),
                (11, pod::build_int_array(&[0])),
            ],
        );
        let route = parse_enum_route(&bytes).expect("a route");
        assert_eq!((route.output, route.plug, route.profiles.clone()), (false, Plug::Plugged, None));
        assert_eq!(route.title, "mic", "the title is the name without a description");
    }

    #[test]
    fn an_enum_route_without_index_direction_or_name_is_refused() {
        let no_index = object_of(pod::OBJECT_PARAM_ROUTE, &[(2, pod::build_id(1)), (4, pod::build_string("x"))]);
        let no_name = object_of(pod::OBJECT_PARAM_ROUTE, &[(1, pod::build_int(0)), (2, pod::build_id(1))]);
        let no_direction = object_of(pod::OBJECT_PARAM_ROUTE, &[(1, pod::build_int(0)), (4, pod::build_string("x"))]);
        assert_eq!(parse_enum_route(&no_index), None);
        assert_eq!(parse_enum_route(&no_name), None);
        assert_eq!(parse_enum_route(&no_direction), None);
    }

    #[test]
    fn a_cut_enum_param_is_refused_or_read_without_panic() {
        let bytes = object_of(
            pod::OBJECT_PARAM_ROUTE,
            &[
                (1, pod::build_int(0)),
                (2, pod::build_id(1)),
                (4, pod::build_string("x")),
                (9, pod::build_int_array(&[1])),
            ],
        );
        for cut in 0..bytes.len() {
            let mut shortened = bytes[..cut].to_vec();
            if shortened.len() >= 4 {
                let len = (shortened.len().saturating_sub(8)) as u32;
                shortened[0..4].copy_from_slice(&len.to_le_bytes());
            }
            let _ = parse_enum_route(&shortened);
            let _ = parse_profile(&shortened);
            let _ = parse_route(&shortened);
        }
    }

    #[test]
    fn a_profile_and_a_port_set_go_to_the_card_profile_and_the_route_with_save() {
        let mut model = model_of_node(true);
        model.apply(Event::ActiveProfile { device: 7, index: Some(1) });
        model.want(Want::Profile { card: 7, profile: 2 });
        model.want(Want::Port { device: 32, port: 1 });
        let sends = plan(&model, &model.unsent(), |device| device == 7);
        assert_eq!(sends.len(), 2, "{sends:?}");
        match &sends[0].destination {
            Destination::Profile { card, pod } => {
                assert_eq!(*card, 7);
                let (value, _) = pod::split(pod).expect("a POD");
                let object = pod::object(value).expect("an object");
                assert_eq!(object.kind, pod::OBJECT_PARAM_PROFILE);
                assert_eq!(
                    object.props.iter().map(|p| p.key).collect::<Vec<_>>(),
                    vec![pod::PROFILE_INDEX, pod::PROFILE_SAVE]
                );
                assert_eq!(pod::int(object.props[0].value), Some(2));
                assert_eq!(pod::bool(object.props[1].value), Some(true));
            }
            other => panic!("expected a profile send, got {other:?}"),
        }
        match &sends[1].destination {
            Destination::Route { device, pod } => {
                assert_eq!(*device, 7);
                assert_eq!(parse_route(pod), Some(RouteParam { index: 1, profile_device: 3 }));
                let (value, _) = pod::split(pod).expect("a POD");
                let keys: Vec<u32> = pod::object(value).expect("an object").props.iter().map(|p| p.key).collect();
                assert_eq!(
                    keys,
                    vec![pod::ROUTE_INDEX, pod::ROUTE_DEVICE, pod::ROUTE_SAVE],
                    "no props: the volumes stay"
                );
            }
            other => panic!("expected a route send, got {other:?}"),
        }
    }

    #[test]
    fn a_balance_set_is_sent_as_channel_volumes_that_keep_the_loudest_volume() {
        let mut model = model_of_node(false);
        model.apply(Event::Props {
            id: 32,
            pod: pod::build_object(
                pod::OBJECT_PROPS,
                2,
                &[
                    (pod::PROP_CHANNEL_VOLUMES, pod::build_float_array(&[1.0, 1.0])),
                    (pod::PROP_CHANNEL_MAP, pod::build_id_array(&[pod::CHANNEL_FL, pod::CHANNEL_FR])),
                ],
            ),
        });
        model.want(Want::Balance { device: 32, balance: 0.5 });
        let sends = plan(&model, &model.unsent(), |_| true);
        assert_eq!(sends.len(), 1, "{sends:?}");
        match &sends[0].destination {
            Destination::Node { id, pod } => {
                assert_eq!(*id, 32);
                let (value, _) = pod::split(pod).expect("a POD");
                let object = pod::object(value).expect("an object");
                assert_eq!(object.props.iter().map(|p| p.key).collect::<Vec<_>>(), vec![pod::PROP_CHANNEL_VOLUMES]);
                assert_eq!(
                    pod::floats(object.props[0].value),
                    Some(vec![0.125, 1.0]),
                    "the right side is louder: 1 - 0.5 cubed"
                );
            }
            other => panic!("expected a node send, got {other:?}"),
        }
    }

    #[test]
    fn a_balance_of_a_routed_node_is_the_channel_volumes_of_its_route() {
        let mut model = model_of_node(true);
        model.apply(Event::Props {
            id: 32,
            pod: pod::build_object(
                pod::OBJECT_PROPS,
                2,
                &[
                    (pod::PROP_CHANNEL_VOLUMES, pod::build_float_array(&[1.0, 1.0])),
                    (pod::PROP_CHANNEL_MAP, pod::build_id_array(&[pod::CHANNEL_FL, pod::CHANNEL_FR])),
                ],
            ),
        });
        model.want(Want::Balance { device: 32, balance: -0.5 });
        let sends = plan(&model, &model.unsent(), |_| true);
        assert_eq!(sends.len(), 1, "{sends:?}");
        match &sends[0].destination {
            Destination::Route { device, pod } => {
                assert_eq!(*device, 7);
                let (value, _) = pod::split(pod).expect("a POD");
                let object = pod::object(value).expect("an object");
                let nested = object.props.iter().find(|p| p.key == pod::ROUTE_PROPS).expect("the props of the route");
                let props = pod::object(nested.value).expect("an object of props");
                let volumes =
                    props.props.iter().find(|p| p.key == pod::PROP_CHANNEL_VOLUMES).expect("the channel volumes");
                assert_eq!(pod::floats(volumes.value), Some(vec![1.0, 0.125]));
            }
            other => panic!("expected a route send, got {other:?}"),
        }
    }

    #[test]
    fn a_stream_device_set_is_sent_as_the_target_object_with_the_serial_of_the_device() {
        let mut model = Model::new();
        model.apply(Event::Connected);
        let pairs = |list: &[(&str, &str)]| list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        model.apply(Event::Node { id: 32, props: pairs(&[("media.class", "Audio/Sink"), ("object.serial", "77")]) });
        model.apply(Event::Node { id: 40, props: pairs(&[("media.class", "Stream/Output/Audio")]) });
        for id in [32, 40] {
            model.apply(Event::Props {
                id,
                pod: pod::build_object(pod::OBJECT_PROPS, 2, &[(pod::PROP_VOLUME, pod::build_float(1.0))]),
            });
        }
        model.want(Want::StreamDevice { stream: 40, device: Some(32) });
        let sends = plan(&model, &model.unsent(), |_| true);
        assert_eq!(sends.len(), 1, "{sends:?}");
        assert_eq!(sends[0].destination, Destination::Target { subject: 40, object: Some(77) });
        model.want(Want::StreamDevice { stream: 40, device: None });
        let sends = plan(&model, &model.unsent(), |_| true);
        assert_eq!(sends[0].destination, Destination::Target { subject: 40, object: None }, "None removes both keys");
    }

    /// The channel volumes of the one Props (or Route) of a send, for the plan tests.
    fn channel_volumes_of(pod: &[u8]) -> Vec<Vec<f32>> {
        let (value, _) = pod::split(pod).expect("a POD");
        channel_volumes_in(value)
    }

    fn channel_volumes_in(value: pod::Pod<'_>) -> Vec<Vec<f32>> {
        let object = pod::object(value).expect("an object");
        let mut found = Vec::new();
        for prop in &object.props {
            if prop.key == pod::PROP_CHANNEL_VOLUMES {
                found.push(pod::floats(prop.value).expect("floats"));
            }
            if prop.key == pod::ROUTE_PROPS {
                found.extend(channel_volumes_in(prop.value));
            }
        }
        found
    }

    /// A speaker with two channels at 1.0 (front left and right), unrouted.
    fn stereo_speaker() -> Model {
        let mut model = model_of_node(false);
        model.apply(Event::Props {
            id: 32,
            pod: pod::build_object(
                pod::OBJECT_PROPS,
                2,
                &[
                    (pod::PROP_CHANNEL_VOLUMES, pod::build_float_array(&[1.0, 1.0])),
                    (pod::PROP_CHANNEL_MAP, pod::build_id_array(&[pod::CHANNEL_FL, pod::CHANNEL_FR])),
                ],
            ),
        });
        model
    }

    #[test]
    fn a_volume_and_a_balance_that_wait_together_make_one_channel_volumes_in_either_order() {
        // Volume 0.5 (0.125 linear) and balance 0.5: the channels are (1 - 0.5)^3 on the left, scaled to 0.125.
        let expected = vec![0.015625, 0.125];
        let mut model = stereo_speaker();
        model.want(Want::Volume { id: 32, volume: 0.5 });
        model.want(Want::Balance { device: 32, balance: 0.5 });
        let sends = plan(&model, &model.unsent(), |_| true);
        assert_eq!(sends.len(), 1, "{sends:?}");
        let Destination::Node { pod, .. } = &sends[0].destination else { panic!("a node send") };
        assert_eq!(channel_volumes_of(pod), vec![expected.clone()], "one property, with both values");

        let mut model = stereo_speaker();
        model.want(Want::Balance { device: 32, balance: 0.5 });
        model.want(Want::Volume { id: 32, volume: 0.5 });
        let sends = plan(&model, &model.unsent(), |_| true);
        let Destination::Node { pod, .. } = &sends[0].destination else { panic!("a node send") };
        assert_eq!(channel_volumes_of(pod), vec![expected.clone()], "the order of the wants does not matter");
    }

    #[test]
    fn a_new_volume_uses_a_balance_that_is_sent_but_not_reported_and_the_other_way_round() {
        let expected = vec![0.015625, 0.125];
        let now = std::time::Instant::now();
        let balance = Want::Balance { device: 32, balance: 0.5 };
        let volume = Want::Volume { id: 32, volume: 0.5 };

        let mut model = stereo_speaker();
        model.want(balance.clone());
        model.mark_sent(&balance, now);
        model.want(volume.clone());
        let sends = plan(&model, &model.unsent(), |_| true);
        assert_eq!(sends.len(), 1, "only the volume is unsent");
        let Destination::Node { pod, .. } = &sends[0].destination else { panic!("a node send") };
        assert_eq!(channel_volumes_of(pod), vec![expected.clone()], "the sent balance is kept");

        let mut model = stereo_speaker();
        model.want(volume.clone());
        model.mark_sent(&volume, now);
        model.want(balance.clone());
        let sends = plan(&model, &model.unsent(), |_| true);
        let Destination::Node { pod, .. } = &sends[0].destination else { panic!("a node send") };
        assert_eq!(channel_volumes_of(pod), vec![expected], "the sent volume is kept");
    }

    #[test]
    fn the_first_info_reads_every_readable_param_of_the_device() {
        let mut changes = ParamChanges::default();
        changes.seen(3, &[(ffi::PARAM_PROFILE, ffi::PARAM_INFO_READ), (ffi::PARAM_ENUM_PROFILE, 0)], &DEVICE_PARAMS);
        assert_eq!(changes.take(3), vec![ffi::PARAM_PROFILE], "a param that is not readable is not read");
        assert!(changes.take(3).is_empty(), "taken once");
    }

    #[test]
    fn an_info_with_the_same_flags_reads_nothing() {
        let mut changes = ParamChanges::default();
        let flags = [(ffi::PARAM_ROUTE, ffi::PARAM_INFO_READ)];
        changes.seen(3, &flags, &DEVICE_PARAMS);
        changes.take(3);
        changes.seen(3, &flags, &DEVICE_PARAMS);
        assert!(changes.take(3).is_empty());
    }

    #[test]
    fn an_info_during_a_refresh_is_noted_and_its_change_is_read_after_it() {
        let mut changes = ParamChanges::default();
        let read = ffi::PARAM_INFO_READ;
        assert!(note_info(&mut changes, 3, &[(ffi::PARAM_ROUTE, read)], false), "no refresh: read now");
        assert_eq!(changes.take(3), vec![ffi::PARAM_ROUTE]);
        // A refresh of the device runs while its SERIAL flag is toggled: the change is noted, not read now.
        assert!(!note_info(&mut changes, 3, &[(ffi::PARAM_ROUTE, read | ffi::PARAM_INFO_SERIAL)], true));
        assert_eq!(changes.take(3), vec![ffi::PARAM_ROUTE], "the change is kept for the read after the refresh");
    }

    #[test]
    fn two_changes_during_one_refresh_are_both_kept_even_when_they_cancel() {
        let mut changes = ParamChanges::default();
        let read = ffi::PARAM_INFO_READ;
        changes.seen(3, &[(ffi::PARAM_ROUTE, read)], &DEVICE_PARAMS);
        assert_eq!(changes.take(3), vec![ffi::PARAM_ROUTE]);
        // The refresh is under way; SERIAL is toggled on, then off again: the device's flags end as they were.
        changes.seen(3, &[(ffi::PARAM_ROUTE, read | ffi::PARAM_INFO_SERIAL)], &DEVICE_PARAMS);
        changes.seen(3, &[(ffi::PARAM_ROUTE, read)], &DEVICE_PARAMS);
        assert_eq!(changes.take(3), vec![ffi::PARAM_ROUTE], "the two changes are read, not lost");
    }

    #[test]
    fn only_the_param_that_changed_is_read_again() {
        let mut changes = ParamChanges::default();
        let read = ffi::PARAM_INFO_READ;
        changes.seen(3, &[(ffi::PARAM_PROFILE, read), (ffi::PARAM_ROUTE, read)], &DEVICE_PARAMS);
        changes.take(3);
        changes.seen(
            3,
            &[(ffi::PARAM_PROFILE, read | ffi::PARAM_INFO_SERIAL), (ffi::PARAM_ROUTE, read)],
            &DEVICE_PARAMS,
        );
        assert_eq!(changes.take(3), vec![ffi::PARAM_PROFILE]);
    }

    #[test]
    fn a_forgotten_device_has_nothing_to_read_and_its_flags_are_new_again() {
        let mut changes = ParamChanges::default();
        changes.seen(3, &[(ffi::PARAM_ROUTE, ffi::PARAM_INFO_READ)], &DEVICE_PARAMS);
        changes.forget(3);
        assert!(changes.take(3).is_empty());
        changes.seen(3, &[(ffi::PARAM_ROUTE, ffi::PARAM_INFO_READ)], &DEVICE_PARAMS);
        assert_eq!(changes.take(3), vec![ffi::PARAM_ROUTE], "a device that comes back is read");
    }
}
