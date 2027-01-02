//! The standard library (SPEC section 8, ADR 0007): packages written in Kachel and embedded in the
//! binary, plus intrinsics, which are functions implemented in Rust. An intrinsic is an item of its package;
//! its type is written as a signature (`signature`: a function type and an optional `where` clause, parsed
//! like an annotation). `kachel-sema` declares the items, `kachel-ir` runs the native functions.

/// The native implementation of an intrinsic: each operation is named here and run by the runtime (`kachel-rt`, ADR 0036).
#[derive(Debug, Clone, Copy, Hash)]
pub enum Native {
    Float(FloatOp),
    Math(MathOp),
    Str(StrOp),
    Color(ColorOp),
    Material(MaterialOp),
    Picture(PictureOp),
    Array(ArrayOp),
    Map(MapOp),
    Json(JsonOp),
    Re(ReOp),
    Fuzzy(FuzzyOp),
    Time(TimeOp),
    Proc(ProcOp),
    Fs(FsOp),
    Niri(NiriOp),
    Shell(ShellOp),
    Dbus(DbusOp),
    Icons(IconsOp),
    Polkit(PolkitOp),
    Cover(CoverOp),
    Http(HttpOp),
    Calls(CallsOp),
    Apps(AppsOp),
    Audio(AudioOp),
    Brightness(BrightnessOp),
    Clipboard(ClipboardOp),
    Lock(LockOp),
    Idle(IdleOp),
    Keyboard(KeyboardOp),
    System(SystemOp),
    Nightlight(NightlightOp),
    Settings(SettingsOp),
}

impl Native {
    /// Whether the intrinsic is the native read of a zero-argument source (ADR 0027): a `pub let` whose initializer calls
    /// it is a source, read at each use, and not a value set once.
    pub fn is_source(&self) -> bool {
        matches!(self, Native::Niri(op) if op.is_source())
    }
}

/// The operations of `kachel/niri` (M2 ticket #26, SPEC 9.4, ADR 0027). The sources are read by `*_raw` functions
/// that the package's lets call; the actions are public.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NiriOp {
    /// `outputs_raw(): a`: the enabled outputs, by name.
    Outputs,
    /// `monitors_raw(): a`: the connected monitors, also those that are off, by name (ADR 0094).
    Monitors,
    /// `workspaces_raw(): a`: the workspaces, by output and then by index.
    Workspaces,
    /// `windows_raw(): a`: the windows, by id.
    Windows,
    /// `focused_window_raw(): a`: the focused window, if any.
    FocusedWindow,
    /// `focus_workspace(id: int)`: an action that focuses the workspace with the id.
    FocusWorkspace,
    /// `focus_window(id: int)`: an action that focuses the window with the id.
    FocusWindow,
    /// `change_monitor_raw(name, changes, callback)`: an action that changes a monitor (ADR 0094). A change is a tuple of a kind,
    /// two integers and a float; the callback gets the error, which is empty if there is none.
    ChangeMonitor,
    /// `spawn(command: [string])`: an action that starts the program with its arguments, as a child of niri (ADR 0082).
    Spawn,
    /// `power_off_monitors()`: an action that switches every monitor off (niri's `PowerOffMonitors {}`, #312, ADR 0118).
    PowerOffMonitors,
    /// `keyboard_layouts_raw(): [(int, string, bool)]`: the configured layouts, as index, XKB name and whether it is the current one (#354).
    KeyboardLayouts,
    /// `switch_keyboard_layout_raw(index, callback)`: an action that switches to the layout `index`; the callback gets the error, which is
    /// empty if there is none (#354).
    SwitchKeyboardLayout,
}

impl NiriOp {
    /// Whether the operation is a source (the others are actions).
    pub fn is_source(self) -> bool {
        matches!(
            self,
            NiriOp::Outputs
                | NiriOp::Monitors
                | NiriOp::Workspaces
                | NiriOp::Windows
                | NiriOp::FocusedWindow
                | NiriOp::KeyboardLayouts
        )
    }
}

/// The operations of `std/time` (M2 ticket #24, ADR 0025). `now` is a source and `after` an action: the interpreter
/// gives them their semantics (sources and the event loop).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeOp {
    /// `now(interval: Duration): Time`: a source of the current time, refreshed every `interval`.
    Now,
    /// `format(t: Time, fmt: string): string`: strftime in the local zone.
    Format,
    /// `after(d: Duration, callback: fn() -> ()): ()`: an action that runs `callback` once, after `d`.
    After,
    /// `current(): Time`: the time now, for an action or a handler (ADR 0107). A service: it is an error in a binding.
    Current,
    /// `between(start: Time, end: Time): Duration`: `end - start`, negative when `end` is earlier (ADR 0107).
    Between,
    /// `plus(t: Time, d: Duration): Time`: the time `d` after `t` (ADR 0107).
    Plus,
}

/// The operations of `std/proc` (M2 ticket #25, SPEC 9.3, ADR 0026). The raw functions take the fields of
/// `proc.Options` and the argv; the Kachel functions of `std/proc` give them their public types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProcOp {
    /// `run_raw(argv, stdin, env, cwd): a`: a source, `Pending` until the process exits, then `Done(result)`.
    Run,
    /// `lines_raw(argv, stdin, env, cwd, keep): [string]`: a source of the last `keep` stdout lines of a restarted process.
    Lines,
    /// `spawn_raw(argv, stdin, env, cwd, callback)`: an action; the callback runs as a handler when the process exits.
    Spawn,
}

/// The operations of `std/http` (ADR 0125, #342, #343). `send_raw` is an action: it sends the request and calls the callback
/// as a handler, with the code of the answer (0 for an answer, else the number of the `Kind`), its status, its headers
/// as two arrays, its body, and the text of a problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HttpOp {
    /// `send_raw(method, url, names, values, body_kind, body, time, size, callback)`: a request of `method` (0 is `GET`,
    /// 1 to 4 are `POST`, `PUT`, `PATCH` and `DELETE`) to `url` with the headers and the body, within the limits.
    Send,
}

/// The operations of `kachel/media` (ADR 0104, #274). `cover_raw` is a source: the picture of an address, as a path, or
/// the empty string while it loads, when it failed and when there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoverOp {
    /// `cover_raw(url: string): string`: the local file of the picture at `url` (a `file://` address, or an `https` one
    /// that is loaded and cached), or `""`.
    Load,
}

/// The operations of `kachel/calls` (ADR 0111, #283). `offer` is checked by the checker: its function's types are
/// recorded, and the call is lowered to the offer with an adapter that decodes the arguments and encodes the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallsOp {
    /// `offer(target, name, f)`: the function `f` is offered under `name` at `target`, to be called from outside.
    Offer,
}

/// The operations of `kachel/dbus` (ADR 0102, #262, #263). `call_raw` is an action that calls a method and answers later as
/// a handler; `bytes_len` reads the length of a `Bytes` value. The sources are `property_raw` and `names_raw`, and
/// `on_signal_raw` is an action whose handler gets each signal that matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DbusOp {
    /// `call_raw(bus, service, path, interface, method, args, limit, callback)`: calls the method, and calls `callback` with
    /// the error name (empty if there is none), its message and the values of the answer.
    Call,
    /// `bytes_len(b: Bytes): int`: the number of bytes of the payload.
    BytesLen,
    /// `text_ok_raw(b: Bytes): bool`: whether the payload is valid UTF-8 (#301).
    TextOk,
    /// `text_raw(b: Bytes): string`: the text of the payload, empty when it is not UTF-8; `text_of` asks `text_ok_raw` first.
    Text,
    /// `bytes_raw(text: string): Bytes`: the UTF-8 bytes of the text (#301).
    BytesOf,
    /// `address_ok_raw(b: Bytes): bool`: whether the payload has the length of an address, 4 (IPv4) or 16 (IPv6) bytes.
    AddressOk,
    /// `address_raw(b: Bytes): string`: the text of an address of 4 or 16 bytes, empty for any other length; `address_text`
    /// asks `address_ok_raw` first.
    Address,
    /// `property_raw(bus, service, path, interface, name): [a]`: a source, with the value of the property as zero or one
    /// element (#263).
    Property,
    /// `names_raw(bus): [string]`: a source, the well-known names on the bus, sorted (#263).
    Names,
    /// `on_signal_raw(bus, service, path, interface, name, callback)`: an action; the callback runs as a handler with the
    /// sender, the path, the interface, the name and the arguments of each signal that matches (#263).
    OnSignal,
    /// `own_raw(name)`: an action that asks for the well-known name `name` (#265).
    Own,
    /// `owns_raw(name): bool`: a source, whether this shell owns the name now (#265).
    Owns,
    /// `serve_raw(bus, path, interface)`: an action that starts the object `path` with the interface `interface` on the bus
    /// `bus` (0 session, 1 system); the methods, properties and signals of the interface are added by the next natives,
    /// and `serve_end_raw` puts the object in place (#265, #297).
    Serve,
    /// `serve_method_raw(name, take_names, take_signatures, give_names, give_signatures, handler)`: adds a method to the
    /// interface that `serve_raw` started. The handler gets the sender and the arguments, and answers the error name
    /// (empty for none), its message and the values (#265).
    ServeMethod,
    /// `serve_later_raw(name, take_names, take_signatures, give_names, give_signatures, handler)`: adds a method whose
    /// handler gets the number of the open call, the sender and the arguments, and answers later with `answer_raw` (#297).
    ServeLater,
    /// `answer_raw(id, name, message, values)`: an action that answers the open call `id` of a method served with
    /// `serve_later_raw`, once (#297).
    Answer,
    /// `hold_raw(value)`: holds the descriptor of the value, true when it is held now (ADR 0116).
    Hold,
    /// `release_raw(value)`: closes the held descriptor of the value; anything else does nothing (ADR 0116).
    Release,
    /// `serve_property_raw(name, value)`: adds a property with its value (#265).
    ServeProperty,
    /// `serve_signal_raw(name, arg_names, arg_signatures)`: adds a signal (#265).
    ServeSignal,
    /// `serve_end_raw()`: puts the object that `serve_raw` started in place, or refuses it with a warning (#265).
    ServeEnd,
    /// `set_property_raw(bus, path, interface, name, value)`: an action that sets a property of a served object (#265, #297).
    SetProperty,
    /// `emit_raw(bus, path, interface, name, args)`: an action that sends a signal of a served object (#265, #297).
    Emit,
}

/// The operations of `kachel/icons` (ADR 0106). Both are plain functions: the lookup keeps its cache in the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconsOp {
    /// `find_raw(dir, theme, name, size, scale): (bool, string)`: the file of the icon, if found; `dir` is searched
    /// first when it is not empty.
    Find,
    /// `may_read_settings_raw(): bool`: whether the settings of the user may be read: not in a headless run unless
    /// `KACHEL_ICON_DIRS` is set.
    MaySettings,
    /// `pixels_raw(data, width, height, stride, layout, side): Bytes`: the value of a picture made of the pixels `data`
    /// (ADR 0106, M13); `layout` is the tag of `PixelLayout`, 0 `Rgb`, 1 `Rgba`, 2 `Argb`.
    Pixels,
    /// `png_raw(data, side): Bytes`: the value of a picture made of the PNG file `data`, scaled down to `side` (ADR 0106,
    /// #272).
    Png,
    /// `broken_raw(reason): Bytes`: a broken picture with the reason of the program (ADR 0106, #268); the reason is cut.
    Broken,
}

/// The operations of `kachel/polkit` (ADR 0121, #351): the reads of the user of the run and of the names that polkit's details
/// need, and the conversation with polkit's helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PolkitOp {
    /// `uid_raw(): int`: the user id of the run.
    Uid,
    /// `user_name_raw(uid): string`: the name of the user, or the empty text.
    UserName,
    /// `comm_raw(pid): string`: the name of the process, or the empty text.
    Comm,
    /// `session_raw(): string`: the session of the run, for polkit's subject.
    Session,
    /// `locale_raw(): string`: the locale of the messages of polkit.
    Locale,
    /// `talk_raw(user, cookie, callback): int`: opens the conversation with the helper (an action); -1 when there is none.
    Talk,
    /// `send_raw(id, line): bool`: answers the open prompt with `line` (an action).
    Send,
    /// `stop_raw(id)`: ends the conversation (an action).
    Stop,
}

/// The operations of `kachel/apps` (ADR 0112, #285). `List` is a source (the list of the programs, empty until the first
/// reading); `Plan` is a function (the argv or the D-Bus call of a start, or the error); `Report` is an action that writes
/// its text to the program log (the error of a D-Bus call).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppsOp {
    /// `list_raw(): [(...)]`: the programs that are shown, one tuple each (see `kachel/apps`).
    List,
    /// `plan_raw(id, action, terminal): (int, string, [string])`: kind 0 an error (the text), 1 an argv (the list), 2 a
    /// D-Bus call (the object path, and the id and the action in the list).
    Plan,
    /// `report_raw(text)`: writes the text to the program log as a D-Bus warning (W0021).
    Report,
}

/// The operations of `kachel/audio` (ADR 0113, #287, #288). `Listing` is a source: the listing of the devices and streams, empty and
/// not connected while PipeWire is away. `Set` is an action of the package's setters: it is a function that returns the error
/// text, or `""` when the set was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioOp {
    /// `listing_raw(): (bool, [...], [...])`: whether PipeWire answers, the devices and the streams, one tuple each.
    Listing,
    /// `set_raw(what, id, value): string`: what to set (0 a volume, 1 a mute with 1.0 or 0.0, 2 the default with 0.0), the id
    /// and the value; the result is `""` or the error.
    Set,
    /// `spectrum_raw(bands, rate): [float]`: a source, the levels of the bands of the default output, 0.0 to 1.0, low to high
    /// (ADR 0113, amended for M17, #355). The reader starts with the first reader of the call and stops with the last.
    Spectrum,
    /// `cards_raw(): ([...], [...])`: the cards with their profiles, and per device its card and its ports (ADR 0113, #330).
    Cards,
    /// `set_route_raw(what, id, other, value): string`: what to set (0 a card's profile, 1 a device's port, 2 a device's balance,
    /// 3 a stream's device, -1 for the default), the id, the other id and the value; the result is `""` or the error.
    Route,
}

/// The operations of `kachel/brightness` (ADR 0114, #291). `Listing` is a source: the displays, sorted, with their value and
/// maximum. `Begin` and `Done` are the two halves of a set: a set asks for a level and ends when its answer comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrightnessOp {
    /// `listing_raw(): [(string, float, int, string)]`: the displays, as name, value, maximum level and output (empty when not known).
    Listing,
    /// `begin_raw(name, value): (int, int, string, int)`: tag 0 refused with the kind (a code of `Kind`) and the text, 1 ask logind
    /// for the level (the last value), 2 done already (the fake).
    Begin,
    /// `done_raw(name)`: an answer of logind for `name`, whatever it was; the last one reads the displays again.
    Done,
    /// `ddc_set_raw(name, level, callback)`: an action that asks the external monitor `name` for `level`; the callback runs
    /// later with (tag, code, text) as the `finish` of the package reads them (tag 0 is refused with the code, 1 is done).
    Monitor,
    /// `external_raw(): int`: the state of the rights of the external monitors (0 unknown, 1 ready, 2 no bus, 3 not allowed).
    External,
}

/// The operations of `kachel/system` (ADR 0121, #344). Both are sources: `cpu_raw` and `memory_raw` take the interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemOp {
    /// `cpu_raw(every: Duration): (bool, float, [float])`: whether a value is there, the load, and the load of each core.
    Cpu,
    /// `memory_raw(every: Duration): (bool, int, int, int, int, int)`: whether a value is there, then total, used, available,
    /// swap total and swap used, in bytes.
    Memory,
    /// `processes_raw(every: Duration): [(int, int, string, string, string, float, int)]`: the processes, by number, as number,
    /// start, name, command, user, share and resident bytes (ADR 0121, #346).
    Processes,
    /// `stop_raw(pid: int, start: int): (int, string)`: an action that sends SIGTERM to the process (ADR 0121, #346). The code is
    /// 0 sent, 1 gone, 2 not allowed, 3 refused (with its text). Not in a binding (E0510).
    Stop,
    /// `force_raw(pid: int, start: int): (int, string)`: an action that sends SIGKILL, with the answers of `Stop`.
    Force,
    /// `graphics_raw(every: Duration)`: the cards, as (name, driver, load is there, load, total is there, total, used is there,
    /// used), the memory in bytes (ADR 0121, #345).
    Graphics,
    /// `temperatures_raw(every: Duration)`: the sensors, as (name, part, celsius, high is there, high, critical is there, critical).
    Temperatures,
    /// `fans_raw(every: Duration)`: the fans, as (name, part, rpm).
    Fans,
    /// `traffic_raw(every: Duration)`: the adapters, as (name, received bytes per second, sent bytes per second).
    Traffic,
    /// `disks_raw(every: Duration)`: the disks, as (mount point, device, file system type, total, used, available), in bytes.
    Disks,
}

/// The operations of `kachel/clipboard` (ADR 0115, #292). `Entries` is a source: the history, newest first, as tuples of id, kind
/// (0 text, 1 picture), size, text, width, height, whether a preview is there, and the preview. `Put`, `Remove`, `Clear` and
/// `SetLimits` are actions: each is an error inside a binding (E0510).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipboardOp {
    /// `entries_raw(): [(int, int, int, string, int, int, bool, Bytes)]`: the entries, newest first.
    Entries,
    /// `put_raw(id)`: an action that puts the entry on the clipboard, and moves it to the top.
    Put,
    /// `remove_raw(id)`: an action that deletes the entry from the history.
    Remove,
    /// `clear_raw()`: an action that deletes every entry from the history.
    Clear,
    /// `set_limits_raw(entries, total, entry)`: an action that sets the limits and trims the history at once.
    SetLimits,
}

/// The operations of `kachel/keyboard` (ADR 0121, #354). `CapsLock` is a source: the light of Caps Lock, as -1 when no keyboard
/// reports one, 0 when it is off and 1 when it is on. Nothing is read until a program follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyboardOp {
    /// `caps_lock_raw(): int`: -1 for none, 0 off, 1 on.
    CapsLock,
}

/// The operations of `kachel/idle` (ADR 0118, #311). `LongerThan` is a source: whether the user has been idle for the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdleOp {
    /// `longer_than_raw(time: Duration): bool`: a source, whether the user has done nothing for `time`.
    LongerThan,
}

/// The operations of `kachel/settings` (ADR 0121, point 6, #340). Both are pure text to text: the package decodes and checks the
/// text it gets. A text that is no JSON object comes back as it is (`Merge`) or as "" (`Write`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsOp {
    /// `merge_raw(file: string, defaults: string): string`: the text of the file with each top-level field of the defaults
    /// that the file does not have added; the fields of the file stay, unknown ones too.
    Merge,
    /// `write_raw(file: string, before: string, next: string, defaults: string): string`: the text of the file after a change
    /// from `before` to `next` (both encoded values): only what changed is written, unknown fields stay, and a top-level field
    /// equal to its default is left out.
    Write,
}

/// The operations of `kachel/nightlight` (ADR 0121, #347). `Temperature` and `Problem` are sources; `Set` and `Off` are actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NightlightOp {
    /// `temperature_raw(): (bool, int)`: whether the night light is on, and the temperature that is wanted.
    Temperature,
    /// `problem_raw(): (int, string)`: the kind (-1 none, 0 Missing, 1 Taken) and the text of the problem.
    Problem,
    /// `set_raw(kelvin: int, over: Duration)`: an action that glides the colours to the temperature.
    Set,
    /// `off_raw()`: an action that gives the colours back at once.
    Off,
}

/// The operations of `kachel/lock` (ADR 0117, #307). `Claim`, `Check` and `Linger` are actions that work only in `kachel lock` (E0518);
/// `Open` opens the lock surface of an output, from `screen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LockOp {
    /// `claim_raw(): bool`: true for the first call of a run, which may open the screens; a second one gives W0029 and false.
    Claim,
    /// `open_raw(output, root)`: opens the lock surface of the output, over everything.
    Open,
    /// `check_raw(password, callback)`: checks the password; the callback runs later as a handler with granted and the text.
    Check,
    /// `linger_raw(d)`: the leaving motion after a grant, in ms (clamped to 1 s); outside `kachel lock` E0518.
    Linger,
    /// `start_argv_raw(program): [string]`: the argv that starts `kachel lock` for the program (ADR 0117, #310), an action.
    StartArgv,
}

/// The operations of `std/fs` (ADR 0093). The Kachel functions of the package give them their public types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FsOp {
    /// `read_raw(path): (bool, string)`: the text of a small file now, or the error; not in a binding.
    Read,
    /// `write_raw(path, text, callback)`: an action; the callback runs as a handler with the error, empty if there is none.
    Write,
    /// `watch_raw(path): (bool, string)`: a source of what `read_raw` gives.
    Watch,
    /// `list_raw(path): (bool, string, [(string, int, Time)])`: a source of the entries of a directory.
    List,
    /// `dir_raw(which): string`: a directory of the user.
    Dir,
}

/// The operations of `kachel/shell` (M2 ticket #28, SPEC 10.6, ADR 0030). All are actions: the interpreter opens the
/// surfaces and calls the callbacks of the output watchers (`bar_raw` takes the tag of the anchor, Top 0 and Bottom 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellOp {
    /// `bar_raw(output, anchor, height, root)`: opens a bar on the output with the root element; `anchor` is its tag.
    Bar,
    /// `move_bar_raw(output, from, to)`: moves the bars of the output at the edge `from` to the edge `to`, in place (ADR 0120).
    MoveBar,
    /// `each_output_raw(callback)`: calls the callback for every output, and again when one appears.
    EachOutput,
    /// `on_change_raw(read, f)`: calls `f` as a handler with each new value of `read()`.
    OnChange,
    /// `activation_token_raw(f)`: calls `f` later as a handler with the token, or "" for none (ADR 0103, point 5).
    ActivationToken,
}

/// The operations of `kachel/material` that read a picture (ADR 0092). They run as services, beside the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureOp {
    /// `picture_raw(path): (int, string, Color)`: a source of the color of a picture.
    Color,
    /// `load_picture_raw(path, callback)`: an action; the callback runs as a handler with the color of the picture.
    Load,
}

/// The operations of `kachel/material` (ADR 0092).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaterialOp {
    /// `scheme_raw(color, style): Scheme`
    Scheme,
}

/// The operations of `std/color` (ADR 0092). A color is one word, and none of them panics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorOp {
    /// `mix(a: Color, b: Color, t: float): Color`
    Mix,
    /// `opacity(c: Color, alpha: float): Color`
    Opacity,
    /// `lighter(c: Color, amount: float): Color`
    Lighter,
    /// `darker(c: Color, amount: float): Color`
    Darker,
    /// `parse_raw(s: string): (bool, Color)`
    Parse,
}

/// The operations of `std/re` (M2 ticket #23, ADR 0021). A `Regex` is compiled by `compile`; the others take one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReOp {
    /// `compile(pattern: string): Result[Regex, string]`
    Compile,
    /// `is_match(r: Regex, s: string): bool`
    IsMatch,
    /// `find(r: Regex, s: string): Option[string]`
    Find,
    /// `find_all(r: Regex, s: string): [string]`
    FindAll,
    /// `captures(r: Regex, s: string): Option[[Option[string]]]`
    Captures,
    /// `named(r: Regex, s: string): Option[Map[string, string]]`
    Named,
    /// `replace(r: Regex, s: string, with: string): string`
    Replace,
    /// `split(r: Regex, s: string): [string]`
    Split,
}

/// The operations of `std/fuzzy` (#284, ADR 0112). `rank` is the matching and ranking of `search`, which is Kachel code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FuzzyOp {
    /// `rank(query: string, texts: [[string]]): [(int, int, [[int]])]`: the entries that match, as (index, score,
    /// positions per text), best score first.
    Rank,
}

/// The operations of `std/json` (M2 ticket #22). `decode` is never run as a function: the checker records the
/// type of each call, and the call is lowered to a decoding that knows that type (ADR 0020).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JsonOp {
    /// `encode(v: a): string where serde a`: the compact JSON text of the value.
    Encode,
    /// `decode(s: string): Result[a, string] where serde a`: the value of the type the call expects.
    Decode,
}

/// The float to float operations of `std/math` (M1 ticket #13): one float argument, except `Pow` and `Atan2`, which take
/// two (`a[0]` first). Each is the Rust method of the same meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FloatOp {
    Sqrt,
    /// `pow(x, y)`: `x.powf(y)`.
    Pow,
    Floor,
    Ceil,
    Round,
    Trunc,
    Abs,
    Sin,
    Cos,
    Tan,
    Exp,
    Ln,
    Log10,
    /// `atan2(y, x)`: `y.atan2(x)`.
    Atan2,
}

/// The operations of `std/math` that are not float to float (M1 ticket #13). Wrapping operations use two's
/// complement and never panic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MathOp {
    /// `is_nan(x: float): bool`
    IsNan,
    /// `is_finite(x: float): bool`
    IsFinite,
    /// `wrapping_add(a: int, b: int): int`
    WrappingAdd,
    /// `wrapping_sub(a: int, b: int): int`
    WrappingSub,
    /// `wrapping_mul(a: int, b: int): int`
    WrappingMul,
    /// `noise(p: Vec2): float`: value noise from 0 to 1 (ADR 0084, #190).
    Noise,
}

/// The operations of `std/str` (M1 ticket #13). Indices and lengths count Unicode scalar values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StrOp {
    Len,
    Contains,
    StartsWith,
    EndsWith,
    /// `find_at(s, sub): int`: the index of the first `sub`, or -1.
    FindAt,
    /// `slice(s, start, end): string`, panics (E0503) when out of range or `start > end`.
    Slice,
    Split,
    Lines,
    Join,
    Trim,
    TrimStart,
    TrimEnd,
    Upper,
    Lower,
    Replace,
    Repeat,
    Chars,
    /// `parse_int_raw(s): (bool, int)`
    ParseInt,
    /// `parse_float_raw(s): (bool, float)`
    ParseFloat,
}

/// The operations of `std/array` that call for host code (M1 ticket #13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArrayOp {
    /// `slice(xs, start, end): [a]`, panics (E0503) when out of range or `start > end`.
    Slice,
    /// `sort_by(xs, less): [a]`: a stable merge sort that calls `less`.
    SortBy,
}

/// The operations of `Map[k, v]` (M1 ticket #11). Keys need `hash`, which the signature states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MapOp {
    /// `new(): Map[k, v]`
    New,
    /// `from(pairs: [(k, v)]): Map[k, v]`, later pairs replace earlier ones with the same key.
    From,
    /// `has(m, k): bool`
    Has,
    /// `fetch(m, k): v`: the value of a key that is present. `get` (in Kachel) checks with `has` first.
    Fetch,
    /// `insert(m, k, v): Map[k, v]`
    Insert,
    /// `remove(m, k): Map[k, v]`
    Remove,
    /// `len(m): int`
    Len,
    /// `keys(m): [k]`, in insertion order.
    Keys,
    /// `values(m): [v]`, in insertion order.
    Values,
}

/// One intrinsic: `package` is the import path of its package, `signature` a function type with an
/// optional `where` clause (for example `fn(Map[k, v], k) -> bool where hash k`). A `public` intrinsic is
/// visible to importers; the others are helpers of their package. `doc` is shown in the package's reference
/// and must not be empty.
pub struct Intrinsic {
    pub package: &'static str,
    pub name: &'static str,
    pub signature: &'static str,
    pub native: Native,
    pub public: bool,
    pub doc: &'static str,
}

/// A function with vector forms (ADR 0084, #190). A call whose arguments include a known vector takes the form of that
/// vector's size: `forms[0]` for `Vec2`, `forms[1]` for `Vec3`, `forms[2]` for `Vec4`. The form names are items of the
/// same package; `name` is the public name. With `vector_only`, the public item is the `Vec2` form (`forms[0]` is
/// `name`) and it has no number form: a call without a known vector is E0344. The public `min` and `max` are builtins,
/// so their package is the prelude, which holds the forms as private functions.
pub struct VectorForms {
    pub package: &'static str,
    pub name: &'static str,
    pub forms: [&'static str; 3],
    pub vector_only: bool,
}

/// The functions with vector forms of the standard packages (ADR 0084, #190). The public `min` and `max` are builtins:
/// their entries name the prelude, which holds the forms.
pub const VECTOR_FORMS: &[VectorForms] = &[
    VectorForms { package: "std/math", name: "mix", forms: ["mix2", "mix3", "mix4"], vector_only: false },
    VectorForms { package: "std/math", name: "clamp", forms: ["clamp2", "clamp3", "clamp4"], vector_only: false },
    VectorForms {
        package: "std/prelude",
        name: "min",
        forms: ["min_vec2", "min_vec3", "min_vec4"],
        vector_only: false,
    },
    VectorForms {
        package: "std/prelude",
        name: "max",
        forms: ["max_vec2", "max_vec3", "max_vec4"],
        vector_only: false,
    },
    VectorForms { package: "std/math", name: "step", forms: ["step2", "step3", "step4"], vector_only: false },
    VectorForms {
        package: "std/math",
        name: "smoothstep",
        forms: ["smoothstep2", "smoothstep3", "smoothstep4"],
        vector_only: false,
    },
    VectorForms { package: "std/math", name: "fract", forms: ["fract2", "fract3", "fract4"], vector_only: false },
    VectorForms { package: "std/math", name: "length", forms: ["length", "length3", "length4"], vector_only: true },
    VectorForms {
        package: "std/math",
        name: "normalize",
        forms: ["normalize", "normalize3", "normalize4"],
        vector_only: true,
    },
    VectorForms {
        package: "std/math",
        name: "distance",
        forms: ["distance", "distance3", "distance4"],
        vector_only: true,
    },
    VectorForms { package: "std/math", name: "dot", forms: ["dot", "dot3", "dot4"], vector_only: true },
    VectorForms { package: "std/math", name: "abs", forms: ["abs2", "abs3", "abs4"], vector_only: false },
    VectorForms { package: "std/math", name: "fabs", forms: ["fabs2", "fabs3", "fabs4"], vector_only: false },
    VectorForms { package: "std/math", name: "floor", forms: ["floor2", "floor3", "floor4"], vector_only: false },
    VectorForms { package: "std/math", name: "ceil", forms: ["ceil2", "ceil3", "ceil4"], vector_only: false },
    VectorForms { package: "std/math", name: "round", forms: ["round2", "round3", "round4"], vector_only: false },
    VectorForms { package: "std/math", name: "trunc", forms: ["trunc2", "trunc3", "trunc4"], vector_only: false },
    VectorForms { package: "std/math", name: "sqrt", forms: ["sqrt2", "sqrt3", "sqrt4"], vector_only: false },
    VectorForms { package: "std/math", name: "sin", forms: ["sin2", "sin3", "sin4"], vector_only: false },
    VectorForms { package: "std/math", name: "cos", forms: ["cos2", "cos3", "cos4"], vector_only: false },
    VectorForms { package: "std/math", name: "exp", forms: ["exp2", "exp3", "exp4"], vector_only: false },
];

/// One standard package: its import path and its source files (file name, text).
pub struct StdPackage {
    pub path: &'static str,
    pub files: &'static [(&'static str, &'static str)],
}

/// The import path of the prelude. It is not importable: its names are in every package already.
pub const PRELUDE_PATH: &str = "std/prelude";

/// The import path of `kachel/palette` (M6-09, ADR 0076): the palette as `Color` constants.
pub const PALETTE_PATH: &str = "kachel/palette";

/// The import path of `kachel/calls` (ADR 0111, #283): the functions of the shell that other programs call.
pub const CALLS_PATH: &str = "kachel/calls";

/// The standard packages. The prelude is loaded with every program (see `kachel-sema`).
pub const PACKAGES: &[StdPackage] = &[
    StdPackage { path: PRELUDE_PATH, files: &[("prelude.kl", include_str!("../std/prelude/prelude.kl"))] },
    StdPackage { path: "std/math", files: &[("math.kl", include_str!("../std/math/math.kl"))] },
    StdPackage { path: "std/map", files: &[("map.kl", include_str!("../std/map/map.kl"))] },
    StdPackage { path: "std/array", files: &[("array.kl", include_str!("../std/array/array.kl"))] },
    StdPackage { path: "std/str", files: &[("str.kl", include_str!("../std/str/str.kl"))] },
    StdPackage { path: "std/color", files: &[("color.kl", include_str!("../std/color/color.kl"))] },
    StdPackage { path: "std/option", files: &[("option.kl", include_str!("../std/option/option.kl"))] },
    StdPackage { path: "std/result", files: &[("result.kl", include_str!("../std/result/result.kl"))] },
    StdPackage { path: "std/json", files: &[("json.kl", include_str!("../std/json/json.kl"))] },
    StdPackage { path: "std/re", files: &[("re.kl", include_str!("../std/re/re.kl"))] },
    StdPackage { path: "std/fuzzy", files: &[("fuzzy.kl", include_str!("../std/fuzzy/fuzzy.kl"))] },
    StdPackage { path: "std/time", files: &[("time.kl", include_str!("../std/time/time.kl"))] },
    StdPackage { path: "std/proc", files: &[("proc.kl", include_str!("../std/proc/proc.kl"))] },
    StdPackage { path: "std/fs", files: &[("fs.kl", include_str!("../std/fs/fs.kl"))] },
    StdPackage { path: "kachel/niri", files: &[("niri.kl", include_str!("../kachel/niri/niri.kl"))] },
    StdPackage { path: "kachel/material", files: &[("material.kl", include_str!("../kachel/material/material.kl"))] },
    StdPackage { path: "kachel/shell", files: &[("shell.kl", include_str!("../kachel/shell/shell.kl"))] },
    StdPackage { path: "kachel/lock", files: &[("lock.kl", include_str!("../kachel/lock/lock.kl"))] },
    StdPackage { path: "kachel/dbus", files: &[("dbus.kl", include_str!("../kachel/dbus/dbus.kl"))] },
    StdPackage { path: "kachel/power", files: &[("power.kl", include_str!("../kachel/power/power.kl"))] },
    StdPackage { path: "kachel/region", files: &[("region.kl", include_str!("../kachel/region/region.kl"))] },
    StdPackage {
        path: "kachel/bluetooth",
        files: &[("bluetooth.kl", include_str!("../kachel/bluetooth/bluetooth.kl"))],
    },
    StdPackage {
        path: "kachel/network",
        files: &[
            ("network.kl", include_str!("../kachel/network/network.kl")),
            ("address.kl", include_str!("../kachel/network/address.kl")),
            ("profile.kl", include_str!("../kachel/network/profile.kl")),
            ("trial.kl", include_str!("../kachel/network/trial.kl")),
            ("enterprise.kl", include_str!("../kachel/network/enterprise.kl")),
            ("wireguard.kl", include_str!("../kachel/network/wireguard.kl")),
            ("vpn.kl", include_str!("../kachel/network/vpn.kl")),
            ("settings.kl", include_str!("../kachel/network/settings.kl")),
            ("hotspot.kl", include_str!("../kachel/network/hotspot.kl")),
        ],
    },
    StdPackage { path: "kachel/keyboard", files: &[("keyboard.kl", include_str!("../kachel/keyboard/keyboard.kl"))] },
    StdPackage { path: "kachel/icons", files: &[("icons.kl", include_str!("../kachel/icons/icons.kl"))] },
    StdPackage { path: "kachel/polkit", files: &[("polkit.kl", include_str!("../kachel/polkit/polkit.kl"))] },
    StdPackage { path: "kachel/apps", files: &[("apps.kl", include_str!("../kachel/apps/apps.kl"))] },
    StdPackage { path: "kachel/audio", files: &[("audio.kl", include_str!("../kachel/audio/audio.kl"))] },
    StdPackage { path: "kachel/idle", files: &[("idle.kl", include_str!("../kachel/idle/idle.kl"))] },
    StdPackage { path: "kachel/system", files: &[("system.kl", include_str!("../kachel/system/system.kl"))] },
    StdPackage { path: "kachel/settings", files: &[("settings.kl", include_str!("../kachel/settings/settings.kl"))] },
    StdPackage {
        path: "kachel/nightlight",
        files: &[
            ("nightlight.kl", include_str!("../kachel/nightlight/nightlight.kl")),
            ("sun.kl", include_str!("../kachel/nightlight/sun.kl")),
        ],
    },
    StdPackage {
        path: "kachel/clipboard",
        files: &[("clipboard.kl", include_str!("../kachel/clipboard/clipboard.kl"))],
    },
    StdPackage {
        path: "kachel/brightness",
        files: &[("brightness.kl", include_str!("../kachel/brightness/brightness.kl"))],
    },
    StdPackage {
        path: "kachel/notifications",
        files: &[("notifications.kl", include_str!("../kachel/notifications/notifications.kl"))],
    },
    StdPackage {
        path: "kachel/tray",
        files: &[
            ("tray.kl", include_str!("../kachel/tray/tray.kl")),
            ("menu.kl", include_str!("../kachel/tray/menu.kl")),
        ],
    },
    StdPackage { path: "std/http", files: &[("http.kl", include_str!("../std/http/http.kl"))] },
    StdPackage { path: "kachel/media", files: &[("media.kl", include_str!("../kachel/media/media.kl"))] },
    StdPackage { path: "kachel/markup", files: &[("markup.kl", include_str!("../kachel/markup/markup.kl"))] },
    StdPackage { path: PALETTE_PATH, files: &[("palette.kl", include_str!("../kachel/palette/palette.kl"))] },
    StdPackage { path: CALLS_PATH, files: &[("calls.kl", include_str!("../kachel/calls/calls.kl"))] },
];

/// The intrinsics of all standard packages.
pub const INTRINSICS: &[Intrinsic] = &[
    Intrinsic {
        package: "kachel/settings",
        name: "merge_raw",
        signature: "fn(string, string) -> string",
        native: Native::Settings(SettingsOp::Merge),
        public: false,
        doc: "The text of a settings file over its defaults, as an encoded record (ADR 0121, #340). Used by `read`.",
    },
    Intrinsic {
        package: "kachel/settings",
        name: "write_raw",
        signature: "fn(string, string, string, string) -> string",
        native: Native::Settings(SettingsOp::Write),
        public: false,
        doc: "The text of a settings file after a change, which writes only what changed (ADR 0121, #340). Used by `change`.",
    },
    Intrinsic {
        package: "kachel/system",
        name: "cpu_raw",
        signature: "fn(Duration) -> (bool, float, [float])",
        native: Native::System(SystemOp::Cpu),
        public: false,
        doc: "The source of `cpu`: whether the load is there, the load of the processor, and the load of each online core (ADR 0121). A time under 100 ms counts as 100 ms.",
    },
    Intrinsic {
        package: "kachel/system",
        name: "processes_raw",
        signature: "fn(Duration) -> [(int, int, string, string, string, float, int)]",
        native: Native::System(SystemOp::Processes),
        public: false,
        doc: "The source of `processes`: the processes by number, as number, start, name, command, user, share and resident bytes (ADR 0121, #346). A time under 500 ms counts as 500 ms.",
    },
    Intrinsic {
        package: "kachel/system",
        name: "stop_raw",
        signature: "fn(int, int) -> (int, string)",
        native: Native::System(SystemOp::Stop),
        public: false,
        doc: "The action of `stop`: sends SIGTERM to the process with the number and start, and answers the code (0 sent, 1 gone, 2 not allowed, 3 refused) with its text (ADR 0121, #346).",
    },
    Intrinsic {
        package: "kachel/system",
        name: "force_raw",
        signature: "fn(int, int) -> (int, string)",
        native: Native::System(SystemOp::Force),
        public: false,
        doc: "The action of `force`: sends SIGKILL to the process with the number and start, with the answers of `stop_raw` (ADR 0121, #346).",
    },
    Intrinsic {
        package: "kachel/system",
        name: "memory_raw",
        signature: "fn(Duration) -> (bool, int, int, int, int, int)",
        native: Native::System(SystemOp::Memory),
        public: false,
        doc: "The source of `memory`: whether the memory is there, then total, used, available, swap total and swap used, in bytes (ADR 0121). A time under 100 ms counts as 100 ms.",
    },
    Intrinsic {
        package: "kachel/system",
        name: "graphics_raw",
        signature: "fn(Duration) -> [(string, string, bool, float, bool, int, bool, int)]",
        native: Native::System(SystemOp::Graphics),
        public: false,
        doc: "The source of `graphics`: the cards, each as name, driver, whether the load is there and the load, whether the memory total is there and the total, and the same for the used memory (ADR 0121, #345). A time under 100 ms counts as 100 ms.",
    },
    Intrinsic {
        package: "kachel/system",
        name: "temperatures_raw",
        signature: "fn(Duration) -> [(string, string, float, bool, float, bool, float)]",
        native: Native::System(SystemOp::Temperatures),
        public: false,
        doc: "The source of `temperatures`: each sensor as name, part, celsius, whether the high limit is there and it, and whether the critical limit is there and it (ADR 0121, #345).",
    },
    Intrinsic {
        package: "kachel/system",
        name: "fans_raw",
        signature: "fn(Duration) -> [(string, string, int)]",
        native: Native::System(SystemOp::Fans),
        public: false,
        doc: "The source of `fans`: each fan as name, part and revolutions per minute (ADR 0121, #345). A time under 100 ms counts as 100 ms.",
    },
    Intrinsic {
        package: "kachel/system",
        name: "traffic_raw",
        signature: "fn(Duration) -> [(string, float, float)]",
        native: Native::System(SystemOp::Traffic),
        public: false,
        doc: "The source of `traffic`: each adapter as name, received and sent bytes per second; an adapter that is new has none until the next sample (ADR 0121, #345). A time under 100 ms counts as 100 ms.",
    },
    Intrinsic {
        package: "kachel/system",
        name: "disks_raw",
        signature: "fn(Duration) -> [(string, string, string, int, int, int)]",
        native: Native::System(SystemOp::Disks),
        public: false,
        doc: "The source of `disks`: each real file system as mount point, device, type, total, used and available bytes (ADR 0121, #345). A time under 100 ms counts as 100 ms.",
    },
    Intrinsic {
        package: "std/fs",
        name: "read_raw",
        signature: "fn(string) -> (bool, string)",
        native: Native::Fs(FsOp::Read),
        public: false,
        doc: "Whether the file at the path can be read, and its text, or the error if not; used by `read`.",
    },
    Intrinsic {
        package: "std/fs",
        name: "write_raw",
        signature: "fn(string, string, fn(string) -> ()) -> ()",
        native: Native::Fs(FsOp::Write),
        public: false,
        doc: "Writes the text to the path and calls the callback with the error, empty if there is none; used by `write`.",
    },
    Intrinsic {
        package: "std/fs",
        name: "watch_raw",
        signature: "fn(string) -> (bool, string)",
        native: Native::Fs(FsOp::Watch),
        public: false,
        doc: "The source of `watch`: whether the file can be read, and its text, or the error if not.",
    },
    Intrinsic {
        package: "std/fs",
        name: "list_raw",
        signature: "fn(string) -> (bool, string, [(string, int, Time)])",
        native: Native::Fs(FsOp::List),
        public: false,
        doc: "The source of `list`: whether the directory can be read, the error if not, and its entries by name: the name, the kind (0 a file, 1 a directory, 2 anything else) and the time of the last change.",
    },
    Intrinsic {
        package: "std/fs",
        name: "dir_raw",
        signature: "fn(int) -> string",
        native: Native::Fs(FsOp::Dir),
        public: false,
        doc: "A directory of the user: state 0, config 1, cache 2, home 3.",
    },
    Intrinsic {
        package: "kachel/polkit",
        name: "talk_raw",
        signature: "fn(string, string, fn(string, string) -> ()) -> int",
        native: Native::Polkit(PolkitOp::Talk),
        public: false,
        doc: "The action of the conversation with polkit's helper for `user` and `cookie`: each line of the helper calls the callback with its tag and text, and the end calls it with `END`. -1 when there is no helper (a headless run has none unless `KACHEL_POLKIT_HELPER` names one). Not allowed in a binding (E0510).",
    },
    Intrinsic {
        package: "kachel/polkit",
        name: "send_raw",
        signature: "fn(int, string) -> bool",
        native: Native::Polkit(PolkitOp::Send),
        public: false,
        doc: "The action that answers the open prompt of conversation `id` with the line. False when the line has a line end or a NUL, or there is no such conversation.",
    },
    Intrinsic {
        package: "kachel/polkit",
        name: "stop_raw",
        signature: "fn(int) -> ()",
        native: Native::Polkit(PolkitOp::Stop),
        public: false,
        doc: "The action that ends conversation `id`: its helper is terminated and reaped. A conversation that is gone changes nothing.",
    },
    Intrinsic {
        package: "kachel/polkit",
        name: "uid_raw",
        signature: "fn() -> int",
        native: Native::Polkit(PolkitOp::Uid),
        public: false,
        doc: "The user id of the run.",
    },
    Intrinsic {
        package: "kachel/polkit",
        name: "user_name_raw",
        signature: "fn(int) -> string",
        native: Native::Polkit(PolkitOp::UserName),
        public: false,
        doc: "The name of the user with the id, or the empty text.",
    },
    Intrinsic {
        package: "kachel/polkit",
        name: "session_raw",
        signature: "fn() -> string",
        native: Native::Polkit(PolkitOp::Session),
        public: false,
        doc: "The session of the run from `XDG_SESSION_ID`, or the empty text (the package then asks logind).",
    },
    Intrinsic {
        package: "kachel/polkit",
        name: "locale_raw",
        signature: "fn() -> string",
        native: Native::Polkit(PolkitOp::Locale),
        public: false,
        doc: "The locale of the messages (`LC_ALL`, `LC_MESSAGES` or `LANG`), else `C`.",
    },
    Intrinsic {
        package: "kachel/polkit",
        name: "comm_raw",
        signature: "fn(string) -> string",
        native: Native::Polkit(PolkitOp::Comm),
        public: false,
        doc: "The name of the process with the id, or the empty text when it is gone.",
    },
    Intrinsic {
        package: "kachel/icons",
        name: "find_raw",
        signature: "fn(string, string, string, int, float) -> (bool, string)",
        native: Native::Icons(IconsOp::Find),
        public: false,
        doc: "The file of the icon `name` at `size` pixels on an output of scale `scale` in `theme`: whether it is found, and its path or the empty text. `dir` is searched first if not empty.",
    },
    Intrinsic {
        package: "kachel/icons",
        name: "may_read_settings_raw",
        signature: "fn() -> bool",
        native: Native::Icons(IconsOp::MaySettings),
        public: false,
        doc: "Whether the settings of the user may be read: not in a headless run without `KACHEL_ICON_DIRS`.",
    },
    Intrinsic {
        package: "kachel/icons",
        name: "pixels_raw",
        signature: "fn(Bytes, int, int, int, int, int) -> Bytes",
        native: Native::Icons(IconsOp::Pixels),
        public: false,
        doc: "The value of a picture made of the pixels `data`, as `pixels` takes them; `layout` is 0 `Rgb`, 1 `Rgba`, 2 `Argb`.",
    },
    Intrinsic {
        package: "kachel/icons",
        name: "png_raw",
        signature: "fn(Bytes, int) -> Bytes",
        native: Native::Icons(IconsOp::Png),
        public: false,
        doc: "The value of a picture made of the PNG file `data`, scaled down to `side` as `pixels` scales it.",
    },
    Intrinsic {
        package: "kachel/icons",
        name: "broken_raw",
        signature: "fn(string) -> Bytes",
        native: Native::Icons(IconsOp::Broken),
        public: false,
        doc: "The value of a broken picture with the reason `reason`, which is shown as failed (W0017).",
    },
    Intrinsic {
        package: "kachel/apps",
        name: "list_raw",
        signature: "fn() -> [(string, string, string, string, [string], [string], string, bool, string, [(string, string, string)])]",
        native: Native::Apps(AppsOp::List),
        public: false,
        doc: "The source of `list`: the programs that are shown, sorted by lowercase name then id, as tuples of the id, name, generic name, comment, keywords, categories, icon, terminal flag, WM class, and the actions (id, name, icon). Empty until the first reading.",
    },
    Intrinsic {
        package: "kachel/apps",
        name: "plan_raw",
        signature: "fn(string, string, [string]) -> (int, string, [string])",
        native: Native::Apps(AppsOp::Plan),
        public: false,
        doc: "The plan of a start of the listed program `id` (or its action, `\"\"` for none) with the terminal argv `terminal`: kind 0 an error, 1 the argv, 2 a D-Bus call with the object path and the list `[id, action]`.",
    },
    Intrinsic {
        package: "kachel/audio",
        name: "listing_raw",
        signature: "fn() -> (bool, [(int, string, string, bool, float, bool, bool, bool, float)], [(int, string, string, string, string, float, bool, bool, bool, int, bool)])",
        native: Native::Audio(AudioOp::Listing),
        public: false,
        doc: "The source of `connected`, `outputs`, `microphones`, `output`, `microphone`, `streams`, `balance`, `stream_device` and `follows_default`: whether PipeWire answers, the devices (id, name, title, input flag, volume, muted, default, has a balance, balance) by title then id, and the streams (id, app, title, binary, icon, volume, muted, recording, listens, device (-1 for none), follows) by id. Empty and false while PipeWire is away.",
    },
    Intrinsic {
        package: "kachel/audio",
        name: "cards_raw",
        signature: "fn() -> ([(int, string, string, int, [(int, string, string, bool)])], [(int, int, [(int, string, string, int, bool)])])",
        native: Native::Audio(AudioOp::Cards),
        public: false,
        doc: "The source of `cards`, `card_of` and `ports`: the cards (id, name, title, the active profile (-1 for none), the profiles (index, name, title, available)) by title then id, and per device (id, its card (-1 for none), its ports (index, name, title, plug 0 plugged / 1 unplugged / 2 unknown, chosen)). Its cell is written only when they change.",
    },
    Intrinsic {
        package: "kachel/audio",
        name: "spectrum_raw",
        signature: "fn(int, int) -> [float]",
        native: Native::Audio(AudioOp::Spectrum),
        public: false,
        doc: "The source of `spectrum`: the levels of `bands` bands (4 to 64) of the default output, 0.0 to 1.0, low to high, values a second at `rate` (5 to 60). Zeros while nothing is known.",
    },
    Intrinsic {
        package: "kachel/audio",
        name: "set_route_raw",
        signature: "fn(int, int, int, float) -> string",
        native: Native::Audio(AudioOp::Route),
        public: false,
        doc: "Sends one route set: `what` 0 a card's profile (`id` the card, `other` the profile), 1 a device's port (`id` the device, `other` the port), 2 a device's balance (`id` the device, `value`), 3 a stream's device (`id` the stream, `other` the device, -1 for the default). The result is `\"\"` or the error text; the package checks the action context.",
    },
    Intrinsic {
        package: "kachel/audio",
        name: "set_raw",
        signature: "fn(int, int, float) -> string",
        native: Native::Audio(AudioOp::Set),
        public: false,
        doc: "Sends one set to PipeWire: `what` 0 a volume, 1 a mute (`value` 1.0 or 0.0), 2 the default (`value` 0.0); `id` is the device or stream. The result is `\"\"` or the error text; the package checks the action context.",
    },
    Intrinsic {
        package: "kachel/idle",
        name: "longer_than_raw",
        signature: "fn(Duration) -> bool",
        native: Native::Idle(IdleOp::LongerThan),
        public: false,
        doc: "The source of `longer_than`: whether the user has done nothing for the time (ADR 0118). A time under 1 s counts as 1 s.",
    },
    Intrinsic {
        package: "kachel/nightlight",
        name: "temperature_raw",
        signature: "fn() -> (bool, int)",
        native: Native::Nightlight(NightlightOp::Temperature),
        public: false,
        doc: "The source of `temperature`: whether the night light is on, and the temperature that is wanted (0 while it is off). Its cell is written when it changes.",
    },
    Intrinsic {
        package: "kachel/nightlight",
        name: "problem_raw",
        signature: "fn() -> (int, string)",
        native: Native::Nightlight(NightlightOp::Problem),
        public: false,
        doc: "The source of `problem`: the kind of the problem (-1 none, 0 Missing, 1 Taken) and its text. Its cell is written when it changes.",
    },
    Intrinsic {
        package: "kachel/nightlight",
        name: "set_raw",
        signature: "fn(int, Duration) -> ()",
        native: Native::Nightlight(NightlightOp::Set),
        public: false,
        doc: "The action of `set`: glides the colours to the temperature over the time (at once for 0). Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/nightlight",
        name: "off_raw",
        signature: "fn() -> ()",
        native: Native::Nightlight(NightlightOp::Off),
        public: false,
        doc: "The action of `off`: gives the colours back at once. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/clipboard",
        name: "entries_raw",
        signature: "fn() -> [(int, int, int, string, int, int, bool, Bytes)]",
        native: Native::Clipboard(ClipboardOp::Entries),
        public: false,
        doc: "The source of `entries`: the history, newest first, as id, kind (0 text, 1 picture), size, text, width, height, whether a preview is there, and the preview (empty when there is none). Empty when the run does not record.",
    },
    Intrinsic {
        package: "kachel/clipboard",
        name: "put_raw",
        signature: "fn(int) -> ()",
        native: Native::Clipboard(ClipboardOp::Put),
        public: false,
        doc: "The action of `put`: puts the entry `id` on the clipboard and moves it to the top. An unknown id does nothing. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/clipboard",
        name: "remove_raw",
        signature: "fn(int) -> ()",
        native: Native::Clipboard(ClipboardOp::Remove),
        public: false,
        doc: "The action of `remove`: deletes the entry `id` from the history, not from the clipboard. An unknown id does nothing. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/clipboard",
        name: "clear_raw",
        signature: "fn() -> ()",
        native: Native::Clipboard(ClipboardOp::Clear),
        public: false,
        doc: "The action of `clear`: deletes every entry from the history, not from the clipboard. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/clipboard",
        name: "set_limits_raw",
        signature: "fn(int, int, int) -> ()",
        native: Native::Clipboard(ClipboardOp::SetLimits),
        public: false,
        doc: "The action of `set_limits`: the limits of entries, of the bytes in all, and of one entry; a negative number counts as zero. The history is trimmed at once. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/lock",
        name: "claim_raw",
        signature: "fn() -> bool",
        native: Native::Lock(LockOp::Claim),
        public: false,
        doc: "The action of `screen`: true once per run, the first time; the second call gives W0029 and false. Outside `kachel lock` it is E0518. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/lock",
        name: "open_raw",
        signature: "fn(string, Element) -> ()",
        native: Native::Lock(LockOp::Open),
        public: false,
        doc: "The action of `screen`: opens the lock surface of the output named, over everything, with the root element. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/lock",
        name: "linger_raw",
        signature: "fn(Duration) -> ()",
        native: Native::Lock(LockOp::Linger),
        public: false,
        doc: "The action of `linger`: the screens stay for the duration after a granted check; at most 1 s, nothing below 0. Outside `kachel lock` it is E0518. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/lock",
        name: "start_argv_raw",
        signature: "fn(string) -> [string]",
        native: Native::Lock(LockOp::StartArgv),
        public: false,
        doc: "The action of `start`: the argv of `kachel lock` for the program (a directory, or empty for the built-in screen), as the compositor starts it. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/lock",
        name: "check_raw",
        signature: "fn(string, fn(bool, string) -> ()) -> ()",
        native: Native::Lock(LockOp::Check),
        public: false,
        doc: "The action of `check`: checks the password; the callback runs later as a handler with whether it was granted and the text of the refusal (empty when granted). Outside `kachel lock` it is E0518. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/brightness",
        name: "listing_raw",
        signature: "fn() -> [(string, float, int, string)]",
        native: Native::Brightness(BrightnessOp::Listing),
        public: false,
        doc: "The source of `displays` and `display`: the displays of the backlight, as name, value, maximum level and output (empty when not known), sorted (firmware, platform, raw, any other; then by name). Empty without a backlight.",
    },
    Intrinsic {
        package: "kachel/brightness",
        name: "begin_raw",
        signature: "fn(string, float) -> (int, int, string, int)",
        native: Native::Brightness(BrightnessOp::Begin),
        public: false,
        doc: "The start of `set`: tag 0 is refused with the kind (the second value: 3 Refused, 4 NoDisplay, 5 Invalid) and the text, 1 asks logind for the level (the last value), 2 is done already (the fake), 3 asks an external monitor (`ddc_set_raw`). Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/brightness",
        name: "ddc_set_raw",
        signature: "fn(string, int, fn(int, int, string) -> ()) -> ()",
        native: Native::Brightness(BrightnessOp::Monitor),
        public: false,
        doc: "The action of `set` for an external monitor: the callback runs once, later, with the tag, the kind code and the text of the answer. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/brightness",
        name: "external_raw",
        signature: "fn() -> int",
        native: Native::Brightness(BrightnessOp::External),
        public: false,
        doc: "The state of the rights of the external monitors: 0 unknown, 1 ready, 2 no bus, 3 not allowed.",
    },
    Intrinsic {
        package: "kachel/brightness",
        name: "done_raw",
        signature: "fn(string) -> ()",
        native: Native::Brightness(BrightnessOp::Done),
        public: false,
        doc: "The end of one answered set of the display `name`: the last one reads the displays again.",
    },
    Intrinsic {
        package: "kachel/apps",
        name: "report_raw",
        signature: "fn(string) -> ()",
        native: Native::Apps(AppsOp::Report),
        public: false,
        doc: "An action: writes the text to the program log as a D-Bus warning (W0021), the error of a D-Bus start.",
    },
    Intrinsic {
        package: "kachel/calls",
        name: "offer",
        signature: "fn(string, string, a) -> ()",
        native: Native::Calls(CallsOp::Offer),
        public: true,
        doc: "An action: offers the function `f` under `name` at `target`, so that other programs can call it through the inspector. Its parameters are string, int, float or bool; its result is (), one of those four, or `Result[r, string]`. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "call_raw",
        signature: "fn(int, string, string, string, string, [a], Duration, fn(string, string, [a]) -> ()) -> ()",
        native: Native::Dbus(DbusOp::Call),
        public: false,
        doc: "The action of `call`: calls the method and calls the last function later as a handler with the error name (empty if none), its message and the values of the answer. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "property_raw",
        signature: "fn(int, string, string, string, string) -> [a]",
        native: Native::Dbus(DbusOp::Property),
        public: false,
        doc: "The source of `property`: the value of the property as zero or one element, or none when there is none.",
    },
    Intrinsic {
        package: "std/http",
        name: "send_raw",
        signature: "fn(int, string, [string], [string], int, string, Duration, int, fn(int, int, [string], [string], string, string) -> ()) -> ()",
        native: Native::Http(HttpOp::Send),
        public: false,
        doc: "The action of `get` and `send`: sends the request (method 0 is GET; body kind 0 is none, 1 text, 2 JSON) within the limits, and calls the callback once with the answer (code 0) or the problem (codes 1 to 7, in the order of `Kind`), as a handler (ADR 0125, #342, #343).",
    },
    Intrinsic {
        package: "kachel/media",
        name: "cover_raw",
        signature: "fn(string) -> string",
        native: Native::Cover(CoverOp::Load),
        public: false,
        doc: "The source of `cover`: the local file of the picture at the address `url`, or the empty string while it loads, when it failed and when there is none (ADR 0104, #274).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "names_raw",
        signature: "fn(int) -> [string]",
        native: Native::Dbus(DbusOp::Names),
        public: false,
        doc: "The source of `names`: the well-known names on the bus, sorted, without the unique names.",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "on_signal_raw",
        signature: "fn(int, string, string, string, string, fn(string, string, string, string, [a]) -> ()) -> ()",
        native: Native::Dbus(DbusOp::OnSignal),
        public: false,
        doc: "The action of `on_signal`: the last function is called as a handler with the sender, path, interface, name and arguments of each matching signal. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "own_raw",
        signature: "fn(string) -> ()",
        native: Native::Dbus(DbusOp::Own),
        public: false,
        doc: "The action of `own`: asks the session bus for the well-known name. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "owns_raw",
        signature: "fn(string) -> bool",
        native: Native::Dbus(DbusOp::Owns),
        public: false,
        doc: "The source of `owns`: whether this shell owns the well-known name now.",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "serve_raw",
        signature: "fn(int, string, string) -> ()",
        native: Native::Dbus(DbusOp::Serve),
        public: false,
        doc: "The start of `serve_on`: the bus (0 session, 1 system), the object and its interface. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "serve_method_raw",
        signature: "fn(string, [string], [string], [string], [string], fn(string, [a]) -> (string, string, [a])) -> ()",
        native: Native::Dbus(DbusOp::ServeMethod),
        public: false,
        doc: "Adds a method to the interface that `serve_raw` started: the names and signatures of its arguments and of its answer, and the handler.",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "serve_later_raw",
        signature: "fn(string, [string], [string], [string], [string], fn(int, string, [a]) -> ()) -> ()",
        native: Native::Dbus(DbusOp::ServeLater),
        public: false,
        doc: "Adds a method to the interface that `serve_raw` started, whose handler gets the number of the open call, the sender and the arguments, and answers later with `answer_raw`.",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "answer_raw",
        signature: "fn(int, string, string, [a]) -> ()",
        native: Native::Dbus(DbusOp::Answer),
        public: false,
        doc: "The action of `answer`: answers the open call `id` once, with the error name (empty for none), its message and the values. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "hold_raw",
        signature: "fn(a) -> bool",
        native: Native::Dbus(DbusOp::Hold),
        public: false,
        doc: "The action of `hold`: holds the descriptor that the value `dbus.Value` names, and says whether it is held now. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "release_raw",
        signature: "fn(a) -> ()",
        native: Native::Dbus(DbusOp::Release),
        public: false,
        doc: "The action of `release`: closes the held descriptor that the value `dbus.Value` names; anything else does nothing. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "serve_property_raw",
        signature: "fn(string, a) -> ()",
        native: Native::Dbus(DbusOp::ServeProperty),
        public: false,
        doc: "Adds a property, with its value, to the interface that `serve_raw` started.",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "serve_signal_raw",
        signature: "fn(string, [string], [string]) -> ()",
        native: Native::Dbus(DbusOp::ServeSignal),
        public: false,
        doc: "Adds a signal, with the names and signatures of its arguments, to the interface that `serve_raw` started.",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "serve_end_raw",
        signature: "fn() -> ()",
        native: Native::Dbus(DbusOp::ServeEnd),
        public: false,
        doc: "The end of `serve`: puts the object in place, or refuses it with a warning (W0021), and keeps what was served before.",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "set_property_raw",
        signature: "fn(int, string, string, string, a) -> ()",
        native: Native::Dbus(DbusOp::SetProperty),
        public: false,
        doc: "The action of `set_property`. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "emit_raw",
        signature: "fn(int, string, string, string, [a]) -> ()",
        native: Native::Dbus(DbusOp::Emit),
        public: false,
        doc: "The action of `emit`. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "bytes_len",
        signature: "fn(Bytes) -> int",
        native: Native::Dbus(DbusOp::BytesLen),
        public: true,
        doc: "The number of bytes of a `Bytes` value.",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "text_ok_raw",
        signature: "fn(Bytes) -> bool",
        native: Native::Dbus(DbusOp::TextOk),
        public: false,
        doc: "Whether the payload of a `Bytes` value is valid UTF-8 (`text_of`).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "text_raw",
        signature: "fn(Bytes) -> string",
        native: Native::Dbus(DbusOp::Text),
        public: false,
        doc: "The text of a `Bytes` value that is UTF-8; empty otherwise (`text_of`).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "bytes_raw",
        signature: "fn(string) -> Bytes",
        native: Native::Dbus(DbusOp::BytesOf),
        public: false,
        doc: "The UTF-8 bytes of a text, as a `Bytes` value (`bytes_of`).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "address_ok_raw",
        signature: "fn(Bytes) -> bool",
        native: Native::Dbus(DbusOp::AddressOk),
        public: false,
        doc: "Whether the payload of a `Bytes` value is an address: 4 or 16 bytes (`address_text`).",
    },
    Intrinsic {
        package: "kachel/dbus",
        name: "address_raw",
        signature: "fn(Bytes) -> string",
        native: Native::Dbus(DbusOp::Address),
        public: false,
        doc: "The text of an address of 4 or 16 bytes; empty for any other length (`address_text`).",
    },
    Intrinsic {
        package: "std/color",
        name: "mix",
        signature: "fn(Color, Color, float) -> Color",
        native: Native::Color(ColorOp::Mix),
        public: true,
        doc: "The color `t` of the way from `a` to `b`: `mix(a, b, t)` is `a` at 0 and `b` at 1; `t` is limited to that range. The colors between look evenly spaced (OKLab), and a transparent color gives no tint.",
    },
    Intrinsic {
        package: "std/color",
        name: "opacity",
        signature: "fn(Color, float) -> Color",
        native: Native::Color(ColorOp::Opacity),
        public: true,
        doc: "The color with this opacity in place of its own: 0 is transparent, 1 is opaque; other values are limited to that range.",
    },
    Intrinsic {
        package: "std/color",
        name: "lighter",
        signature: "fn(Color, float) -> Color",
        native: Native::Color(ColorOp::Lighter),
        public: true,
        doc: "The color with its perceived lightness raised by an amount from 0 to 1, where 1 always gives white. The hue and the opacity stay.",
    },
    Intrinsic {
        package: "std/color",
        name: "darker",
        signature: "fn(Color, float) -> Color",
        native: Native::Color(ColorOp::Darker),
        public: true,
        doc: "The color with its perceived lightness lowered by an amount from 0 to 1, where 1 always gives black. The hue and the opacity stay.",
    },
    Intrinsic {
        package: "std/color",
        name: "parse_raw",
        signature: "fn(string) -> (bool, Color)",
        native: Native::Color(ColorOp::Parse),
        public: false,
        doc: "Whether `s` is `#rrggbb` or `#rrggbbaa`, and its color (transparent if not); used by `parse`.",
    },
    Intrinsic {
        package: "kachel/material",
        name: "scheme_raw",
        signature: "fn(Color, int) -> {dark: {background: Color, error: Color, error_container: Color, inverse_on_surface: Color, inverse_primary: Color, inverse_surface: Color, on_background: Color, on_error: Color, on_error_container: Color, on_primary: Color, on_primary_container: Color, on_primary_fixed: Color, on_primary_fixed_variant: Color, on_secondary: Color, on_secondary_container: Color, on_secondary_fixed: Color, on_secondary_fixed_variant: Color, on_surface: Color, on_surface_variant: Color, on_tertiary: Color, on_tertiary_container: Color, on_tertiary_fixed: Color, on_tertiary_fixed_variant: Color, outline: Color, outline_variant: Color, primary: Color, primary_container: Color, primary_fixed: Color, primary_fixed_dim: Color, scrim: Color, secondary: Color, secondary_container: Color, secondary_fixed: Color, secondary_fixed_dim: Color, shadow: Color, surface: Color, surface_bright: Color, surface_container: Color, surface_container_high: Color, surface_container_highest: Color, surface_container_low: Color, surface_container_lowest: Color, surface_dim: Color, surface_tint: Color, surface_variant: Color, tertiary: Color, tertiary_container: Color, tertiary_fixed: Color, tertiary_fixed_dim: Color}, light: {background: Color, error: Color, error_container: Color, inverse_on_surface: Color, inverse_primary: Color, inverse_surface: Color, on_background: Color, on_error: Color, on_error_container: Color, on_primary: Color, on_primary_container: Color, on_primary_fixed: Color, on_primary_fixed_variant: Color, on_secondary: Color, on_secondary_container: Color, on_secondary_fixed: Color, on_secondary_fixed_variant: Color, on_surface: Color, on_surface_variant: Color, on_tertiary: Color, on_tertiary_container: Color, on_tertiary_fixed: Color, on_tertiary_fixed_variant: Color, outline: Color, outline_variant: Color, primary: Color, primary_container: Color, primary_fixed: Color, primary_fixed_dim: Color, scrim: Color, secondary: Color, secondary_container: Color, secondary_fixed: Color, secondary_fixed_dim: Color, shadow: Color, surface: Color, surface_bright: Color, surface_container: Color, surface_container_high: Color, surface_container_highest: Color, surface_container_low: Color, surface_container_lowest: Color, surface_dim: Color, surface_tint: Color, surface_variant: Color, tertiary: Color, tertiary_container: Color, tertiary_fixed: Color, tertiary_fixed_dim: Color}}",
        native: Native::Material(MaterialOp::Scheme),
        public: false,
        doc: "The scheme of a color in the style of the tag (0 TonalSpot, 1 Vibrant, 2 Content, 3 Monochrome); used by `from_color`.",
    },
    Intrinsic {
        package: "kachel/material",
        name: "picture_raw",
        signature: "fn(string) -> (int, string, Color)",
        native: Native::Picture(PictureOp::Color),
        public: false,
        doc: "The source of `from_picture`: 0 while the picture is read, 1 with its color (transparent if it has none that is usable), or 2 with the error.",
    },
    Intrinsic {
        package: "kachel/material",
        name: "load_picture_raw",
        signature: "fn(string, fn(string, Color) -> ()) -> ()",
        native: Native::Picture(PictureOp::Load),
        public: false,
        doc: "The action of `load_picture`: calls the callback with the error (empty if there is none) and the color as `picture_raw` gives it. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "outputs_raw",
        signature: "fn() -> a",
        native: Native::Niri(NiriOp::Outputs),
        public: false,
        doc: "The source of `outputs`: the enabled outputs of the compositor, by name. Its value is the list of the `Output` records.",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "monitors_raw",
        signature: "fn() -> a",
        native: Native::Niri(NiriOp::Monitors),
        public: false,
        doc: "The source of `monitors`: the connected monitors, also those that are off, by name.",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "workspaces_raw",
        signature: "fn() -> a",
        native: Native::Niri(NiriOp::Workspaces),
        public: false,
        doc: "The source of `workspaces`: all workspaces, by output and then by index.",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "windows_raw",
        signature: "fn() -> a",
        native: Native::Niri(NiriOp::Windows),
        public: false,
        doc: "The source of `windows`: all windows, by id.",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "focused_window_raw",
        signature: "fn() -> a",
        native: Native::Niri(NiriOp::FocusedWindow),
        public: false,
        doc: "The source of `focused_window`: the window that has the focus, or None.",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "focus_workspace",
        signature: "fn(int) -> ()",
        native: Native::Niri(NiriOp::FocusWorkspace),
        public: true,
        doc: "Focuses the workspace with the id. The compositor reports the change as an event, so sources change at the next turn of the loop. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "focus_window",
        signature: "fn(int) -> ()",
        native: Native::Niri(NiriOp::FocusWindow),
        public: true,
        doc: "Focuses the window with the id. The compositor reports the change as an event, so sources change at the next turn of the loop. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "change_monitor_raw",
        signature: "fn(string, [(int, int, int, float)], fn(string) -> ()) -> ()",
        native: Native::Niri(NiriOp::ChangeMonitor),
        public: false,
        doc: "The action of `change_monitor`: sends the changes in order and calls the callback with the error (empty if there is none). Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "spawn",
        signature: "fn([string]) -> ()",
        native: Native::Niri(NiriOp::Spawn),
        public: true,
        doc: "Starts the program of the argv with its arguments, as a child of the compositor, so it outlives the shell (ADR 0082). An empty argv panics (E0512). Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "power_off_monitors",
        signature: "fn() -> ()",
        native: Native::Niri(NiriOp::PowerOffMonitors),
        public: true,
        doc: "Switches every monitor off (an action). niri switches them on again at the next input. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "keyboard_layouts_raw",
        signature: "fn() -> [(int, string, bool)]",
        native: Native::Niri(NiriOp::KeyboardLayouts),
        public: false,
        doc: "The source of `keyboard_layouts`: the configured keyboard layouts as index, XKB name and whether it is the current one. Empty without niri.",
    },
    Intrinsic {
        package: "kachel/niri",
        name: "switch_keyboard_layout_raw",
        signature: "fn(int, fn(string) -> ()) -> ()",
        native: Native::Niri(NiriOp::SwitchKeyboardLayout),
        public: false,
        doc: "The action of `switch_keyboard_layout`: calls the callback with the error (empty if there is none). Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/keyboard",
        name: "caps_lock_raw",
        signature: "fn() -> int",
        native: Native::Keyboard(KeyboardOp::CapsLock),
        public: false,
        doc: "The source of `caps_lock`: -1 when no keyboard reports a Caps Lock light, 0 when it is off, 1 when it is on. Read only while a program follows it.",
    },
    Intrinsic {
        package: "kachel/shell",
        name: "bar_raw",
        signature: "fn(string, int, Length, Element) -> ()",
        native: Native::Shell(ShellOp::Bar),
        public: false,
        doc: "The action of `bar`, `background` and `window`: opens a surface on the output named, anchored to the edge (0 top, 1 bottom, 2 all edges: a background, 3 no surface: the windows of the element), with the height of a bar and the root element. A surface of an unknown output is not opened (W0007). Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/shell",
        name: "move_bar_raw",
        signature: "fn(string, int, int) -> ()",
        native: Native::Shell(ShellOp::MoveBar),
        public: false,
        doc: "The action of `move_bar`: moves the bars of the output that are anchored to the edge `from` (0 top, 1 bottom) to the edge `to`, in place: they keep their surface, their tree and their state. An output that is not known gives W0007. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/shell",
        name: "each_output_raw",
        signature: "fn(fn(a) -> ()) -> ()",
        native: Native::Shell(ShellOp::EachOutput),
        public: false,
        doc: "The action of `each_output`: calls the callback for every output, and again when an output appears. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/shell",
        name: "on_change_raw",
        signature: "fn(fn() -> a, fn(a) -> ()) -> ()",
        native: Native::Shell(ShellOp::OnChange),
        public: false,
        doc: "The action of `on_change`: calls the second function with each new value of the first one. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "kachel/shell",
        name: "activation_token_raw",
        signature: "fn(fn(string) -> ()) -> ()",
        native: Native::Shell(ShellOp::ActivationToken),
        public: false,
        doc: "The action of `activation_token`: calls the callback later as a handler with the token, or \"\" when there is none. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "std/time",
        name: "now",
        signature: "fn(Duration) -> Time",
        native: Native::Time(TimeOp::Now),
        public: true,
        doc: "A source of the current time, aligned to multiples of `interval` since the epoch: `now(1s)` changes on each whole second. A binding that reads it is updated when the value changes. The interval must be positive (E0511).",
    },
    Intrinsic {
        package: "std/time",
        name: "format",
        signature: "fn(Time, string) -> string",
        native: Native::Time(TimeOp::Format),
        public: true,
        doc: "The time in the local zone, formatted by strftime (`%H:%M:%S`, `%Y-%m-%d`, ...). The zone is the one of the `--fake time` file; else the one of `TZ` when it is set; else the zone of the system (`/etc/localtime`, which a run with a real clock follows while it goes on). UTC when none of them names a valid zone, and for a copied file that is not a link. An invalid format gives the text `<invalid format>`.",
    },
    Intrinsic {
        package: "std/time",
        name: "after",
        signature: "fn(Duration, fn() -> ()) -> ()",
        native: Native::Time(TimeOp::After),
        public: true,
        doc: "Runs the callback once, after the duration, as an event handler. The program keeps running until it has run. A negative duration is zero. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "std/time",
        name: "current",
        signature: "fn() -> Time",
        native: Native::Time(TimeOp::Current),
        public: true,
        doc: "The time now, for an action, a handler or `main` (ADR 0107). It opens no source and no timer, and a fake clock gives its virtual time. Not allowed in a binding or `derived` value (E0510): a binding reads `now` of a source instead.",
    },
    Intrinsic {
        package: "std/time",
        name: "between",
        signature: "fn(Time, Time) -> Duration",
        native: Native::Time(TimeOp::Between),
        public: true,
        doc: "The distance `end - start` of two times: negative when `end` is earlier. It panics (E0501) when the result does not fit, as an int does (ADR 0107).",
    },
    Intrinsic {
        package: "std/time",
        name: "plus",
        signature: "fn(Time, Duration) -> Time",
        native: Native::Time(TimeOp::Plus),
        public: true,
        doc: "The time `d` after `t`, and before it for a negative duration. It panics (E0501) when the result does not fit, as an int does (ADR 0107).",
    },
    Intrinsic {
        package: "std/proc",
        name: "run_raw",
        signature: "fn([string], string, [(string, string)], string) -> a",
        native: Native::Proc(ProcOp::Run),
        public: false,
        doc: "The source of `run`: the argv, stdin, extra environment and working directory. It starts the process when it is first read, and is `Pending` until the process exits. Its result is an `Async` of the prelude, which the caller's annotation gives.",
    },
    Intrinsic {
        package: "std/proc",
        name: "lines_raw",
        signature: "fn([string], string, [(string, string)], string, int) -> [string]",
        native: Native::Proc(ProcOp::Lines),
        public: false,
        doc: "The source of `lines`: the last `keep` stdout lines of the process, restarted with backoff when it exits. An empty argv panics (E0512).",
    },
    Intrinsic {
        package: "std/proc",
        name: "spawn_raw",
        signature: "fn([string], string, [(string, string)], string, fn(a) -> ()) -> ()",
        native: Native::Proc(ProcOp::Spawn),
        public: false,
        doc: "The action of `spawn`: starts the process now and calls the callback with its result when it exits. Not allowed in a binding or `derived` value (E0510).",
    },
    Intrinsic {
        package: "std/json",
        name: "encode",
        signature: "fn(a) -> string where serde a",
        native: Native::Json(JsonOp::Encode),
        public: true,
        doc: "The compact JSON text of the value (no whitespace). Records and enums map as described in ADR 0020.",
    },
    Intrinsic {
        package: "std/json",
        name: "decode",
        signature: "fn(string) -> Result[a, string] where serde a",
        native: Native::Json(JsonOp::Decode),
        public: true,
        doc: "The value of the type the call expects, or `Err` with the JSON path of the first mismatch.",
    },
    Intrinsic {
        package: "std/re",
        name: "compile",
        signature: "fn(string) -> Result[Regex, string]",
        native: Native::Re(ReOp::Compile),
        public: true,
        doc: "The compiled pattern, or `Err` with the message of the regex parser on one line. The dialect is in ADR 0021.",
    },
    Intrinsic {
        package: "std/re",
        name: "is_match",
        signature: "fn(Regex, string) -> bool",
        native: Native::Re(ReOp::IsMatch),
        public: true,
        doc: "Whether the pattern matches somewhere in `s`.",
    },
    Intrinsic {
        package: "std/re",
        name: "find",
        signature: "fn(Regex, string) -> Option[string]",
        native: Native::Re(ReOp::Find),
        public: true,
        doc: "The text of the first match, or None.",
    },
    Intrinsic {
        package: "std/re",
        name: "find_all",
        signature: "fn(Regex, string) -> [string]",
        native: Native::Re(ReOp::FindAll),
        public: true,
        doc: "The texts of all matches that do not overlap, from left to right.",
    },
    Intrinsic {
        package: "std/re",
        name: "captures",
        signature: "fn(Regex, string) -> Option[[Option[string]]]",
        native: Native::Re(ReOp::Captures),
        public: true,
        doc: "The groups of the first match: index 0 is the whole match, and a group that did not take part is None. None if nothing matches.",
    },
    Intrinsic {
        package: "std/re",
        name: "named",
        signature: "fn(Regex, string) -> Option[Map[string, string]]",
        native: Native::Re(ReOp::Named),
        public: true,
        doc: "The named groups of the first match that took part, in pattern order. None if nothing matches.",
    },
    Intrinsic {
        package: "std/re",
        name: "replace",
        signature: "fn(Regex, string, string) -> string",
        native: Native::Re(ReOp::Replace),
        public: true,
        doc: "Every match replaced by `with`; `$1` and `${name}` in `with` expand to the groups.",
    },
    Intrinsic {
        package: "std/re",
        name: "split",
        signature: "fn(Regex, string) -> [string]",
        native: Native::Re(ReOp::Split),
        public: true,
        doc: "The parts of `s` between the matches.",
    },
    Intrinsic {
        package: "std/fuzzy",
        name: "rank",
        signature: "fn(string, [[string]]) -> [(int, int, [[int]])]",
        native: Native::Fuzzy(FuzzyOp::Rank),
        public: false,
        doc: "The entries of `texts` that match `query`, as (index, score, positions per text), best first; used by `search`.",
    },
    Intrinsic {
        package: "std/math",
        name: "sqrt",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Sqrt),
        public: true,
        doc: "The square root; NaN for a negative argument.",
    },
    Intrinsic {
        package: "std/math",
        name: "pow",
        signature: "fn(float, float) -> float",
        native: Native::Float(FloatOp::Pow),
        public: true,
        doc: "`x` raised to the power `y`.",
    },
    Intrinsic {
        package: "std/math",
        name: "floor",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Floor),
        public: true,
        doc: "The largest integer value not above `x`.",
    },
    Intrinsic {
        package: "std/math",
        name: "ceil",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Ceil),
        public: true,
        doc: "The smallest integer value not below `x`.",
    },
    Intrinsic {
        package: "std/math",
        name: "round",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Round),
        public: true,
        doc: "The nearest integer value; halfway cases go away from zero.",
    },
    Intrinsic {
        package: "std/math",
        name: "trunc",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Trunc),
        public: true,
        doc: "The integer part of `x`, toward zero.",
    },
    Intrinsic {
        package: "std/math",
        name: "fabs",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Abs),
        public: true,
        doc: "The absolute value of a float.",
    },
    Intrinsic {
        package: "std/math",
        name: "sin",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Sin),
        public: true,
        doc: "The sine of an angle in radians.",
    },
    Intrinsic {
        package: "std/math",
        name: "cos",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Cos),
        public: true,
        doc: "The cosine of an angle in radians.",
    },
    Intrinsic {
        package: "std/math",
        name: "tan",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Tan),
        public: true,
        doc: "The tangent of an angle in radians.",
    },
    Intrinsic {
        package: "std/math",
        name: "exp",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Exp),
        public: true,
        doc: "`e` raised to the power `x`.",
    },
    Intrinsic {
        package: "std/math",
        name: "ln",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Ln),
        public: true,
        doc: "The natural logarithm of `x`.",
    },
    Intrinsic {
        package: "std/math",
        name: "log10",
        signature: "fn(float) -> float",
        native: Native::Float(FloatOp::Log10),
        public: true,
        doc: "The base-10 logarithm of `x`.",
    },
    Intrinsic {
        package: "std/math",
        name: "atan2",
        signature: "fn(float, float) -> float",
        native: Native::Float(FloatOp::Atan2),
        public: true,
        doc: "The angle of the point (x, y) in radians, from -pi to pi: `atan2(y, x)`.",
    },
    Intrinsic {
        package: "std/math",
        name: "is_nan",
        signature: "fn(float) -> bool",
        native: Native::Math(MathOp::IsNan),
        public: true,
        doc: "Whether `x` is NaN.",
    },
    Intrinsic {
        package: "std/math",
        name: "is_finite",
        signature: "fn(float) -> bool",
        native: Native::Math(MathOp::IsFinite),
        public: true,
        doc: "Whether `x` is neither infinite nor NaN.",
    },
    Intrinsic {
        package: "std/math",
        name: "wrapping_add",
        signature: "fn(int, int) -> int",
        native: Native::Math(MathOp::WrappingAdd),
        public: true,
        doc: "The sum modulo 2 to the power 64 (two's complement); never panics.",
    },
    Intrinsic {
        package: "std/math",
        name: "wrapping_sub",
        signature: "fn(int, int) -> int",
        native: Native::Math(MathOp::WrappingSub),
        public: true,
        doc: "The difference modulo 2 to the power 64 (two's complement); never panics.",
    },
    Intrinsic {
        package: "std/math",
        name: "wrapping_mul",
        signature: "fn(int, int) -> int",
        native: Native::Math(MathOp::WrappingMul),
        public: true,
        doc: "The product modulo 2 to the power 64 (two's complement); never panics.",
    },
    Intrinsic {
        package: "std/math",
        name: "noise",
        signature: "fn(Vec2) -> float",
        native: Native::Math(MathOp::Noise),
        public: true,
        doc: "Smooth value noise from 0 to 1 at the place `p`: the same place gives the same value, also for negative and large \
              places. It is built from an integer hash of the corners of the cell of `p`, so it is the same on every machine. \
              Layers of noise are made with a loop (`docs/guides/vectors.md`).",
    },
    Intrinsic {
        package: "std/str",
        name: "len",
        signature: "fn(string) -> int",
        native: Native::Str(StrOp::Len),
        public: true,
        doc: "The number of Unicode scalar values.",
    },
    Intrinsic {
        package: "std/str",
        name: "contains",
        signature: "fn(string, string) -> bool",
        native: Native::Str(StrOp::Contains),
        public: true,
        doc: "Whether `sub` occurs in `s`.",
    },
    Intrinsic {
        package: "std/str",
        name: "starts_with",
        signature: "fn(string, string) -> bool",
        native: Native::Str(StrOp::StartsWith),
        public: true,
        doc: "Whether `s` begins with `prefix`.",
    },
    Intrinsic {
        package: "std/str",
        name: "ends_with",
        signature: "fn(string, string) -> bool",
        native: Native::Str(StrOp::EndsWith),
        public: true,
        doc: "Whether `s` ends with `suffix`.",
    },
    Intrinsic {
        package: "std/str",
        name: "find_at",
        signature: "fn(string, string) -> int",
        native: Native::Str(StrOp::FindAt),
        public: false,
        doc: "The scalar index of the first occurrence of `sub`, or -1; used by `find`.",
    },
    Intrinsic {
        package: "std/str",
        name: "slice",
        signature: "fn(string, int, int) -> string",
        native: Native::Str(StrOp::Slice),
        public: true,
        doc: "The scalar values from `start` up to, not including, `end`; panics (E0503) if out of range or `start > end`.",
    },
    Intrinsic {
        package: "std/str",
        name: "split",
        signature: "fn(string, string) -> [string]",
        native: Native::Str(StrOp::Split),
        public: true,
        doc: "The parts between occurrences of `sep`; an empty `sep` splits into single scalar values.",
    },
    Intrinsic {
        package: "std/str",
        name: "lines",
        signature: "fn(string) -> [string]",
        native: Native::Str(StrOp::Lines),
        public: true,
        doc: "The lines without their line endings (a trailing line ending gives no empty last line).",
    },
    Intrinsic {
        package: "std/str",
        name: "join",
        signature: "fn([string], string) -> string",
        native: Native::Str(StrOp::Join),
        public: true,
        doc: "The parts joined with `sep` between them.",
    },
    Intrinsic {
        package: "std/str",
        name: "trim",
        signature: "fn(string) -> string",
        native: Native::Str(StrOp::Trim),
        public: true,
        doc: "The string without leading and trailing Unicode whitespace.",
    },
    Intrinsic {
        package: "std/str",
        name: "trim_start",
        signature: "fn(string) -> string",
        native: Native::Str(StrOp::TrimStart),
        public: true,
        doc: "The string without leading Unicode whitespace.",
    },
    Intrinsic {
        package: "std/str",
        name: "trim_end",
        signature: "fn(string) -> string",
        native: Native::Str(StrOp::TrimEnd),
        public: true,
        doc: "The string without trailing Unicode whitespace.",
    },
    Intrinsic {
        package: "std/str",
        name: "upper",
        signature: "fn(string) -> string",
        native: Native::Str(StrOp::Upper),
        public: true,
        doc: "The string in upper case (Unicode rules).",
    },
    Intrinsic {
        package: "std/str",
        name: "lower",
        signature: "fn(string) -> string",
        native: Native::Str(StrOp::Lower),
        public: true,
        doc: "The string in lower case (Unicode rules).",
    },
    Intrinsic {
        package: "std/str",
        name: "replace",
        signature: "fn(string, string, string) -> string",
        native: Native::Str(StrOp::Replace),
        public: true,
        doc: "Every occurrence of `from` replaced by `to`, left to right.",
    },
    Intrinsic {
        package: "std/str",
        name: "repeat",
        signature: "fn(string, int) -> string",
        native: Native::Str(StrOp::Repeat),
        public: true,
        doc: "`n` copies of `s`; the empty string for an `n` below zero.",
    },
    Intrinsic {
        package: "std/str",
        name: "chars",
        signature: "fn(string) -> [string]",
        native: Native::Str(StrOp::Chars),
        public: true,
        doc: "The Unicode scalar values, each as a one-scalar string.",
    },
    Intrinsic {
        package: "std/str",
        name: "parse_int_raw",
        signature: "fn(string) -> (bool, int)",
        native: Native::Str(StrOp::ParseInt),
        public: false,
        doc: "Whether `s` is an int (an optional sign, then digits), and its value (0 if not); used by `parse_int`.",
    },
    Intrinsic {
        package: "std/str",
        name: "parse_float_raw",
        signature: "fn(string) -> (bool, float)",
        native: Native::Str(StrOp::ParseFloat),
        public: false,
        doc: "Whether `s` is a float in Rust's syntax, and its value (0.0 if not); used by `parse_float`.",
    },
    Intrinsic {
        package: "std/array",
        name: "slice",
        signature: "fn([a], int, int) -> [a]",
        native: Native::Array(ArrayOp::Slice),
        public: true,
        doc: "The elements from `start` up to, not including, `end`; panics (E0503) if out of range or `start > end`.",
    },
    Intrinsic {
        package: "std/array",
        name: "sort_by",
        signature: "fn([a], fn(a, a) -> bool) -> [a]",
        native: Native::Array(ArrayOp::SortBy),
        public: true,
        doc: "The elements in the order of `less`: `less(a, b)` is true when `a` comes before `b`, so `fn(a, b) a.size > b.size end` puts the largest first. Stable: equal elements keep their order.",
    },
    Intrinsic {
        package: "std/map",
        name: "new",
        signature: "fn() -> Map[k, v] where hash k",
        native: Native::Map(MapOp::New),
        public: true,
        doc: "An empty map.",
    },
    Intrinsic {
        package: "std/map",
        name: "from",
        signature: "fn([(k, v)]) -> Map[k, v] where hash k",
        native: Native::Map(MapOp::From),
        public: true,
        doc: "A map of the pairs; a later pair replaces an earlier one with the same key.",
    },
    Intrinsic {
        package: "std/map",
        name: "has",
        signature: "fn(Map[k, v], k) -> bool where hash k",
        native: Native::Map(MapOp::Has),
        public: true,
        doc: "Whether the key is present.",
    },
    Intrinsic {
        package: "std/map",
        name: "fetch",
        signature: "fn(Map[k, v], k) -> v where hash k",
        native: Native::Map(MapOp::Fetch),
        public: false,
        doc: "The value of a key that is present; `get` and `get_or` check with `has` first.",
    },
    Intrinsic {
        package: "std/map",
        name: "insert",
        signature: "fn(Map[k, v], k, v) -> Map[k, v] where hash k",
        native: Native::Map(MapOp::Insert),
        public: true,
        doc: "The map with the key set to the value; an existing key keeps its position.",
    },
    Intrinsic {
        package: "std/map",
        name: "remove",
        signature: "fn(Map[k, v], k) -> Map[k, v] where hash k",
        native: Native::Map(MapOp::Remove),
        public: true,
        doc: "The map without the key.",
    },
    Intrinsic {
        package: "std/map",
        name: "len",
        signature: "fn(Map[k, v]) -> int where hash k",
        native: Native::Map(MapOp::Len),
        public: true,
        doc: "The number of keys.",
    },
    Intrinsic {
        package: "std/map",
        name: "keys",
        signature: "fn(Map[k, v]) -> [k] where hash k",
        native: Native::Map(MapOp::Keys),
        public: true,
        doc: "The keys in insertion order.",
    },
    Intrinsic {
        package: "std/map",
        name: "values",
        signature: "fn(Map[k, v]) -> [v] where hash k",
        native: Native::Map(MapOp::Values),
        public: true,
        doc: "The values in insertion order.",
    },
];

/// Whether a native runs in a shader function on the GPU (ADR 0083, M8-08): the float functions and the math
/// operations of `std/math`. The compiler of the shader functions (`kachel-ir`, `wgsl`) emits exactly these; a test
/// there checks that every intrinsic of `std/math` whose native is here compiles.
impl Native {
    pub fn runs_on_gpu(&self) -> bool {
        matches!(self, Native::Float(_) | Native::Math(_))
    }
}

/// The intrinsics of one package.
pub fn intrinsics_of(package: &str) -> impl Iterator<Item = &'static Intrinsic> + '_ {
    INTRINSICS.iter().filter(move |i| i.package == package)
}

#[cfg(test)]
mod tests {
    use super::{INTRINSICS, PACKAGES};
    use kachel_syntax::ast::{Item, Pattern, Visibility};

    /// Whether the line directly above byte offset `start` of `text` is a doc comment (`---`).
    fn has_doc_above(text: &str, start: usize) -> bool {
        let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        if line_start == 0 {
            return false;
        }
        let above_start = text[..line_start - 1].rfind('\n').map_or(0, |i| i + 1);
        text[above_start..line_start - 1].trim_start().starts_with("---")
    }

    /// Every standard source parses, and every `pub fn` and `pub let` is fully annotated and has a doc comment.
    #[test]
    fn every_public_item_of_a_standard_source_is_annotated_and_documented() {
        let mut problems = Vec::new();
        for package in PACKAGES {
            for (file, text) in package.files {
                let (ast, errors, _) = kachel_syntax::parse(text);
                if let Some(e) = errors.first() {
                    problems.push(format!("{}/{file}: syntax error {}: {}", package.path, e.code, e.message));
                    continue;
                }
                for item in &ast.items {
                    let (name, span, annotated) = match item {
                        Item::Fn(f) if f.vis == Visibility::Pub => (
                            f.name.name.clone(),
                            f.span.clone(),
                            f.params.iter().all(|p| p.ty.is_some()) && f.ret.is_some(),
                        ),
                        Item::Let(l) if l.vis == Visibility::Pub => {
                            let name = match &l.pattern {
                                Pattern::Bind { name, .. } => name.name.clone(),
                                _ => "(pattern)".to_string(),
                            };
                            (name, l.span.clone(), l.ty.is_some())
                        }
                        _ => continue,
                    };
                    let location = format!("{}/{file} `{name}`", package.path);
                    if !annotated {
                        problems.push(format!("{location}: not fully annotated"));
                    }
                    if !has_doc_above(text, span.start) {
                        problems.push(format!("{location}: no `---` doc comment directly above"));
                    }
                }
            }
        }
        assert!(problems.is_empty(), "standard library problems:\n{}", problems.join("\n"));
    }

    /// Every intrinsic has a signature that parses and a non-empty doc.
    #[test]
    fn every_intrinsic_has_a_signature_and_a_doc() {
        for intrinsic in INTRINSICS {
            assert!(
                kachel_syntax::parse_signature(intrinsic.signature).is_ok(),
                "intrinsic {} has a bad signature",
                intrinsic.name
            );
            assert!(!intrinsic.doc.trim().is_empty(), "intrinsic {} has an empty doc", intrinsic.name);
        }
    }
}

#[cfg(test)]
mod gpu_tests {
    use super::*;

    #[test]
    fn the_float_and_math_natives_run_on_the_gpu_and_the_others_do_not() {
        // The table of the compiler of shader functions (`kachel-ir`, `wgsl`) is these natives: a native that is added
        // to the subset is added here too.
        assert!(Native::Float(FloatOp::Sqrt).runs_on_gpu());
        assert!(Native::Math(MathOp::Noise).runs_on_gpu());
        assert!(!Native::Str(StrOp::Len).runs_on_gpu());
    }

    #[test]
    fn noise_is_listed_as_running_on_the_gpu_by_kachel_doc_data() {
        let noise = intrinsics_of("std/math").find(|i| i.name == "noise").expect("std/math has noise");
        assert!(noise.native.runs_on_gpu());
    }
}
