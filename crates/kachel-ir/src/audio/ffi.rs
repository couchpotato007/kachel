//! The raw side of libpipewire-0.3 (ADR 0113, #287). The only file of `kachel/audio` with raw pointers and C types.
//!
//! The library is opened at the first use, never linked: the binary does not need it to start. Exported functions are looked
//! up by name. Interface methods (`pw_core_sync`, `pw_registry_bind`, ...) are `static inline` in the headers: they call the
//! method table of the object's `spa_interface`, so they are called here the same way, through `SpaInterface.cb`.
//!
//! The struct layouts are checked at compile time against PipeWire 1.6.12's headers (the numbers come from a C program that
//! printed `sizeof` and `offsetof`).

#![allow(clippy::missing_safety_doc)]

use std::ffi::{c_char, c_int, c_void};
use std::mem::{offset_of, size_of};

/// The library that is opened, by its soname.
pub const LIBRARY: &str = "libpipewire-0.3.so.0";

/// A `struct spa_list`: a circular doubly linked list, here only as the link of a hook.
#[repr(C)]
pub struct SpaList {
    pub next: *mut SpaList,
    pub prev: *mut SpaList,
}

/// A `struct spa_callbacks`: a table of methods and the object they act on.
#[repr(C)]
pub struct SpaCallbacks {
    pub funcs: *const c_void,
    pub data: *mut c_void,
}

/// A `struct spa_hook`: one listener. PipeWire links it into a list, so it must not move while it is registered.
#[repr(C)]
pub struct SpaHook {
    pub link: SpaList,
    pub cb: SpaCallbacks,
    pub removed: Option<unsafe extern "C" fn(*mut SpaHook)>,
    pub priv_data: *mut c_void,
}

/// The start of every PipeWire object: `struct spa_interface`, with the method table in `cb`.
#[repr(C)]
pub struct SpaInterface {
    pub kind: *const c_char,
    pub version: u32,
    pub cb: SpaCallbacks,
}

/// A `struct spa_dict_item`.
#[repr(C)]
pub struct SpaDictItem {
    pub key: *const c_char,
    pub value: *const c_char,
}

/// A `struct spa_dict`: the properties of a global.
#[repr(C)]
pub struct SpaDict {
    pub flags: u32,
    pub n_items: u32,
    pub items: *const SpaDictItem,
}

/// A `struct spa_pod`: the header of a POD. The body follows it in memory.
#[repr(C)]
pub struct SpaPod {
    pub size: u32,
    pub kind: u32,
}

/// `struct pw_core_events`. Only `done` and `error` are read; the others are kept as pointers so the layout is complete.
#[repr(C)]
pub struct CoreEvents {
    pub version: u32,
    pub info: *const c_void,
    pub done: Option<unsafe extern "C" fn(*mut c_void, u32, c_int)>,
    pub ping: *const c_void,
    pub error: Option<unsafe extern "C" fn(*mut c_void, u32, c_int, c_int, *const c_char)>,
    pub remove_id: *const c_void,
    pub bound_id: *const c_void,
    pub add_mem: *const c_void,
    pub remove_mem: *const c_void,
    pub bound_props: *const c_void,
}

/// `struct pw_registry_events`.
#[repr(C)]
pub struct RegistryEvents {
    pub version: u32,
    pub global: Option<unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char, u32, *const SpaDict)>,
    pub global_remove: Option<unsafe extern "C" fn(*mut c_void, u32)>,
}

/// `struct pw_node_info` (`pipewire/node.h`): the state of a node, with all of its properties.
#[repr(C)]
pub struct NodeInfo {
    pub id: u32,
    pub max_input_ports: u32,
    pub max_output_ports: u32,
    pub change_mask: u64,
    pub n_input_ports: u32,
    pub n_output_ports: u32,
    pub state: c_int,
    pub error: *const c_char,
    pub props: *const SpaDict,
    pub params: *const c_void,
    pub n_params: u32,
}

/// `struct pw_node_events`.
#[repr(C)]
pub struct NodeEvents {
    pub version: u32,
    pub info: Option<unsafe extern "C" fn(*mut c_void, *const NodeInfo)>,
    pub param: Option<unsafe extern "C" fn(*mut c_void, c_int, u32, u32, u32, *const SpaPod)>,
}

/// `struct pw_device_events` (`pipewire/device.h`): the device's info and its params, as `param` events.
#[repr(C)]
pub struct DeviceEvents {
    pub version: u32,
    pub info: Option<unsafe extern "C" fn(*mut c_void, *const DeviceInfo)>,
    pub param: Option<unsafe extern "C" fn(*mut c_void, c_int, u32, u32, u32, *const SpaPod)>,
}

/// `struct pw_device_info` (`pipewire/device.h`): the id, the changed fields, the properties and the params a device has.
#[repr(C)]
pub struct DeviceInfo {
    pub id: u32,
    pub change_mask: u64,
    pub props: *const SpaDict,
    pub params: *const SpaParamInfo,
    pub n_params: u32,
}

/// `struct spa_param_info` (`spa/param/param.h`): a param's id and its flags (`SPA_PARAM_INFO_READ`, `_WRITE`, `_SERIAL`).
#[repr(C)]
pub struct SpaParamInfo {
    pub id: u32,
    pub flags: u32,
    pub user: u32,
    pub seq: c_int,
    pub padding: [u32; 4],
}

/// `SPA_PARAM_INFO_READ`: the param can be enumerated.
pub const PARAM_INFO_READ: u32 = 1 << 1;
/// `SPA_PARAM_INFO_SERIAL`: the serial of the param changed (it toggles with each change).
#[cfg(test)]
pub const PARAM_INFO_SERIAL: u32 = 1 << 0;
/// `SPA_DEVICE_CHANGE_MASK_PROPS` of a device info (`PW_DEVICE_CHANGE_MASK_PROPS` is the same bit).
pub const DEVICE_CHANGE_PROPS: u64 = 1 << 0;
/// `PW_DEVICE_CHANGE_MASK_PARAMS` of a device info: the params changed (their flags are in the info).
pub const DEVICE_CHANGE_PARAMS: u64 = 1 << 1;

/// `struct pw_metadata_events`.
#[repr(C)]
pub struct MetadataEvents {
    pub version: u32,
    pub property: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_char, *const c_char, *const c_char) -> c_int>,
}

/// `struct pw_core_methods`: the methods of the core, used through `SpaInterface.cb.funcs`.
#[repr(C)]
pub struct CoreMethods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut SpaHook, *const CoreEvents, *mut c_void) -> c_int,
    pub hello: *const c_void,
    pub sync: unsafe extern "C" fn(*mut c_void, u32, c_int) -> c_int,
    pub pong: *const c_void,
    pub error: *const c_void,
    pub get_registry: unsafe extern "C" fn(*mut c_void, u32, usize) -> *mut c_void,
    pub create_object: *const c_void,
    pub destroy: *const c_void,
}

/// `struct pw_registry_methods`.
#[repr(C)]
pub struct RegistryMethods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut SpaHook, *const RegistryEvents, *mut c_void) -> c_int,
    pub bind: unsafe extern "C" fn(*mut c_void, u32, *const c_char, u32, usize) -> *mut c_void,
    pub destroy: *const c_void,
}

/// `struct pw_client_info` (`pipewire/client.h`).
#[repr(C)]
pub struct ClientInfo {
    pub id: u32,
    pub change_mask: u64,
    pub props: *const SpaDict,
}

/// `struct pw_client_events`.
#[repr(C)]
pub struct ClientEvents {
    pub version: u32,
    pub info: Option<unsafe extern "C" fn(*mut c_void, *const ClientInfo)>,
    pub permissions: *const c_void,
}

/// The start of `struct pw_client_methods`: the only method that is called.
#[repr(C)]
pub struct ClientMethods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut SpaHook, *const ClientEvents, *mut c_void) -> c_int,
}

/// `struct pw_node_methods`.
#[repr(C)]
pub struct NodeMethods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut SpaHook, *const NodeEvents, *mut c_void) -> c_int,
    pub subscribe_params: unsafe extern "C" fn(*mut c_void, *mut u32, u32) -> c_int,
    pub enum_params: *const c_void,
    pub set_param: unsafe extern "C" fn(*mut c_void, u32, u32, *const SpaPod) -> c_int,
    pub send_command: *const c_void,
}

/// `struct pw_device_methods` (`pipewire/device.h`): the start, then `subscribe_params`, `enum_params`, `set_param`.
#[repr(C)]
pub struct DeviceMethods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut SpaHook, *const DeviceEvents, *mut c_void) -> c_int,
    pub subscribe_params: unsafe extern "C" fn(*mut c_void, *mut u32, u32) -> c_int,
    pub enum_params: unsafe extern "C" fn(*mut c_void, c_int, u32, u32, u32, *const SpaPod) -> c_int,
    pub set_param: unsafe extern "C" fn(*mut c_void, u32, u32, *const SpaPod) -> c_int,
}

/// `struct pw_metadata_methods`.
#[repr(C)]
pub struct MetadataMethods {
    pub version: u32,
    pub add_listener: unsafe extern "C" fn(*mut c_void, *mut SpaHook, *const MetadataEvents, *mut c_void) -> c_int,
    pub set_property: unsafe extern "C" fn(*mut c_void, u32, *const c_char, *const c_char, *const c_char) -> c_int,
    pub clear: *const c_void,
}

// The layouts, against PipeWire 1.6.12. A mismatch is a compile error.
/// `struct pw_stream_events` (`pipewire/stream.h`, version 2): the table of a stream's events. Only `process` is set here;
/// the others are null. The slots of the events that are not used have the size of a pointer.
#[repr(C)]
pub struct StreamEvents {
    pub version: u32,
    pub destroy: *const c_void,
    pub state_changed: *const c_void,
    pub control_info: *const c_void,
    pub io_changed: *const c_void,
    pub param_changed: *const c_void,
    pub add_buffer: *const c_void,
    pub remove_buffer: *const c_void,
    pub process: Option<unsafe extern "C" fn(*mut c_void)>,
    pub drained: *const c_void,
    pub command: *const c_void,
    pub trigger_done: *const c_void,
}

/// `struct pw_buffer` (`pipewire/stream.h`): a buffer of a stream, as `pw_stream_dequeue_buffer` gives it.
#[repr(C)]
pub struct PwBuffer {
    pub buffer: *mut SpaBuffer,
    pub user_data: *mut c_void,
    pub size: u64,
    pub requested: u64,
    pub time: u64,
}

/// `struct spa_buffer` (`spa/buffer/buffer.h`).
#[repr(C)]
pub struct SpaBuffer {
    pub n_metas: u32,
    pub n_datas: u32,
    pub metas: *mut c_void,
    pub datas: *mut SpaData,
}

/// `struct spa_data` (`spa/buffer/buffer.h`): one memory block of a buffer; `data` is its memory and `chunk` the valid part.
#[repr(C)]
pub struct SpaData {
    pub kind: u32,
    pub flags: u32,
    pub fd: i64,
    pub mapoffset: u32,
    pub maxsize: u32,
    pub data: *mut c_void,
    pub chunk: *mut SpaChunk,
}

/// `struct spa_chunk` (`spa/buffer/buffer.h`): the valid part of a block, `size` bytes from `offset`, `stride` bytes a frame.
#[repr(C)]
pub struct SpaChunk {
    pub offset: u32,
    pub size: u32,
    pub stride: i32,
    pub flags: i32,
}

const _: () = {
    assert!(size_of::<SpaList>() == 16);
    assert!(size_of::<SpaCallbacks>() == 16);
    assert!(size_of::<SpaHook>() == 48);
    assert!(offset_of!(SpaHook, cb) == 16);
    assert!(offset_of!(SpaHook, removed) == 32);
    assert!(offset_of!(SpaHook, priv_data) == 40);
    assert!(size_of::<SpaInterface>() == 32);
    assert!(offset_of!(SpaInterface, version) == 8);
    assert!(offset_of!(SpaInterface, cb) == 16);
    assert!(size_of::<SpaDictItem>() == 16);
    assert!(size_of::<SpaDict>() == 16);
    assert!(size_of::<SpaPod>() == 8);
    assert!(size_of::<CoreEvents>() == 80);
    assert!(offset_of!(CoreEvents, done) == 16);
    assert!(offset_of!(CoreEvents, error) == 32);
    assert!(size_of::<RegistryEvents>() == 24);
    assert!(offset_of!(RegistryEvents, global) == 8);
    assert!(offset_of!(RegistryEvents, global_remove) == 16);
    assert!(size_of::<NodeInfo>() == 72);
    assert!(offset_of!(NodeInfo, change_mask) == 16);
    assert!(offset_of!(NodeInfo, props) == 48);
    assert!(size_of::<ClientInfo>() == 24);
    assert!(offset_of!(ClientInfo, props) == 16);
    assert!(size_of::<ClientEvents>() == 24);
    assert!(offset_of!(ClientEvents, info) == 8);
    assert!(offset_of!(ClientMethods, add_listener) == 8);
    assert!(size_of::<NodeEvents>() == 24);
    assert!(offset_of!(NodeEvents, param) == 16);
    assert!(size_of::<MetadataEvents>() == 16);
    assert!(offset_of!(MetadataEvents, property) == 8);
    assert!(size_of::<CoreMethods>() == 72);
    assert!(offset_of!(CoreMethods, add_listener) == 8);
    assert!(offset_of!(CoreMethods, sync) == 24);
    assert!(offset_of!(CoreMethods, get_registry) == 48);
    assert!(size_of::<RegistryMethods>() == 32);
    assert!(offset_of!(RegistryMethods, add_listener) == 8);
    assert!(offset_of!(RegistryMethods, bind) == 16);
    assert!(size_of::<NodeMethods>() == 48);
    assert!(offset_of!(NodeMethods, add_listener) == 8);
    assert!(offset_of!(NodeMethods, subscribe_params) == 16);
    assert!(size_of::<DeviceEvents>() == 24);
    assert!(offset_of!(DeviceEvents, info) == 8);
    assert!(offset_of!(DeviceEvents, param) == 16);
    assert!(size_of::<DeviceInfo>() == 40);
    assert!(offset_of!(DeviceInfo, change_mask) == 8);
    assert!(offset_of!(DeviceInfo, params) == 24);
    assert!(offset_of!(DeviceInfo, n_params) == 32);
    assert!(size_of::<SpaParamInfo>() == 32);
    assert!(offset_of!(SpaParamInfo, flags) == 4);
    assert!(size_of::<DeviceMethods>() == 40);
    assert!(offset_of!(DeviceMethods, add_listener) == 8);
    assert!(offset_of!(DeviceMethods, subscribe_params) == 16);
    assert!(offset_of!(DeviceMethods, enum_params) == 24);
    assert!(offset_of!(DeviceMethods, set_param) == 32);
    assert!(offset_of!(NodeMethods, set_param) == 32);
    assert!(size_of::<MetadataMethods>() == 32);
    assert!(offset_of!(MetadataMethods, set_property) == 16);
    assert!(offset_of!(MetadataMethods, add_listener) == 8);
    assert!(size_of::<StreamEvents>() == 96);
    assert!(offset_of!(StreamEvents, process) == 64);
    assert!(size_of::<PwBuffer>() == 40);
    assert!(size_of::<SpaBuffer>() == 24);
    assert!(offset_of!(SpaBuffer, datas) == 16);
    assert!(size_of::<SpaData>() == 40);
    assert!(offset_of!(SpaData, data) == 24 && offset_of!(SpaData, chunk) == 32);
    assert!(size_of::<SpaChunk>() == 16);
};

// The constants of the headers that the code uses.
/// `SPA_TYPE_OBJECT_Props` and the other POD types are in `pod.rs`; this is `SPA_PARAM_Props`.
pub const PARAM_PROPS: u32 = 2;
/// `PW_ID_CORE`: the core's own id, which its `error` events carry for a lost connection.
pub const ID_CORE: u32 = 0;
/// `PW_VERSION_REGISTRY` (`pipewire/core.h`): the version of the registry that `get_registry` asks for.
pub const VERSION_REGISTRY: u32 = 3;
/// `PW_VERSION_CORE_EVENTS` (`pipewire/core.h`): the version of the core's event table; libpipewire skips `done` and `error` for
/// an older table.
pub const VERSION_CORE_EVENTS: u32 = 1;
/// `PW_VERSION_NODE` (`pipewire/node.h`).
pub const VERSION_NODE: u32 = 3;
/// `PW_VERSION_CLIENT`.
pub const VERSION_CLIENT: u32 = 3;
/// `PW_VERSION_METADATA` (`pipewire/extensions/metadata.h`).
pub const VERSION_METADATA: u32 = 3;
/// `PW_VERSION_DEVICE` (`pipewire/device.h`).
pub const VERSION_DEVICE: u32 = 3;
/// `SPA_PARAM_Route` (`spa/param/param.h`): the routes of a device, as `SPA_TYPE_OBJECT_ParamRoute`.
pub const PARAM_ROUTE: u32 = 13;
/// `SPA_PARAM_EnumRoute` (`spa/param/param.h`): the routes a device can take, for its ports.
pub const PARAM_ENUM_ROUTE: u32 = 12;
/// `SPA_PARAM_Profile` (`spa/param/param.h`): the active profile of a card.
pub const PARAM_PROFILE: u32 = 9;
/// `SPA_PARAM_EnumProfile` (`spa/param/param.h`): the profiles of a card.
pub const PARAM_ENUM_PROFILE: u32 = 8;

type ThreadLoopNew = unsafe extern "C" fn(*const c_char, *const SpaDict) -> *mut c_void;
type ThreadLoopOp = unsafe extern "C" fn(*mut c_void);
type ThreadLoopStart = unsafe extern "C" fn(*mut c_void) -> c_int;
type ThreadLoopGetLoop = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type ContextNew = unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void;
type ContextConnect = unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void;
type ContextDestroy = unsafe extern "C" fn(*mut c_void);
type CoreDisconnect = unsafe extern "C" fn(*mut c_void) -> c_int;
type ProxyDestroy = unsafe extern "C" fn(*mut c_void);
type PropsNewString = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type Init = unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char);
type LogSetLevel = unsafe extern "C" fn(c_int);
pub type StreamNewSimple =
    unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, *const StreamEvents, *mut c_void) -> *mut c_void;
pub type StreamOp = unsafe extern "C" fn(*mut c_void);
pub type StreamConnect = unsafe extern "C" fn(*mut c_void, c_int, u32, u32, *mut *const SpaPod, u32) -> c_int;
pub type StreamDisconnect = unsafe extern "C" fn(*mut c_void) -> c_int;
pub type StreamDequeue = unsafe extern "C" fn(*mut c_void) -> *mut PwBuffer;
pub type StreamQueue = unsafe extern "C" fn(*mut c_void, *mut PwBuffer) -> c_int;
/// The loaded library and its exported functions. The library stays loaded as long as this value lives.
pub struct Library {
    _lib: libloading::Library,
    pub init: Init,
    pub thread_loop_new: ThreadLoopNew,
    pub thread_loop_destroy: ThreadLoopOp,
    pub thread_loop_get_loop: ThreadLoopGetLoop,
    pub thread_loop_start: ThreadLoopStart,
    pub thread_loop_stop: ThreadLoopOp,
    pub thread_loop_lock: ThreadLoopOp,
    pub thread_loop_unlock: ThreadLoopOp,
    pub context_new: ContextNew,
    pub context_connect: ContextConnect,
    pub context_destroy: ContextDestroy,
    pub core_disconnect: CoreDisconnect,
    pub proxy_destroy: ProxyDestroy,
    pub properties_new_string: PropsNewString,
    pub log_set_level: LogSetLevel,
    pub stream_new_simple: StreamNewSimple,
    pub stream_destroy: StreamOp,
    pub stream_connect: StreamConnect,
    pub stream_disconnect: StreamDisconnect,
    pub stream_dequeue_buffer: StreamDequeue,
    pub stream_queue_buffer: StreamQueue,
}

/// Why the library could not be used: the name that was tried and the loader's message.
#[derive(Debug)]
pub struct OpenError {
    pub name: String,
    pub message: String,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

impl Library {
    /// Opens `name` (normally [`LIBRARY`]) and looks up every function. A missing function is an error too.
    pub fn open(name: &str) -> Result<Library, OpenError> {
        let fail = |message: String| OpenError { name: name.to_owned(), message };
        // SAFETY: loading a library runs its initializers; libpipewire is a library the user installed for this purpose.
        let lib = unsafe { libloading::Library::new(name) }.map_err(|error| fail(error.to_string()))?;
        // SAFETY: each symbol is an exported C function of libpipewire 0.3 with the signature given by its type alias
        // (checked against the headers in the notes). The copied function pointers are valid while `lib` is loaded, and
        // `Library` keeps `lib` for as long as they are used.
        unsafe {
            macro_rules! symbol {
                ($name:literal, $type:ty) => {
                    *lib.get::<$type>(concat!($name, "\0").as_bytes()).map_err(|error| fail(error.to_string()))?
                };
            }
            Ok(Library {
                init: symbol!("pw_init", Init),
                thread_loop_new: symbol!("pw_thread_loop_new", ThreadLoopNew),
                thread_loop_destroy: symbol!("pw_thread_loop_destroy", ThreadLoopOp),
                thread_loop_get_loop: symbol!("pw_thread_loop_get_loop", ThreadLoopGetLoop),
                thread_loop_start: symbol!("pw_thread_loop_start", ThreadLoopStart),
                thread_loop_stop: symbol!("pw_thread_loop_stop", ThreadLoopOp),
                thread_loop_lock: symbol!("pw_thread_loop_lock", ThreadLoopOp),
                thread_loop_unlock: symbol!("pw_thread_loop_unlock", ThreadLoopOp),
                context_new: symbol!("pw_context_new", ContextNew),
                context_connect: symbol!("pw_context_connect", ContextConnect),
                context_destroy: symbol!("pw_context_destroy", ContextDestroy),
                core_disconnect: symbol!("pw_core_disconnect", CoreDisconnect),
                proxy_destroy: symbol!("pw_proxy_destroy", ProxyDestroy),
                properties_new_string: symbol!("pw_properties_new_string", PropsNewString),
                log_set_level: symbol!("pw_log_set_level", LogSetLevel),
                stream_new_simple: symbol!("pw_stream_new_simple", StreamNewSimple),
                stream_destroy: symbol!("pw_stream_destroy", StreamOp),
                stream_connect: symbol!("pw_stream_connect", StreamConnect),
                stream_disconnect: symbol!("pw_stream_disconnect", StreamDisconnect),
                stream_dequeue_buffer: symbol!("pw_stream_dequeue_buffer", StreamDequeue),
                stream_queue_buffer: symbol!("pw_stream_queue_buffer", StreamQueue),
                _lib: lib,
            })
        }
    }
}

/// The method table of an interface object: `object` begins with a `SpaInterface` in PipeWire's proxies and objects.
///
/// # Safety
/// `object` must be a live PipeWire object (a core, registry, node or metadata proxy), and the loop must be locked.
unsafe fn interface(object: *mut c_void) -> (*mut c_void, *const c_void) {
    let iface = &*(object as *const SpaInterface);
    (iface.cb.data, iface.cb.funcs)
}

/// `pw_core_add_listener`.
///
/// # Safety
/// As [`interface`]; `hook` and `events` must stay valid until the listener is removed or the object is destroyed.
pub unsafe fn core_add_listener(
    object: *mut c_void,
    hook: *mut SpaHook,
    events: *const CoreEvents,
    data: *mut c_void,
) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const CoreMethods)).add_listener)(object, hook, events, data)
}

/// `pw_core_sync`: the core answers with a `done` event that carries `seq`.
///
/// # Safety
/// As [`interface`].
pub unsafe fn core_sync(object: *mut c_void, id: u32, seq: c_int) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const CoreMethods)).sync)(object, id, seq)
}

/// `pw_core_get_registry`.
///
/// # Safety
/// As [`interface`].
pub unsafe fn core_get_registry(object: *mut c_void) -> *mut c_void {
    let (object, funcs) = interface(object);
    ((*(funcs as *const CoreMethods)).get_registry)(object, VERSION_REGISTRY, 0)
}

/// `pw_registry_add_listener`.
///
/// # Safety
/// As [`core_add_listener`], for the registry.
pub unsafe fn registry_add_listener(
    object: *mut c_void,
    hook: *mut SpaHook,
    events: *const RegistryEvents,
    data: *mut c_void,
) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const RegistryMethods)).add_listener)(object, hook, events, data)
}

/// `pw_registry_bind`: the proxy of a global, of `type` (for example `PipeWire:Interface:Node`).
///
/// # Safety
/// As [`interface`]; `kind` is a valid NUL-terminated string.
pub unsafe fn registry_bind(object: *mut c_void, id: u32, kind: *const c_char, version: u32) -> *mut c_void {
    let (object, funcs) = interface(object);
    ((*(funcs as *const RegistryMethods)).bind)(object, id, kind, version, 0)
}

/// `pw_node_add_listener`.
///
/// # Safety
/// As [`core_add_listener`], for a client proxy.
pub unsafe fn client_add_listener(
    object: *mut c_void,
    hook: *mut SpaHook,
    events: *const ClientEvents,
    data: *mut c_void,
) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const ClientMethods)).add_listener)(object, hook, events, data)
}

/// As [`core_add_listener`], for a node proxy.
pub unsafe fn node_add_listener(
    object: *mut c_void,
    hook: *mut SpaHook,
    events: *const NodeEvents,
    data: *mut c_void,
) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const NodeMethods)).add_listener)(object, hook, events, data)
}

/// `pw_node_subscribe_params`: the node sends its `Props` (and the other ids) as param events from now on.
///
/// # Safety
/// As [`interface`]; `ids` holds `n` valid ids.
pub unsafe fn node_subscribe_params(object: *mut c_void, ids: *mut u32, n: u32) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const NodeMethods)).subscribe_params)(object, ids, n)
}

/// `pw_device_add_listener`.
///
/// # Safety
/// As [`core_add_listener`], for a device proxy.
pub unsafe fn device_add_listener(
    object: *mut c_void,
    hook: *mut SpaHook,
    events: *const DeviceEvents,
    data: *mut c_void,
) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const DeviceMethods)).add_listener)(object, hook, events, data)
}

/// `pw_device_enum_params`: asks a device for its params of `id`, from `start`, at most `num`; the answers come as `param`
/// events with `seq`, and a sync after them says that they are all there.
///
/// # Safety
/// As [`interface`]; `filter` is null or a POD that stays valid during the call.
pub unsafe fn device_enum_params(
    object: *mut c_void,
    seq: c_int,
    id: u32,
    start: u32,
    num: u32,
    filter: *const SpaPod,
) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const DeviceMethods)).enum_params)(object, seq, id, start, num, filter)
}

/// `pw_device_set_param`: sets a param of a device (the route, [`PARAM_ROUTE`]); `flags` is passed on as given.
///
/// # Safety
/// As [`interface`]; `param` points to a complete POD that stays valid during the call.
pub unsafe fn device_set_param(object: *mut c_void, id: u32, flags: u32, param: *const SpaPod) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const DeviceMethods)).set_param)(object, id, flags, param)
}

/// `pw_node_set_param`: sets a param of a node (the `Props` of volume and mute).
///
/// # Safety
/// As [`device_set_param`], for a node proxy.
pub unsafe fn node_set_param(object: *mut c_void, id: u32, flags: u32, param: *const SpaPod) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const NodeMethods)).set_param)(object, id, flags, param)
}

/// `pw_metadata_set_property`: sets `key` of `subject` (0 is the global subject) to `value` of `type`.
///
/// # Safety
/// As [`core_add_listener`], for a metadata proxy; the strings are valid NUL-terminated strings for the call.
pub unsafe fn metadata_set_property(
    object: *mut c_void,
    subject: u32,
    key: *const c_char,
    kind: *const c_char,
    value: *const c_char,
) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const MetadataMethods)).set_property)(object, subject, key, kind, value)
}

/// `pw_metadata_add_listener`.
///
/// # Safety
/// As [`core_add_listener`], for a metadata proxy.
pub unsafe fn metadata_add_listener(
    object: *mut c_void,
    hook: *mut SpaHook,
    events: *const MetadataEvents,
    data: *mut c_void,
) -> c_int {
    let (object, funcs) = interface(object);
    ((*(funcs as *const MetadataMethods)).add_listener)(object, hook, events, data)
}

/// `SPA_PARAM_EnumFormat` (`spa/param/param.h`): the formats a stream takes.
pub const PARAM_ENUM_FORMAT: u32 = 3;
/// `SPA_MEDIA_TYPE_audio` and `SPA_MEDIA_SUBTYPE_raw` (`spa/param/format.h`).
pub const MEDIA_TYPE_AUDIO: u32 = 1;
pub const MEDIA_SUBTYPE_RAW: u32 = 1;
/// `SPA_FORMAT_mediaType`, `SPA_FORMAT_mediaSubtype`, `SPA_FORMAT_AUDIO_format` and `SPA_FORMAT_AUDIO_rate`.
pub const FORMAT_MEDIA_TYPE: u32 = 1;
pub const FORMAT_MEDIA_SUBTYPE: u32 = 2;
pub const FORMAT_AUDIO_FORMAT: u32 = 0x10001;
pub const FORMAT_AUDIO_RATE: u32 = 0x10003;
/// `SPA_AUDIO_FORMAT_F32_LE` (`spa/param/audio/raw.h`): 32-bit float samples, interleaved, little endian.
pub const AUDIO_FORMAT_F32_LE: u32 = 283;
/// `PW_DIRECTION_INPUT` (`pipewire/stream.h`): a capture stream.
pub const DIRECTION_INPUT: c_int = 0;
/// `PW_ID_ANY`.
pub const ID_ANY: u32 = 0xffff_ffff;
/// `PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_RT_PROCESS`.
pub const STREAM_FLAGS_CAPTURE: u32 = (1 << 0) | (1 << 2) | (1 << 4);
