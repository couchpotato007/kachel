//! The operations of the services a program calls (`std/time`, `std/proc`, `kachel/niri`, `kachel/shell`; ADR 0025–0030) on
//! the state of a session (`SessionState`). The interpreter and the JIT both call them (ADR 0051, M3-20 #70): each passes
//! the frame that runs (`Caller`) and the evaluator that runs the closures and thunks (`ServiceHost`), so the semantics live
//! here once.

use crate::audio::{Plug, Route, Setting};
use crate::brightness::service::Begin;
use crate::dbus::value::Value;
use crate::dbus::{self, watch::Target, watch::Watched};
use crate::event::{Action, DbusDraft, DbusHandler, Offer, ProcKind};
use crate::follow::What;
use crate::fs::UserDir;
use crate::icons;
use crate::interp::{show_nested_of, show_of, word_of, SessionState, ROOT_OWNER};
use crate::lock::Started;
use crate::picture::{Outcome, Waiting};
use crate::shell::{Anchor, Change, Watcher};
use crate::signal::{self, Host, NodeId};
use crate::system::{Key, Kind, Value as SystemValue};
use crate::words;
use crate::{nodes, proc as process, EnumDef, FnId, Panic, Program, Ty};
use kachel_diag::Span;
use kachel_rt::{self as rt, Owned};
use kachel_std::{
    AppsOp, AudioOp, BrightnessOp, CallsOp, ClipboardOp, CoverOp, DbusOp, FsOp, HttpOp, IconsOp, IdleOp, KeyboardOp,
    LockOp, NightlightOp, NiriOp, PictureOp, PolkitOp, ProcOp, ShellOp, SystemOp, TimeOp,
};
use niri_ipc::{Action as NiriAction, WorkspaceReferenceArg};

/// What a service needs from the evaluator that runs it (ADR 0049): the state of the session, the closures it calls, and
/// the thunks of the signals (`Host`). The interpreter and the JIT implement it.
pub trait ServiceHost: Host<Owned, Panic> {
    /// The state the session keeps: its signals, clock and sources.
    fn state(&self) -> &SessionState;
    fn state_mut(&mut self) -> &mut SessionState;
    /// Calls a closure value with `args`; `span` is where the caller calls it, for the stack of a panic.
    fn call_closure(&mut self, f: &Owned, args: Vec<Owned>, span: Span) -> Result<Owned, Panic>;
}

/// The frame that runs a service operation: the program, and the function whose call site is the operation. Its panics
/// start at this frame (frame 0 of the stack), and the sources it opens belong to it.
#[derive(Clone, Copy)]
pub struct Caller<'p> {
    pub program: &'p Program,
    pub func: FnId,
}

/// A panic in the frame `caller`, at `span` (frame 0 of the stack).
pub fn fail(caller: Caller<'_>, code: &'static str, message: &str, span: Span) -> Panic {
    let function = &caller.program.functions[caller.func];
    Panic {
        code,
        message: message.to_string(),
        file: function.file.clone(),
        span,
        stack: vec![crate::Frame { function: function.name.clone(), file: function.file.clone(), span }],
    }
}

/// An open source (SPEC 9.1): its identity is the owner, the call site and the arguments, or for a niri source (ADR 0027)
/// the owner and the operation. Its cell holds its value; its timer or process, or the niri service, updates the cell.
pub(crate) struct Source {
    pub(crate) owner: usize,
    pub(crate) site: Option<(FnId, Span)>,
    /// The arguments of the call, as runtime words (identity is compared on them).
    pub(crate) args: Vec<Owned>,
    pub(crate) cell: NodeId,
    pub(crate) name: String,
    pub(crate) niri: Option<NiriOp>,
}

/// The operations of `std/time` (ADR 0025, ADR 0107). `now` is a source: reading it is a tracked read of its
/// cell. `after` is an action, and `current` a clock of actions; a binding may run neither (E0510).
pub fn time_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: TimeOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        TimeOp::Format => unreachable!("kachel-rt runs time.format"),
        TimeOp::Between | TimeOp::Plus => unreachable!("kachel-rt runs time.between and time.plus"),
        TimeOp::Current => {
            if let Some(panic) = action_in_computation(caller, "time.current", span) {
                return Err(panic);
            }
            let now = h.state().sched.borrow().now_ms();
            Ok(word_of(Ty::Time, now as u64))
        }
        TimeOp::Now => {
            let interval = args[0].words()[0] as i64;
            if interval <= 0 {
                let message = format!("`time.now` needs a positive interval, found {}", show_of(&args[0]));
                return Err(fail(caller, "E0511", &message, span));
            }
            let cell = source_cell(h, caller, interval, span);
            read_source(h, cell)
        }
        TimeOp::After => {
            if let Some(panic) = action_in_computation(caller, "time.after", span) {
                return Err(panic);
            }
            let delay = args[0].words()[0] as i64;
            let callback = args.pop().expect("two arguments");
            h.state().sched.borrow_mut().schedule(delay, Action::Once { callback, span });
            Ok(words::owned_unit())
        }
    }
}

/// The cell of the `time.now(interval)` source that the call at `span` names, which is opened now if it is not open
/// yet. Its identity is the owner, the call site and the interval (SPEC 9.1). It holds the start of the current interval
/// and its timer keeps it up to date.
fn source_cell<H: ServiceHost>(h: &mut H, caller: Caller<'_>, interval: i64, span: Span) -> NodeId {
    let args = [word_of(Ty::Duration, interval as u64)];
    if let Some(cell) = open_source(h, caller, &args, span) {
        return cell;
    }
    let now = h.state().sched.borrow().now_ms();
    let start = now - now.rem_euclid(interval);
    let owned = word_of(Ty::Time, start as u64);
    let cell = h.state().signals.clone().cell(owned);
    let name = format!("source time.now({})", show_of(&args[0]));
    record_source(h, caller, args.to_vec(), span, name, cell);
    let delay = start.saturating_add(interval).saturating_sub(now);
    h.state().sched.borrow_mut().schedule(delay, Action::Tick { cell, interval });
    cell
}

/// The cell of the open source that the call at `span` of `caller` names with `args` (SPEC 9.1), if there is one: the
/// identity is the owner, the call site and the arguments.
fn open_source<H: ServiceHost>(h: &H, caller: Caller<'_>, args: &[Owned], span: Span) -> Option<NodeId> {
    let site = (caller.func, span);
    let state = h.state();
    state
        .sources
        .iter()
        .find(|s| s.owner == state.owner && s.site == Some(site) && s.args.as_slice() == args)
        .map(|s| s.cell)
}

/// Records a source that the call at `span` of `caller` just opened, owned by the current owner.
fn record_source<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    args: Vec<Owned>,
    span: Span,
    name: String,
    cell: NodeId,
) {
    let owner = h.state().owner;
    h.state_mut().sources.push(Source { owner, site: Some((caller.func, span)), args, cell, name, niri: None });
}

/// A tracked read of a source's cell: reading it makes the binding depend on the source (SPEC 9.2).
fn read_source<H: ServiceHost>(h: &mut H, cell: NodeId) -> Result<Owned, Panic> {
    let sig = h.state().signals.clone();
    sig.read(h, cell)
}

/// The error of an action that is called in a binding or a `derived` value (E0510), if it is one.
fn action_in_computation(caller: Caller<'_>, name: &str, span: Span) -> Option<Panic> {
    let forbidden = signal::forbid_in_computation(name, span).err()?;
    let at = forbidden.origin.start;
    let message = format!("`{name}` is called in a binding or derived value, computed at {}:{}", at.line, at.col);
    Some(fail(caller, "E0510", &message, span))
}

/// A read of a niri source (ADR 0027): the cell of the source that the owner opened, which is opened now if it is not
/// open yet. Its identity is the owner and the operation, and the service writes it when its state changes.
pub fn niri_source<H: ServiceHost>(h: &mut H, caller: Caller<'_>, op: NiriOp) -> Result<Owned, Panic> {
    let cell = match h.state().sources.iter().find(|s| s.owner == h.state().owner && s.niri == Some(op)) {
        Some(source) => source.cell,
        None => {
            let owned = niri_value(h.state(), caller.program, op);
            let cell = h.state().signals.clone().cell(owned);
            let name = format!("source niri.{}", niri_source_name(op));
            let owner = h.state().owner;
            h.state_mut().sources.push(Source { owner, site: None, args: Vec::new(), cell, name, niri: Some(op) });
            cell
        }
    };
    read_source(h, cell)
}

/// The actions of `kachel/niri` (ADR 0027). A source operation is read as a source. An action is an error inside a
/// binding (E0510); otherwise the service applies it, and the events it reports run on the loop.
pub fn niri_native<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: NiriOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    if op.is_source() {
        return niri_source(h, caller, op);
    }
    let name = match op {
        NiriOp::FocusWorkspace => "niri.focus_workspace",
        NiriOp::Spawn => "niri.spawn",
        NiriOp::ChangeMonitor => "niri.change_monitor",
        NiriOp::PowerOffMonitors => "niri.power_off_monitors",
        NiriOp::SwitchKeyboardLayout => "niri.switch_keyboard_layout",
        _ => "niri.focus_window",
    };
    if let Some(panic) = action_in_computation(caller, name, span) {
        return Err(panic);
    }
    if let NiriOp::ChangeMonitor = op {
        let callback = args.pop().expect("three arguments");
        let changes = crate::niri_change::changes(&args[1]);
        h.state().sched.borrow_mut().change_monitor(text(&args[0]), changes, callback, span);
        return Ok(words::owned_unit());
    }
    if let NiriOp::SwitchKeyboardLayout = op {
        let callback = args.pop().expect("two arguments");
        let index = args[0].words()[0] as i64;
        h.state().sched.borrow_mut().switch_keyboard_layout(index, callback, span);
        return Ok(words::owned_unit());
    }
    if let NiriOp::PowerOffMonitors = op {
        let events = h.state().sched.borrow_mut().niri_act(NiriAction::PowerOffMonitors {});
        for event in events {
            h.state().sched.borrow_mut().schedule(0, Action::Niri(event));
        }
        return Ok(words::owned_unit());
    }
    if let NiriOp::Spawn = op {
        // SAFETY: the word is the argument of type [string] (`kachel/niri`), a live array while `args` lives.
        let command: Vec<String> =
            unsafe { rt::array_words(args[0].words()[0]).iter().map(|&s| rt::str_get(s).to_string()).collect() };
        if command.is_empty() {
            let message = "`niri.spawn` needs a command, but its argv is empty";
            return Err(fail(caller, "E0512", message, span));
        }
        let events = h.state().sched.borrow_mut().niri_act(NiriAction::Spawn { command });
        for event in events {
            h.state().sched.borrow_mut().schedule(0, Action::Niri(event));
        }
        return Ok(words::owned_unit());
    }
    let id = args[0].words()[0] as i64;
    // A negative id names nothing: it is not sent, and the warning says so (W0005, ADR 0027).
    let Ok(id) = u64::try_from(id) else {
        crate::logged_eprintln!("warning[W0005]: niri: invalid id {id}; the action is not sent");
        return Ok(words::owned_unit());
    };
    let action = match op {
        NiriOp::FocusWorkspace => NiriAction::FocusWorkspace { reference: WorkspaceReferenceArg::Id(id) },
        _ => NiriAction::FocusWindow { id },
    };
    let events = h.state().sched.borrow_mut().niri_act(action);
    for event in events {
        h.state().sched.borrow_mut().schedule(0, Action::Niri(event));
    }
    Ok(words::owned_unit())
}

/// The actions of `kachel/shell` (ADR 0030, ADR 0098). All are errors inside a binding (E0510).
pub fn shell_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: ShellOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        ShellOp::Bar => {
            let anchor = Anchor::from_tag(args[1].words()[0] as usize);
            if let Some(panic) = action_in_computation(caller, anchor.names().0, span) {
                return Err(panic);
            }
            let root = args.pop().expect("four arguments");
            let height = f64::from_bits(args.pop().expect("three arguments").words()[0]);
            let output = text(&args[0]).to_string();
            h.state().sched.borrow_mut().open_surface(&output, anchor, height, root);
            Ok(words::owned_unit())
        }
        ShellOp::MoveBar => {
            if let Some(panic) = action_in_computation(caller, "shell.move_bar", span) {
                return Err(panic);
            }
            let to = Anchor::from_tag(args[2].words()[0] as usize);
            let from = Anchor::from_tag(args[1].words()[0] as usize);
            let output = text(&args[0]).to_string();
            h.state().sched.borrow_mut().move_bar(&output, from, to);
            Ok(words::owned_unit())
        }
        ShellOp::EachOutput => {
            if let Some(panic) = action_in_computation(caller, "shell.each_output", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("one argument");
            h.state().sched.borrow_mut().surfaces.watchers.push(Watcher { callback, span, known: Vec::new() });
            check_outputs(h);
            Ok(words::owned_unit())
        }
        ShellOp::OnChange => {
            if let Some(panic) = action_in_computation(caller, "shell.on_change", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("two arguments");
            let read = args.pop().expect("one argument");
            // The program owns the binding, so that it outlives the component whose handler made it.
            let signals = h.state().signals();
            let id = nodes::binding(&signals, h, ROOT_OWNER, read, span);
            signals.peek(id)?;
            h.state().sched.borrow_mut().surfaces.changes.push(Change { id, callback, span });
            Ok(words::owned_unit())
        }
        ShellOp::ActivationToken => {
            if let Some(panic) = action_in_computation(caller, "shell.activation_token", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("one argument");
            h.state().sched.borrow_mut().ask_token(callback, span);
            Ok(words::owned_unit())
        }
    }
}

/// The operations of `kachel/polkit` (ADR 0121, #351): the reads of the user, the names and the session of the run, and the
/// conversation with polkit's helper. `Talk` opens it (an action: its lines call the callback, and it is -1 when there is no
/// helper), `Send` answers the open prompt (false when the answer has a line end or a NUL, or there is no such conversation),
/// and `Stop` ends it. The answer is wiped from the native buffer after its write; it is in no state and no log.
pub fn polkit_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: PolkitOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    Ok(match op {
        PolkitOp::Uid => words::owned_int(crate::polkit::uid()),
        PolkitOp::UserName => words::owned_str(&crate::polkit::user_name(args[0].words()[0] as i64)),
        PolkitOp::Comm => words::owned_str(&crate::polkit::comm(text(&args[0]))),
        PolkitOp::Session => words::owned_str(&crate::polkit::session()),
        PolkitOp::Locale => words::owned_str(&crate::polkit::locale()),
        PolkitOp::Talk => {
            if let Some(panic) = action_in_computation(caller, "polkit.talk", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("three arguments");
            let user = text(&args[0]).to_string();
            let Some(link) = crate::polkit::talk::link() else {
                return Ok(words::owned_int(-1));
            };
            match crate::polkit::talk::open(&link, &user) {
                Err(_) => words::owned_int(-1),
                Ok(pipe) => {
                    // The socket gets the user as a line first; the program has it as its argument.
                    let mut initial = Vec::new();
                    if matches!(link, crate::polkit::talk::Link::Socket(_)) {
                        initial.push(format!("{user}\n").into_bytes());
                    }
                    // The cookie is copied straight into the written line, which is wiped after its write: no copy of it stays.
                    initial.push(format!("{}\n", text(&args[1])).into_bytes());
                    let id = h.state().sched.borrow_mut().open_talk(callback, span, pipe, initial);
                    words::owned_int(id as i64)
                }
            }
        }
        PolkitOp::Send => {
            if let Some(panic) = action_in_computation(caller, "polkit.send", span) {
                return Err(panic);
            }
            let id = args[0].words()[0] as i64;
            let line = text(&args[1]);
            let sent = if id < 0 || line.contains(['\n', '\0']) {
                false
            } else {
                let mut bytes = line.as_bytes().to_vec();
                bytes.push(b'\n');
                h.state().sched.borrow().send_talk(id as u64, bytes)
            };
            words::owned_bool(sent)
        }
        PolkitOp::Stop => {
            if let Some(panic) = action_in_computation(caller, "polkit.stop", span) {
                return Err(panic);
            }
            let id = args[0].words()[0] as i64;
            h.state().sched.borrow_mut().stop_talk(id as u64);
            words::owned_unit()
        }
    })
}

/// The operations of `kachel/icons` (ADR 0106). Both are functions of their arguments and of the files that the lookup
/// of the run finds; neither is a source nor an action, so neither is refused in a binding.
pub fn icons_op(op: IconsOp, args: &[Owned]) -> Owned {
    match op {
        IconsOp::Find => {
            let size = (args[3].words()[0] as i64).clamp(0, i64::from(u32::MAX)) as u32;
            let scale = f64::from_bits(args[4].words()[0]);
            let found = icons::find(text(&args[0]), text(&args[1]), text(&args[2]), size, scale);
            let (ok, path) = match found {
                Some(path) => (1u64, path.to_string_lossy().into_owned()),
                None => (0, String::new()),
            };
            Owned::new(vec![ok, rt::str_new(&path)], rt::type_info(&Ty::Tuple(vec![Ty::Bool, Ty::Str])))
        }
        IconsOp::MaySettings => words::owned_bool(icons::may_read_settings()),
        IconsOp::Pixels => {
            // SAFETY: the word is the argument of type `Bytes`, a live object while `args` lives.
            let data = unsafe { rt::bytes_get(args[0].words()[0]) };
            let number = |i: usize| args[i].words()[0] as i64;
            let form = match kachel_image::pixels::Layout::from_tag(number(4)) {
                Some(layout) => kachel_image::pixels::pixels(data, number(1), number(2), number(3), layout, number(5)),
                None => kachel_image::pixels::broken("the layout is not one of Rgb, Rgba and Argb"),
            };
            Owned::new(vec![rt::bytes_new(&form)], rt::type_info(&Ty::Bytes))
        }
        IconsOp::Png => {
            // SAFETY: the word is the argument of type `Bytes`, a live object while `args` lives.
            let data = unsafe { rt::bytes_get(args[0].words()[0]) };
            let form = kachel_image::pixels::png(data, args[1].words()[0] as i64);
            Owned::new(vec![rt::bytes_new(&form)], rt::type_info(&Ty::Bytes))
        }
        IconsOp::Broken => {
            let form = kachel_image::pixels::broken(&text(&args[0]));
            Owned::new(vec![rt::bytes_new(&form)], rt::type_info(&Ty::Bytes))
        }
    }
}

/// The operations of `std/fs` (ADR 0093). A read and a write are errors inside a binding (E0510): the read would go stale
/// there. `watch` and `list` are sources, identified like `time.now`.
pub fn fs_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: FsOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    let string = |s: &str| Owned::new(vec![rt::str_new(s)], rt::type_info(&Ty::Str));
    match op {
        FsOp::Read => {
            if let Some(panic) = action_in_computation(caller, "fs.read", span) {
                return Err(panic);
            }
            let read = h.state().sched.borrow().files.read(text(&args[0]));
            let (ok, text) = match read {
                Ok(text) => (1, text),
                Err(error) => (0, error),
            };
            Ok(Owned::new(vec![ok, rt::str_new(&text)], rt::type_info(&Ty::Tuple(vec![Ty::Bool, Ty::Str]))))
        }
        FsOp::Write => {
            if let Some(panic) = action_in_computation(caller, "fs.write", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("three arguments");
            let written = {
                let mut sched = h.state().sched.borrow_mut();
                let now = sched.now_ms();
                let written = sched.files.write(text(&args[0]), text(&args[1]), now);
                sched.wrote_file();
                written
            };
            let value = string(&written.err().unwrap_or_default());
            h.state().sched.borrow_mut().schedule(0, Action::Answer { callback, value, span });
            Ok(words::owned_unit())
        }
        FsOp::Watch | FsOp::List => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let (what, name) = if op == FsOp::Watch { (What::Text, "watch") } else { (What::Entries, "list") };
                    let signals = h.state().signals.clone();
                    let cell =
                        h.state().sched.borrow_mut().follow_path(what, text(&args[0]), |first| signals.cell(first));
                    let name = format!("source fs.{name}({})", show_nested_of(&args[0]));
                    record_source(h, caller, args, span, name, cell);
                    cell
                }
            };
            read_source(h, cell)
        }
        FsOp::Dir => {
            let dir = UserDir::from_tag(args[0].words()[0] as i64);
            let path = h.state().sched.borrow().files.dir(dir);
            Ok(string(&path))
        }
    }
}

/// The panic of a target or name of an offer that is empty, has white space or starts with `-` (E0517), if it is one.
fn offer_name_problem(caller: Caller<'_>, what: &str, value: &str, span: Span) -> Option<Panic> {
    if !value.is_empty() && !value.starts_with('-') && !value.contains(char::is_whitespace) {
        return None;
    }
    let message = format!("calls.offer: the {what} `{value}` must not be empty, contain white space or start with `-`");
    Some(fail(caller, "E0517", &message, span))
}

/// The operations of `kachel/calls` (ADR 0111, #283). An offer is an action: it is kept in the scheduler, with the
/// adapter that the inspector calls. `args` are the target, the name, the types of the parameters, their names (none
/// when the function is not a named one), the type of the result, and the adapter.
pub fn calls_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: CallsOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        CallsOp::Offer => {
            if let Some(panic) = action_in_computation(caller, "calls.offer", span) {
                return Err(panic);
            }
            let adapter = args.pop().expect("six arguments");
            let target = text(&args[0]).to_string();
            let name = text(&args[1]).to_string();
            if let Some(panic) = offer_name_problem(caller, "target", &target, span)
                .or_else(|| offer_name_problem(caller, "name", &name, span))
            {
                return Err(panic);
            }
            let offered = h.state().sched.borrow().offers.iter().any(|o| o.target == target && o.name == name);
            if offered {
                let message = format!("calls.offer: `{name}` is already offered at `{target}` in this run");
                return Err(fail(caller, "E0516", &message, span));
            }
            let offer = Offer {
                target,
                name,
                params: strings(&args[2]),
                names: strings(&args[3]),
                result: text(&args[4]).to_string(),
                adapter,
                span,
            };
            h.state().sched.borrow_mut().offers.push(offer);
            Ok(words::owned_unit())
        }
    }
}

/// The text of an address of 4 bytes (IPv4) or 16 bytes (IPv6), written as Rust writes it; `None` for any other length.
fn address_text_of(payload: &[u8]) -> Option<String> {
    match payload.len() {
        4 => Some(std::net::Ipv4Addr::from(<[u8; 4]>::try_from(payload).ok()?).to_string()),
        16 => Some(std::net::Ipv6Addr::from(<[u8; 16]>::try_from(payload).ok()?).to_string()),
        _ => None,
    }
}

/// The operations of `kachel/dbus` (ADR 0102, #262). `bytes_len` reads a value; `call_raw` is an action whose answer comes
/// later as a handler. The values of the answer have the type `[Value]` of the enum `kachel/dbus` declares.
pub fn dbus_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: DbusOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        DbusOp::BytesLen => {
            // SAFETY: the word is the argument of type `Bytes`, a live object while `args` lives.
            let len = unsafe { rt::bytes_get(args[0].words()[0]) }.len();
            Ok(Owned::new(vec![len as u64], rt::type_info(&Ty::Int)))
        }
        DbusOp::TextOk => {
            // SAFETY: the word is the argument of type `Bytes`, a live object while `args` lives.
            let payload = unsafe { rt::bytes_get(args[0].words()[0]) };
            Ok(words::owned_bool(std::str::from_utf8(payload).is_ok()))
        }
        DbusOp::Text => {
            // SAFETY: the word is the argument of type `Bytes`, a live object while `args` lives.
            let payload = unsafe { rt::bytes_get(args[0].words()[0]) };
            Ok(words::owned_str(std::str::from_utf8(payload).unwrap_or("")))
        }
        DbusOp::BytesOf => Ok(Owned::new(vec![rt::bytes_new(text(&args[0]).as_bytes())], rt::type_info(&Ty::Bytes))),
        DbusOp::AddressOk => {
            // SAFETY: the word is the argument of type `Bytes`, a live object while `args` lives.
            let payload = unsafe { rt::bytes_get(args[0].words()[0]) };
            Ok(words::owned_bool(address_text_of(payload).is_some()))
        }
        DbusOp::Address => {
            // SAFETY: the word is the argument of type `Bytes`, a live object while `args` lives.
            let payload = unsafe { rt::bytes_get(args[0].words()[0]) };
            Ok(words::owned_str(&address_text_of(payload).unwrap_or_default()))
        }
        DbusOp::Property => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let watch = dbus::Watch::Property {
                        bus: args[0].words()[0],
                        service: text(&args[1]).to_string(),
                        path: text(&args[2]).to_string(),
                        interface: text(&args[3]).to_string(),
                        name: text(&args[4]).to_string(),
                    };
                    let name = format!("source dbus.property({})", watch_text(&watch));
                    open_dbus_source(h, caller, watch, name, args, span, "the source is none")
                }
            };
            read_source(h, cell)
        }
        DbusOp::Names => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let watch = dbus::Watch::Names { bus: args[0].words()[0] };
                    let name = format!("source dbus.names({})", watch.bus());
                    open_dbus_source(h, caller, watch, name, args, span, "the source is none")
                }
            };
            read_source(h, cell)
        }
        DbusOp::OnSignal => {
            if let Some(panic) = action_in_computation(caller, "dbus.on_signal", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("six arguments");
            let watch = dbus::Watch::Signal {
                bus: args[0].words()[0],
                service: text(&args[1]).to_string(),
                path: text(&args[2]).to_string(),
                interface: text(&args[3]).to_string(),
                name: text(&args[4]).to_string(),
            };
            let id = dbus::Calls::next_id();
            if begin_watch(h, id, &watch, "the handler is not called").is_some() {
                let def = dbus_value_def(caller).clone();
                let target = Target::Callback { callback, span };
                h.state().sched.borrow_mut().dbus_watches.insert(id, Watched::new(watch, target, &def, None));
            }
            Ok(words::owned_unit())
        }
        DbusOp::Own => {
            if let Some(panic) = action_in_computation(caller, "dbus.own", span) {
                return Err(panic);
            }
            let name = text(&args[0]).to_string();
            let mut sched = h.state().sched.borrow_mut();
            if let Err(why) = dbus::value::check_bus_name(&name) {
                crate::logged_eprintln!("warning[W0021]: dbus: {why}; the name is not owned");
            } else if !sched.dbus.connected() {
                sched.dbus.warn_no_bus(0);
            } else {
                sched.dbus_names.insert(name.clone());
                let updates = sched.dbus.own(&name);
                for (id, update) in updates {
                    sched.queue.borrow_mut().push_back((None, crate::event::Action::DbusUpdate { id, update }));
                }
            }
            Ok(words::owned_unit())
        }
        DbusOp::Owns => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let watch = dbus::Watch::Owns { name: text(&args[0]).to_string() };
                    let name = format!("source dbus.owns(\"{}\")", text(&args[0]));
                    open_dbus_source(h, caller, watch, name, args, span, "the source is false")
                }
            };
            read_source(h, cell)
        }
        DbusOp::Serve => {
            if let Some(panic) = action_in_computation(caller, "dbus.serve", span) {
                return Err(panic);
            }
            let interface = dbus::serve::Interface {
                name: text(&args[2]).to_string(),
                methods: Vec::new(),
                properties: Vec::new(),
                signals: Vec::new(),
            };
            let bus = args[0].words()[0];
            let draft = DbusDraft { bus, path: text(&args[1]).to_string(), interface, error: None };
            h.state().sched.borrow_mut().dbus_draft = Some(draft);
            Ok(words::owned_unit())
        }
        DbusOp::ServeMethod => {
            let handler = args.pop().expect("six arguments");
            let name = text(&args[0]).to_string();
            let takes = strings(&args[1]).into_iter().zip(strings(&args[2])).collect();
            let gives = strings(&args[3]).into_iter().zip(strings(&args[4])).collect();
            let def = dbus_value_def(caller).clone();
            let method = dbus::serve::Method {
                name,
                takes,
                gives,
                handler: DbusHandler { callback: handler, span, def, later: false },
            };
            if let Some(draft) = h.state().sched.borrow_mut().dbus_draft.as_mut() {
                draft.interface.methods.push(method);
            }
            Ok(words::owned_unit())
        }
        DbusOp::ServeLater => {
            let handler = args.pop().expect("six arguments");
            let name = text(&args[0]).to_string();
            let takes = strings(&args[1]).into_iter().zip(strings(&args[2])).collect();
            let gives = strings(&args[3]).into_iter().zip(strings(&args[4])).collect();
            let def = dbus_value_def(caller).clone();
            let method = dbus::serve::Method {
                name,
                takes,
                gives,
                handler: DbusHandler { callback: handler, span, def, later: true },
            };
            if let Some(draft) = h.state().sched.borrow_mut().dbus_draft.as_mut() {
                draft.interface.methods.push(method);
            }
            Ok(words::owned_unit())
        }
        DbusOp::Answer => {
            if let Some(panic) = action_in_computation(caller, "dbus.answer", span) {
                return Err(panic);
            }
            let id = args[0].words()[0];
            let (name, message) = (text(&args[1]).to_string(), text(&args[2]).to_string());
            let mut sched = h.state().sched.borrow_mut();
            crate::event::answer_open(&mut sched, id, &name, &message, &args[3]);
            Ok(words::owned_unit())
        }
        DbusOp::Hold => {
            if let Some(panic) = action_in_computation(caller, "dbus.hold", span) {
                return Err(panic);
            }
            let number = descriptor_number(caller, &args[0]);
            let held = h.state().sched.borrow_mut().hold_descriptor(number);
            Ok(words::owned_bool(held))
        }
        DbusOp::Release => {
            if let Some(panic) = action_in_computation(caller, "dbus.release", span) {
                return Err(panic);
            }
            let number = descriptor_number(caller, &args[0]);
            h.state().sched.borrow_mut().release_descriptor(number);
            Ok(words::owned_unit())
        }
        DbusOp::ServeProperty => {
            let def = dbus_value_def(caller).clone();
            let read = dbus::value::read(&args[1], &def);
            let mut sched = h.state().sched.borrow_mut();
            if let Some(draft) = sched.dbus_draft.as_mut() {
                match read {
                    Ok(value) => draft.interface.properties.push((text(&args[0]).to_string(), value)),
                    Err(why) => draft.error = draft.error.take().or(Some(why)),
                }
            }
            Ok(words::owned_unit())
        }
        DbusOp::ServeSignal => {
            let names = strings(&args[1]);
            let sigs = strings(&args[2]);
            let signal =
                dbus::serve::Signal { name: text(&args[0]).to_string(), args: names.into_iter().zip(sigs).collect() };
            if let Some(draft) = h.state().sched.borrow_mut().dbus_draft.as_mut() {
                draft.interface.signals.push(signal);
            }
            Ok(words::owned_unit())
        }
        DbusOp::ServeEnd => {
            let mut sched = h.state().sched.borrow_mut();
            let Some(draft) = sched.dbus_draft.take() else {
                return Ok(words::owned_unit());
            };
            let bus = draft.bus;
            if !sched.dbus.connected() {
                sched.dbus.warn_no_bus(bus);
            } else {
                let (path, interface) = (draft.path.clone(), draft.interface.name.clone());
                let served =
                    draft.error.map_or_else(|| sched.served[bus as usize].serve(&draft.path, draft.interface), Err);
                match served {
                    Ok(()) => {
                        sched.dbus.record_line(&dbus::fake::serve_line_on(bus, &path, &interface));
                        sched.dbus.serve_on(bus);
                    }
                    Err(why) => {
                        crate::logged_eprintln!("warning[W0021]: dbus: the object `{path}` is not served: {why}")
                    }
                }
            }
            Ok(words::owned_unit())
        }
        DbusOp::SetProperty => {
            if let Some(panic) = action_in_computation(caller, "dbus.set_property", span) {
                return Err(panic);
            }
            let bus = args[0].words()[0];
            let (path, interface, name) = (text(&args[1]), text(&args[2]), text(&args[3]));
            let def = dbus_value_def(caller).clone();
            let value = match dbus::value::read(&args[4], &def) {
                Ok(value) => value,
                Err(why) => {
                    warn_not_sent(path, interface, name, &why);
                    return Ok(words::owned_unit());
                }
            };
            let mut sched = h.state().sched.borrow_mut();
            match sched.served[bus as usize].set_property(path, interface, name, value.clone()) {
                Ok(dbus::serve::Change::Same) => {}
                Ok(dbus::serve::Change::Changed) => {
                    let entries = vec![(Value::Str(name.to_string()), Value::Variant(Box::new(value)))];
                    let changed = Value::Dict("s".to_string(), "v".to_string(), entries);
                    let invalidated = Value::Array("s".to_string(), Vec::new());
                    let args = [Value::Str(interface.to_string()), changed, invalidated];
                    sched.dbus.emit(bus, path, dbus::serve::PROPERTIES, "PropertiesChanged", &args);
                }
                Err(why) => warn_not_sent(path, interface, name, &why),
            }
            Ok(words::owned_unit())
        }
        DbusOp::Emit => {
            if let Some(panic) = action_in_computation(caller, "dbus.emit", span) {
                return Err(panic);
            }
            let bus = args[0].words()[0];
            let (path, interface, name) = (text(&args[1]), text(&args[2]), text(&args[3]));
            let def = dbus_value_def(caller).clone();
            let values = match dbus::value::read_array(&args[4], &def) {
                Ok(values) => values,
                Err(why) => {
                    warn_not_sent(path, interface, name, &why);
                    return Ok(words::owned_unit());
                }
            };
            let mut sched = h.state().sched.borrow_mut();
            match sched.served[bus as usize].check_emit(path, interface, name, &values) {
                Ok(()) => sched.dbus.emit(bus, path, interface, name, &values),
                Err(why) => warn_not_sent(path, interface, name, &why),
            }
            Ok(words::owned_unit())
        }
        DbusOp::Call => {
            if let Some(panic) = action_in_computation(caller, "dbus.call", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("eight arguments");
            let limit = args.pop().expect("seven arguments").words()[0] as i64;
            let values = args.pop().expect("six arguments");
            let method = text(&args.pop().expect("five arguments")).to_string();
            let interface = text(&args.pop().expect("four arguments")).to_string();
            let path = text(&args.pop().expect("three arguments")).to_string();
            let service = text(&args.pop().expect("two arguments")).to_string();
            let bus = args.pop().expect("one argument").words()[0];
            let def = dbus_value_def(caller);
            let parsed = dbus::value::read_array(&values, def);
            let mut sched = h.state().sched.borrow_mut();
            let refused = if limit <= 0 {
                Some(format!("the limit of a call is positive, found {limit} ms"))
            } else {
                match &parsed {
                    Ok(args) => dbus::value::check_call(&service, &path, &interface, &method, args).err(),
                    Err(why) => Some(why.clone()),
                }
            };
            let head = dbus::Request { bus, service, path, interface, method, args: Vec::new() };
            if let Some(why) = refused {
                let id = sched.dbus.open(callback, span, def, head);
                sched.dbus_answer(id, dbus::Reply::error(dbus::INVALID_ARGS, &why));
                return Ok(words::owned_unit());
            }
            let args = parsed.unwrap_or_default();
            let request = dbus::Request { args, ..head };
            let id = sched.dbus.open(callback, span, def, request.clone());
            sched.schedule(limit, Action::DbusLimit { id });
            match sched.dbus.send(id, &request) {
                dbus::Outcome::Now(reply) => sched.dbus_answer(id, reply),
                dbus::Outcome::After(ms, reply) => {
                    sched.schedule(ms, Action::DbusAnswer { id, reply });
                }
                dbus::Outcome::Later => {}
            }
            Ok(words::owned_unit())
        }
    }
}

/// The strings of a `[string]` argument.
fn strings(owned: &Owned) -> Vec<String> {
    // SAFETY: the word is the argument of type [string], a live array while `owned` lives; its items are strings.
    unsafe { rt::array_words(owned.words()[0]).iter().map(|&s| rt::str_get(s).to_string()).collect() }
}

/// The warning of a value of the shell that is not sent (W0023): the member, the object and why.
fn warn_not_sent(path: &str, interface: &str, member: &str, why: &str) {
    crate::logged_eprintln!("warning[W0023]: dbus: `{member}` at `{path}` (`{interface}`) is not sent: {why}");
}

/// The declaration of `dbus.Value`, which the values of `kachel/dbus` have (the package is imported when a service is used).
/// The number of the descriptor that the value `owned` of `dbus.Value` holds, unwrapping variants (ADR 0116). A value
/// that is no descriptor, or cannot be read, is 0, which no descriptor has.
fn descriptor_number(caller: Caller<'_>, owned: &Owned) -> u64 {
    let mut value = match dbus::value::read(owned, dbus_value_def(caller)) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    while let dbus::value::Value::Variant(inner) = value {
        value = *inner;
    }
    match value {
        dbus::value::Value::Fd(number) => u64::try_from(number).unwrap_or(0),
        _ => 0,
    }
}

fn dbus_value_def(caller: Caller<'_>) -> &EnumDef {
    caller
        .program
        .enums
        .iter()
        .find(|def| def.package == "kachel/dbus" && def.name == "Value")
        .expect("kachel/dbus declares Value when it is imported")
}

/// Starts the watch `id` of `kachel/dbus` (#263) and returns the update the backend knows at once. None when the watch is
/// not sent: its names are not valid, or there is no bus. Then a warning says why (W0021), and `consequence` what the
/// program gets instead.
fn begin_watch<H: ServiceHost>(h: &H, id: u64, watch: &dbus::Watch, consequence: &str) -> Option<Option<dbus::Update>> {
    if let Err(why) = dbus::watch::check(watch) {
        crate::logged_eprintln!("warning[W0021]: dbus: {why}; {consequence}");
        return None;
    }
    let mut sched = h.state().sched.borrow_mut();
    if !sched.dbus.connected() {
        sched.dbus.warn_no_bus(watch.bus());
        return None;
    }
    Some(sched.dbus.watch(id, watch))
}

/// Opens the source of a watch of `kachel/dbus` (#263): its cell holds the value the backend knows at once, or none. The
/// source is recorded with its arguments, as the other sources are, so a read with the same arguments shares it.
#[allow(clippy::too_many_arguments)]
fn open_dbus_source<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    watch: dbus::Watch,
    name: String,
    args: Vec<Owned>,
    span: Span,
    consequence: &str,
) -> NodeId {
    let def = dbus_value_def(caller).clone();
    let id = dbus::Calls::next_id();
    let started = begin_watch(h, id, &watch, consequence);
    let last = dbus::watch::last_of(started.clone().flatten());
    let initial = match &watch {
        dbus::Watch::Owns { .. } => dbus::watch::owns_initial(last.as_ref()),
        _ => dbus::watch::initial(last.as_ref(), &def),
    };
    let cell = h.state().signals.clone().cell(initial);
    if started.is_some() {
        let target = Target::Cell(cell);
        h.state().sched.borrow_mut().dbus_watches.insert(id, Watched::new(watch, target, &def, last));
    }
    record_source(h, caller, args, span, name, cell);
    cell
}

/// The text of a watch for the name of its source: its bus and its names.
fn watch_text(watch: &dbus::Watch) -> String {
    match watch {
        dbus::Watch::Property { bus, service, path, interface, name } => {
            format!("{bus}, \"{service}\", \"{path}\", \"{interface}\", \"{name}\"")
        }
        other => format!("{}", other.bus()),
    }
}

/// The pictures of `kachel/material` (ADR 0092). `Color` is a source, identified by the path alone, so that a program
/// changes the style without another read; `Load` is an action.
pub fn picture_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: PictureOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    let file = caller_places(h, caller).file(text(&args[0]));
    match op {
        PictureOp::Color => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let cell = h.state().signals.clone().cell(picture_state(None));
                    let name = format!("source material.from_picture({})", show_nested_of(&args[0]));
                    record_source(h, caller, args, span, name, cell);
                    h.state().sched.borrow_mut().pictures.ask(file, Waiting::Source(cell));
                    cell
                }
            };
            read_source(h, cell)
        }
        PictureOp::Load => {
            if let Some(panic) = action_in_computation(caller, "material.load_picture", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("two arguments");
            h.state().sched.borrow_mut().pictures.ask(file, Waiting::Action { callback, span });
            Ok(words::owned_unit())
        }
    }
}

/// Where the paths of pictures are, for the program of `caller`.
fn caller_places<H: ServiceHost>(h: &H, caller: Caller<'_>) -> kachel_image::Places {
    h.state().sched.borrow().files.places(&caller.program.root_dir)
}

/// The words of a color of a picture; a picture without a usable one is transparent.
fn picture_color(color: Option<[u8; 3]>) -> u64 {
    color.map_or(0, |[r, g, b]| u64::from(u32::from_le_bytes([r, g, b, 255])))
}

/// The value of `picture_raw`: the picture is still read (None), its color, or the error.
pub(crate) fn picture_state(outcome: Option<Outcome>) -> Owned {
    let (state, error, color) = match outcome {
        None => (0, String::new(), 0),
        Some(Ok(color)) => (1, String::new(), picture_color(color)),
        Some(Err(error)) => (2, error, 0),
    };
    Owned::new(vec![state, rt::str_new(&error), color], rt::type_info(&Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Color])))
}

/// The arguments of the callback of `load_picture_raw`.
pub(crate) fn picture_answer(outcome: Outcome) -> Vec<Owned> {
    let (error, color) = match outcome {
        Ok(color) => (String::new(), picture_color(color)),
        Err(error) => (error, 0),
    };
    vec![
        Owned::new(vec![rt::str_new(&error)], rt::type_info(&Ty::Str)),
        Owned::new(vec![color], rt::type_info(&Ty::Color)),
    ]
}

/// The operations of `kachel/media` (ADR 0104, #274). `cover_raw` is a source: the file of the picture at its address,
/// or "" while it loads, when it failed and when there is none. A cell that is new gets its value now (a file at once),
/// and the loads of the thread answer later (`covers`).
pub fn cover_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: CoverOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    let CoverOp::Load = op;
    let url = words::text_of(&args[0]).unwrap_or_default().to_string();
    let now = std::time::Instant::now();
    let owned_args = args.clone();
    let cell = match open_source(h, caller, &owned_args, span) {
        Some(cell) => {
            let _ = h.state().sched.borrow_mut().covers.ask(&url, cell, false, now);
            cell
        }
        None => {
            let name = format!("source media.cover({})", show_nested_of(&args[0]));
            let cell = h.state().signals.clone().cell(words::owned_str(""));
            record_source(h, caller, owned_args, span, name, cell);
            let value = h.state().sched.borrow_mut().covers.ask(&url, cell, true, now);
            if !value.is_empty() {
                h.state().signals.clone().write(cell, words::owned_str(&value));
            }
            cell
        }
    };
    read_source(h, cell)
}

/// The value of the list of `kachel/apps`: an array of tuples, as `list_raw` gives them (ADR 0112).
pub fn apps_value(list: &[crate::apps::Desktop]) -> Owned {
    let strs_ty = Ty::Array(Box::new(Ty::Str));
    let action_ty = Ty::Tuple(vec![Ty::Str, Ty::Str, Ty::Str]);
    let actions_ty = Ty::Array(Box::new(action_ty.clone()));
    let app_ty = Ty::Tuple(vec![
        Ty::Str,
        Ty::Str,
        Ty::Str,
        Ty::Str,
        strs_ty.clone(),
        strs_ty.clone(),
        Ty::Str,
        Ty::Bool,
        Ty::Str,
        actions_ty.clone(),
    ]);
    let strs = |items: &[String]| {
        rt::build::array(rt::type_info(&strs_ty), items.iter().map(|s| vec![rt::str_new(s)]).collect())
    };
    let apps: Vec<Vec<u64>> = list
        .iter()
        .map(|d| {
            let actions = d
                .actions
                .iter()
                .map(|a| {
                    rt::build::tuple(
                        rt::type_info(&action_ty),
                        vec![vec![rt::str_new(&a.id)], vec![rt::str_new(&a.name)], vec![rt::str_new(&a.icon)]],
                    )
                })
                .collect();
            rt::build::tuple(
                rt::type_info(&app_ty),
                vec![
                    vec![rt::str_new(&d.id)],
                    vec![rt::str_new(&d.name)],
                    vec![rt::str_new(&d.generic_name)],
                    vec![rt::str_new(&d.comment)],
                    strs(&d.keywords),
                    strs(&d.categories),
                    vec![rt::str_new(&d.icon)],
                    vec![u64::from(d.terminal)],
                    vec![rt::str_new(&d.wm_class)],
                    rt::build::array(rt::type_info(&actions_ty), actions),
                ],
            )
        })
        .collect();
    let whole = Ty::Array(Box::new(app_ty.clone()));
    let info = rt::type_info(&whole);
    Owned::new(rt::build::array(info, apps), info)
}

/// The result of `plan_raw`: the kind, the text and the list (ADR 0112).
fn plan_owned(kind: u64, text: &str, list: &[String]) -> Owned {
    let list_ty = Ty::Array(Box::new(Ty::Str));
    let ty = Ty::Tuple(vec![Ty::Int, Ty::Str, list_ty.clone()]);
    let info = rt::type_info(&ty);
    let items = list.iter().map(|s| vec![rt::str_new(s)]).collect();
    Owned::new(
        rt::build::tuple(
            info,
            vec![vec![kind], vec![rt::str_new(text)], rt::build::array(rt::type_info(&list_ty), items)],
        ),
        info,
    )
}

/// The D-Bus object path of a program: its id with `/` for `.` and `_` for `-` (ADR 0112).
fn object_path(id: &str) -> String {
    let body: String = id
        .chars()
        .map(|c| match c {
            '.' => '/',
            '-' => '_',
            other => other,
        })
        .collect();
    format!("/{body}")
}

/// The value of the listing of `kachel/audio`: a tuple of whether PipeWire answers, the devices and the streams, as
/// `listing_raw` gives them (ADR 0113). The volumes are floats, as their bits.
pub fn audio_value(listing: &crate::audio::Listing) -> Owned {
    let device_ty =
        Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Str, Ty::Bool, Ty::Float, Ty::Bool, Ty::Bool, Ty::Bool, Ty::Float]);
    let stream_ty = Ty::Tuple(vec![
        Ty::Int,
        Ty::Str,
        Ty::Str,
        Ty::Str,
        Ty::Str,
        Ty::Float,
        Ty::Bool,
        Ty::Bool,
        Ty::Bool,
        Ty::Int,
        Ty::Bool,
    ]);
    let devices: Vec<Vec<u64>> = listing
        .devices
        .iter()
        .map(|d| {
            rt::build::tuple(
                rt::type_info(&device_ty),
                vec![
                    vec![u64::from(d.id)],
                    vec![rt::str_new(&d.name)],
                    vec![rt::str_new(&d.title)],
                    vec![u64::from(d.input)],
                    vec![d.volume.to_bits()],
                    vec![u64::from(d.muted)],
                    vec![u64::from(d.default)],
                    vec![u64::from(d.balance.is_some())],
                    vec![d.balance.unwrap_or(0.0).to_bits()],
                ],
            )
        })
        .collect();
    let streams: Vec<Vec<u64>> = listing
        .streams
        .iter()
        .map(|s| {
            rt::build::tuple(
                rt::type_info(&stream_ty),
                vec![
                    vec![u64::from(s.id)],
                    vec![rt::str_new(&s.app)],
                    vec![rt::str_new(&s.title)],
                    vec![rt::str_new(&s.binary)],
                    vec![rt::str_new(&s.icon)],
                    vec![s.volume.to_bits()],
                    vec![u64::from(s.muted)],
                    vec![u64::from(s.recording)],
                    vec![u64::from(s.listens)],
                    vec![(s.device.map_or(-1, i64::from)) as u64],
                    vec![u64::from(s.follows)],
                ],
            )
        })
        .collect();
    let devices_ty = Ty::Array(Box::new(device_ty.clone()));
    let streams_ty = Ty::Array(Box::new(stream_ty.clone()));
    let whole = Ty::Tuple(vec![Ty::Bool, devices_ty.clone(), streams_ty.clone()]);
    let info = rt::type_info(&whole);
    let devices = rt::build::array(rt::type_info(&devices_ty), devices);
    let streams = rt::build::array(rt::type_info(&streams_ty), streams);
    Owned::new(rt::build::tuple(info, vec![vec![u64::from(listing.connected)], devices, streams]), info)
}

/// The value of the cards of `kachel/audio` (ADR 0113, #330), as `cards_raw` gives them: the cards by title then id, with their
/// profiles (id, name, title, available), and per device its card (-1 for none) and its ports (index, name, title, plug (0
/// plugged, 1 unplugged, 2 unknown), chosen).
pub fn cards_value(listing: &crate::audio::Listing) -> Owned {
    let profile_ty = Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Str, Ty::Bool]);
    let card_ty = Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Str, Ty::Int, Ty::Array(Box::new(profile_ty.clone()))]);
    let port_ty = Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Str, Ty::Int, Ty::Bool]);
    let route_ty = Ty::Tuple(vec![Ty::Int, Ty::Int, Ty::Array(Box::new(port_ty.clone()))]);
    let cards: Vec<Vec<u64>> = listing
        .cards
        .iter()
        .map(|c| {
            let profiles: Vec<Vec<u64>> = c
                .profiles
                .iter()
                .map(|p| {
                    rt::build::tuple(
                        rt::type_info(&profile_ty),
                        vec![
                            vec![u64::from(p.index)],
                            vec![rt::str_new(&p.name)],
                            vec![rt::str_new(&p.title)],
                            vec![u64::from(p.available)],
                        ],
                    )
                })
                .collect();
            let profiles_ty = Ty::Array(Box::new(profile_ty.clone()));
            rt::build::tuple(
                rt::type_info(&card_ty),
                vec![
                    vec![u64::from(c.id)],
                    vec![rt::str_new(&c.name)],
                    vec![rt::str_new(&c.title)],
                    vec![(c.profile.map_or(-1, i64::from)) as u64],
                    rt::build::array(rt::type_info(&profiles_ty), profiles),
                ],
            )
        })
        .collect();
    let routes: Vec<Vec<u64>> = listing
        .devices
        .iter()
        .map(|d| {
            let ports: Vec<Vec<u64>> = d
                .ports
                .iter()
                .map(|p| {
                    let plug = match p.plug {
                        Plug::Plugged => 0,
                        Plug::Unplugged => 1,
                        Plug::Unknown => 2,
                    };
                    rt::build::tuple(
                        rt::type_info(&port_ty),
                        vec![
                            vec![u64::from(p.index)],
                            vec![rt::str_new(&p.name)],
                            vec![rt::str_new(&p.title)],
                            vec![plug],
                            vec![u64::from(p.chosen)],
                        ],
                    )
                })
                .collect();
            let ports_ty = Ty::Array(Box::new(port_ty.clone()));
            rt::build::tuple(
                rt::type_info(&route_ty),
                vec![
                    vec![u64::from(d.id)],
                    vec![(d.card.map_or(-1, i64::from)) as u64],
                    rt::build::array(rt::type_info(&ports_ty), ports),
                ],
            )
        })
        .collect();
    let cards_ty = Ty::Array(Box::new(card_ty.clone()));
    let routes_ty = Ty::Array(Box::new(route_ty.clone()));
    let whole = Ty::Tuple(vec![cards_ty.clone(), routes_ty.clone()]);
    let info = rt::type_info(&whole);
    let cards = rt::build::array(rt::type_info(&cards_ty), cards);
    let routes = rt::build::array(rt::type_info(&routes_ty), routes);
    Owned::new(rt::build::tuple(info, vec![cards, routes]), info)
}

/// Writes the cells that show the listing, and the cards to their cells when the cards changed, with the listing as it is now
/// (after an action, so that a reading later in the same handler gives the new value).
fn write_audio_now<H: ServiceHost>(h: &mut H) {
    let (latest, cells, card_cells, cards_changed) = {
        let mut sched = h.state().sched.borrow_mut();
        let latest = sched.audio.latest();
        let changed = sched.audio.cards_changed(&latest);
        (latest, sched.audio.cells().to_vec(), sched.audio.card_cells().to_vec(), changed)
    };
    for cell in cells {
        h.state().signals.clone().write(cell, audio_value(&latest));
    }
    if cards_changed {
        for cell in card_cells {
            h.state().signals.clone().write(cell, cards_value(&latest));
        }
    }
}

/// The operations of `kachel/audio` (ADR 0113, #287). `Listing` is a source: the cell of the listing is written when a
/// listing changes, and its first value is the listing as it is now (empty and not connected until PipeWire answers).
pub fn audio_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: AudioOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        AudioOp::Listing => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let latest = {
                        let mut sched = h.state().sched.borrow_mut();
                        sched.audio.ensure_started();
                        sched.audio.latest()
                    };
                    let cell = h.state().signals.clone().cell(audio_value(&latest));
                    h.state().sched.borrow_mut().audio.subscribe(cell);
                    record_source(h, caller, args, span, "source audio.listing()".to_string(), cell);
                    cell
                }
            };
            read_source(h, cell)
        }
        AudioOp::Set => {
            // The actions of the package, as `apps.start`: the name of the public action decides the check (E0510).
            let (name, setting) = match args[0].words()[0] as i64 {
                0 => ("audio.set_volume", Setting::Volume),
                1 => ("audio.set_muted", Setting::Mute),
                _ => ("audio.set_default", Setting::Default),
            };
            if let Some(panic) = action_in_computation(caller, name, span) {
                return Err(panic);
            }
            let id = args[1].words()[0] as i64;
            let value = f64::from_bits(args[2].words()[0]);
            let result = {
                let mut sched = h.state().sched.borrow_mut();
                sched.audio.ensure_started();
                sched.audio.set(setting, id, value)
            };
            if result.is_ok() {
                // A reading later in this handler gives the new value, so the cells are written now, as the thread's
                // listings write them (no borrow of the scheduler is held while they are written).
                write_audio_now(h);
            }
            Ok(words::owned_str(&result.err().unwrap_or_default()))
        }
        AudioOp::Cards => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let latest = {
                        let mut sched = h.state().sched.borrow_mut();
                        sched.audio.ensure_started();
                        sched.audio.latest()
                    };
                    let cell = h.state().signals.clone().cell(cards_value(&latest));
                    {
                        let mut sched = h.state().sched.borrow_mut();
                        sched.audio.cards_changed(&latest);
                        sched.audio.subscribe_cards(cell);
                    }
                    record_source(h, caller, args, span, "source audio.cards()".to_string(), cell);
                    cell
                }
            };
            read_source(h, cell)
        }
        AudioOp::Route => {
            // The setters of a card, a device and a stream: `what` 0 a profile (`id` the card, `other` the profile), 1 a port
            // (`id` the device, `other` the port), 2 a balance (`id` the device, `value`), 3 the device of a stream (`id` the
            // stream, `other` the device, -1 for the default).
            let what = args[0].words()[0] as i64;
            let id = args[1].words()[0] as i64;
            let other = args[2].words()[0] as i64;
            let value = f64::from_bits(args[3].words()[0]);
            let (name, route) = match what {
                0 => ("audio.set_profile", Route::Profile { card: id, profile: other }),
                1 => ("audio.set_port", Route::Port { device: id, port: other }),
                2 => ("audio.set_balance", Route::Balance { device: id, balance: value }),
                _ => (
                    "audio.set_stream_device",
                    Route::StreamDevice { stream: id, device: (other >= 0).then_some(other) },
                ),
            };
            if let Some(panic) = action_in_computation(caller, name, span) {
                return Err(panic);
            }
            let result = {
                let mut sched = h.state().sched.borrow_mut();
                sched.audio.ensure_started();
                sched.audio.route(route)
            };
            if result.is_ok() {
                write_audio_now(h);
            }
            Ok(words::owned_str(&result.err().unwrap_or_default()))
        }
        AudioOp::Spectrum => {
            // A reader per call site and arguments (`bands`, `rate`): its cell is written with each frame (ADR 0113, #355).
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let bands = args[0].words()[0] as i64 as usize;
                    let rate = args[1].words()[0] as i64 as u32;
                    let cell = h.state().signals.clone().cell(spectrum_value(&vec![0.0; bands]));
                    let first = {
                        let mut sched = h.state().sched.borrow_mut();
                        sched.audio.ensure_started();
                        sched.audio.spectrum_open(cell, bands, rate)
                    };
                    h.state().signals.clone().write(cell, spectrum_value(&first));
                    let name = format!("source audio.spectrum({bands}, {rate})");
                    record_source(h, caller, args, span, name, cell);
                    cell
                }
            };
            read_source(h, cell)
        }
    }
}

/// The value of a spectrum: a list of the levels of its bands, as floats (ADR 0113, #355).
pub fn spectrum_value(values: &[f64]) -> Owned {
    let items: Vec<Vec<u64>> = values.iter().map(|v| vec![v.to_bits()]).collect();
    let info = rt::type_info(&Ty::Array(Box::new(Ty::Float)));
    Owned::new(rt::build::array(info, items), info)
}

/// The value of the listing of `kachel/brightness`: an array of (name, value, maximum level, output), as `listing_raw` gives
/// them (ADR 0114). The values are floats, as their bits; an output that is not known is the empty text.
pub fn brightness_value(displays: &[crate::brightness::Display]) -> Owned {
    let display_ty = Ty::Tuple(vec![Ty::Str, Ty::Float, Ty::Int, Ty::Str]);
    let items: Vec<Vec<u64>> = displays
        .iter()
        .map(|d| {
            rt::build::tuple(
                rt::type_info(&display_ty),
                vec![
                    vec![rt::str_new(&d.name)],
                    vec![d.value().to_bits()],
                    vec![d.max as u64],
                    vec![rt::str_new(d.output.as_deref().unwrap_or(""))],
                ],
            )
        })
        .collect();
    let list_ty = Ty::Array(Box::new(display_ty));
    let info = rt::type_info(&list_ty);
    Owned::new(rt::build::array(info, items), info)
}

/// The value of the Caps Lock source (`caps_lock_raw`): -1 for none, 0 off, 1 on (ADR 0121, #354).
pub fn caps_lock_value(light: Option<bool>) -> Owned {
    words::owned_int(match light {
        None => -1,
        Some(false) => 0,
        Some(true) => 1,
    })
}

/// The operations of `kachel/keyboard` (ADR 0121, #354). `CapsLock` is a source: the cell of the light is written when it
/// changes, and it is polled only while the cell exists (`kachel-ir/src/keyboard`).
pub fn keyboard_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: KeyboardOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        KeyboardOp::CapsLock => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let light = h.state().sched.borrow_mut().keyboard.start_following();
                    let cell = h.state().signals.clone().cell(caps_lock_value(light));
                    h.state().sched.borrow_mut().keyboard.follow(cell);
                    record_source(h, caller, args, span, "source keyboard.caps_lock()".to_string(), cell);
                    cell
                }
            };
            read_source(h, cell)
        }
    }
}

/// The operations of `kachel/brightness` (ADR 0114, #291). `Listing` is a source: the cell of the displays is written when
/// the listing changes, and its first value is the listing as it is now. `Begin` checks the action context (E0510) and asks
/// for a level; `Done` ends one answered set.
pub fn brightness_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: BrightnessOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        BrightnessOp::Listing => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let listing = {
                        let mut sched = h.state().sched.borrow_mut();
                        sched.brightness_start();
                        sched.brightness.listing()
                    };
                    let cell = h.state().signals.clone().cell(brightness_value(&listing));
                    h.state().sched.borrow_mut().brightness.subscribe(cell);
                    record_source(h, caller, args, span, "source brightness.listing()".to_string(), cell);
                    cell
                }
            };
            read_source(h, cell)
        }
        BrightnessOp::Begin => {
            if let Some(panic) = action_in_computation(caller, "brightness.set", span) {
                return Err(panic);
            }
            let name = text(&args[0]).to_string();
            let value = f64::from_bits(args[1].words()[0]);
            let (outcome, changed) = {
                let mut sched = h.state().sched.borrow_mut();
                sched.brightness_start();
                let outcome = sched.brightness.begin(&name, value);
                let changed = sched.brightness.refresh().map(|listing| (listing, sched.brightness.cells().to_vec()));
                (outcome, changed)
            };
            write_brightness(h, changed);
            let (tag, kind, message, level) = match outcome {
                Begin::Refused(refusal, message) => (0, refusal.code(), message, 0),
                Begin::Ask(level) => (1, 0, String::new(), level),
                Begin::Done => (2, 0, String::new(), 0),
                Begin::Monitor(level) => (3, 0, String::new(), level),
            };
            let info = rt::type_info(&Ty::Tuple(vec![Ty::Int, Ty::Int, Ty::Str, Ty::Int]));
            Ok(Owned::new(vec![tag as u64, kind as u64, rt::str_new(&message), level as u64], info))
        }
        BrightnessOp::Done => {
            let name = text(&args[0]).to_string();
            let changed = {
                let mut sched = h.state().sched.borrow_mut();
                sched.brightness.done(&name);
                sched.brightness.refresh().map(|listing| (listing, sched.brightness.cells().to_vec()))
            };
            write_brightness(h, changed);
            Ok(words::owned_unit())
        }
        BrightnessOp::Monitor => {
            if let Some(panic) = action_in_computation(caller, "brightness.set", span) {
                return Err(panic);
            }
            let mut args = args;
            let callback = args.remove(2);
            let name = text(&args[0]).to_string();
            let level = args[1].words()[0] as i64;
            let (answered, changed) = {
                let mut sched = h.state().sched.borrow_mut();
                sched.brightness_start();
                let answered =
                    sched.brightness.ask_monitor(&name, level, crate::brightness::monitors::Caller { callback, span });
                sched.schedule_monitor_ticks();
                let changed = sched.brightness.refresh().map(|listing| (listing, sched.brightness.cells().to_vec()));
                (answered, changed)
            };
            write_brightness(h, changed);
            if !answered.is_empty() {
                h.state().sched.borrow_mut().schedule(0, Action::MonitorAnswers(answered));
            }
            Ok(words::owned_unit())
        }
        BrightnessOp::External => {
            let code = {
                let mut sched = h.state().sched.borrow_mut();
                sched.brightness_start();
                sched.brightness.external().code()
            };
            Ok(words::owned_int(code))
        }
    }
}

/// Writes the listing of `kachel/brightness` to its cells, when it changed (`changed` is the listing and the cells).
fn write_brightness<H: ServiceHost>(h: &mut H, changed: Option<(Vec<crate::brightness::Display>, Vec<NodeId>)>) {
    if let Some((listing, cells)) = changed {
        for cell in cells {
            h.state().signals.clone().write(cell, brightness_value(&listing));
        }
    }
}

/// The value of the history of `kachel/clipboard` (ADR 0115, #292): an array of tuples (id, kind, size, text, width, height,
/// whether a preview is there, and the preview, empty when there is none), as `entries_raw` gives them.
pub fn clipboard_value(items: &[&crate::clipboard::Item]) -> Owned {
    let entry_ty = Ty::Tuple(vec![Ty::Int, Ty::Int, Ty::Int, Ty::Str, Ty::Int, Ty::Int, Ty::Bool, Ty::Bytes]);
    let entries: Vec<Vec<u64>> = items
        .iter()
        .map(|item| {
            let (width, height) = item.pixels();
            let kind = match item.content.kind() {
                crate::clipboard::Kind::Text => 0u64,
                crate::clipboard::Kind::Picture => 1,
            };
            let (has, preview) = match &item.preview {
                Some(preview) => (1u64, rt::bytes_new(&preview.value)),
                None => (0, rt::bytes_new(&[])),
            };
            rt::build::tuple(
                rt::type_info(&entry_ty),
                vec![
                    vec![item.id],
                    vec![kind],
                    vec![item.content.size() as u64],
                    vec![rt::str_new(&item.text())],
                    vec![u64::from(width)],
                    vec![u64::from(height)],
                    vec![has],
                    vec![preview],
                ],
            )
        })
        .collect();
    let list_ty = Ty::Array(Box::new(entry_ty));
    let info = rt::type_info(&list_ty);
    Owned::new(rt::build::array(info, entries), info)
}

/// Writes the history to the cells that show it (`kachel/clipboard`), each with the listing as it is now.
pub fn write_clipboard<H: ServiceHost>(h: &mut H) {
    let cells = h.state().sched.borrow().clipboard.cells().to_vec();
    for cell in cells {
        let value = {
            let sched = h.state().sched.borrow();
            clipboard_value(&sched.clipboard.entries())
        };
        h.state().signals.clone().write(cell, value);
    }
}

/// The cell value of a measurement of `kachel/system` (ADR 0121): for the processor `(bool, float, [float])`, the flag that a value
/// is there, the load, and the load of each core; for the memory `(bool, int, int, int, int, int)`, the flag, then total, used,
/// available, swap total and swap used in bytes. Without a value the flag is false and the rest is zero.
pub fn system_value(value: &SystemValue) -> Owned {
    let float_ty = Ty::Float;
    match value {
        SystemValue::Cpu(cpu) => {
            let (present, load, cores) = match cpu {
                Some(cpu) => (true, cpu.load, cpu.cores.clone()),
                None => (false, 0.0, Vec::new()),
            };
            let array_info = rt::type_info(&Ty::Array(Box::new(float_ty)));
            let items: Vec<Vec<u64>> = cores.iter().map(|c| vec![c.to_bits()]).collect();
            let ty = Ty::Tuple(vec![Ty::Bool, Ty::Float, Ty::Array(Box::new(Ty::Float))]);
            let words = rt::build::tuple(
                rt::type_info(&ty),
                vec![vec![present as u64], vec![load.to_bits()], rt::build::array(array_info, items)],
            );
            Owned::new(words, rt::type_info(&ty))
        }
        SystemValue::Processes(list) => {
            let item_ty = Ty::Tuple(vec![Ty::Int, Ty::Int, Ty::Str, Ty::Str, Ty::Str, Ty::Float, Ty::Int]);
            let items: Vec<Vec<u64>> = list
                .iter()
                .map(|p| {
                    rt::build::tuple(
                        rt::type_info(&item_ty),
                        vec![
                            vec![p.pid as u64],
                            vec![p.start as u64],
                            vec![rt::str_new(&p.name)],
                            vec![rt::str_new(&p.command)],
                            vec![rt::str_new(&p.user)],
                            vec![p.cpu.to_bits()],
                            vec![p.memory as u64],
                        ],
                    )
                })
                .collect();
            let list_ty = Ty::Array(Box::new(item_ty));
            let info = rt::type_info(&list_ty);
            Owned::new(rt::build::array(info, items), info)
        }
        SystemValue::Memory(memory) => {
            let (present, fields) = match memory {
                Some(m) => (true, [m.total, m.used, m.available, m.swap_total, m.swap_used]),
                None => (false, [0; 5]),
            };
            let ty = Ty::Tuple(vec![Ty::Bool, Ty::Int, Ty::Int, Ty::Int, Ty::Int, Ty::Int]);
            let mut fields_words = vec![vec![present as u64]];
            fields_words.extend(fields.iter().map(|f| vec![*f as u64]));
            Owned::new(rt::build::tuple(rt::type_info(&ty), fields_words), rt::type_info(&ty))
        }
        SystemValue::Graphics(cards) => {
            // (name, driver, load is there, load, total is there, total, used is there, used)
            let ty = Ty::Tuple(vec![Ty::Str, Ty::Str, Ty::Bool, Ty::Float, Ty::Bool, Ty::Int, Ty::Bool, Ty::Int]);
            let items: Vec<Vec<u64>> = cards
                .iter()
                .map(|g| {
                    rt::build::tuple(
                        rt::type_info(&ty),
                        vec![
                            vec![rt::str_new(&g.name)],
                            vec![rt::str_new(&g.driver)],
                            vec![g.load.is_some() as u64],
                            vec![g.load.unwrap_or(0.0).to_bits()],
                            vec![g.memory_total.is_some() as u64],
                            vec![g.memory_total.unwrap_or(0) as u64],
                            vec![g.memory_used.is_some() as u64],
                            vec![g.memory_used.unwrap_or(0) as u64],
                        ],
                    )
                })
                .collect();
            list_value(&ty, items)
        }
        SystemValue::Temperatures(sensors) => {
            // (name, part, celsius, high is there, high, critical is there, critical)
            let ty = Ty::Tuple(vec![Ty::Str, Ty::Str, Ty::Float, Ty::Bool, Ty::Float, Ty::Bool, Ty::Float]);
            let items: Vec<Vec<u64>> = sensors
                .iter()
                .map(|t| {
                    rt::build::tuple(
                        rt::type_info(&ty),
                        vec![
                            vec![rt::str_new(&t.name)],
                            vec![rt::str_new(&t.part)],
                            vec![t.celsius.to_bits()],
                            vec![t.high.is_some() as u64],
                            vec![t.high.unwrap_or(0.0).to_bits()],
                            vec![t.critical.is_some() as u64],
                            vec![t.critical.unwrap_or(0.0).to_bits()],
                        ],
                    )
                })
                .collect();
            list_value(&ty, items)
        }
        SystemValue::Fans(fans) => {
            let ty = Ty::Tuple(vec![Ty::Str, Ty::Str, Ty::Int]);
            let items: Vec<Vec<u64>> = fans
                .iter()
                .map(|f| {
                    rt::build::tuple(
                        rt::type_info(&ty),
                        vec![vec![rt::str_new(&f.name)], vec![rt::str_new(&f.part)], vec![f.rpm as u64]],
                    )
                })
                .collect();
            list_value(&ty, items)
        }
        SystemValue::Traffic(rates) => {
            let ty = Ty::Tuple(vec![Ty::Str, Ty::Float, Ty::Float]);
            let items: Vec<Vec<u64>> = rates
                .iter()
                .map(|r| {
                    rt::build::tuple(
                        rt::type_info(&ty),
                        vec![vec![rt::str_new(&r.adapter)], vec![r.received.to_bits()], vec![r.sent.to_bits()]],
                    )
                })
                .collect();
            list_value(&ty, items)
        }
        SystemValue::Disks(disks) => {
            let ty = Ty::Tuple(vec![Ty::Str, Ty::Str, Ty::Str, Ty::Int, Ty::Int, Ty::Int]);
            let items: Vec<Vec<u64>> = disks
                .iter()
                .map(|d| {
                    rt::build::tuple(
                        rt::type_info(&ty),
                        vec![
                            vec![rt::str_new(&d.path)],
                            vec![rt::str_new(&d.device)],
                            vec![rt::str_new(&d.kind)],
                            vec![d.total as u64],
                            vec![d.used as u64],
                            vec![d.available as u64],
                        ],
                    )
                })
                .collect();
            list_value(&ty, items)
        }
    }
}

/// An array of the tuples `items` (each built for the type `item_ty`).
fn list_value(item_ty: &Ty, items: Vec<Vec<u64>>) -> Owned {
    let info = rt::type_info(&Ty::Array(Box::new(item_ty.clone())));
    Owned::new(rt::build::array(info, items), info)
}

/// The operations of `kachel/system` (ADR 0121, #344). `Cpu` and `Memory` are sources: a reader opens one cell for its call
/// site and interval, and the measurement of the interval is shared by every reader with it. A new measurement starts its
/// fake timer at once; the real thread answers on its own.
pub fn system_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: SystemOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    let kind = match op {
        SystemOp::Cpu => Kind::Cpu,
        SystemOp::Memory => Kind::Memory,
        SystemOp::Processes => Kind::Processes,
        SystemOp::Stop => return signal_op(h, caller, false, args, span),
        SystemOp::Force => return signal_op(h, caller, true, args, span),
        SystemOp::Graphics => Kind::Graphics,
        SystemOp::Temperatures => Kind::Temperatures,
        SystemOp::Fans => Kind::Fans,
        SystemOp::Traffic => Kind::Traffic,
        SystemOp::Disks => Kind::Disks,
    };
    let key = Key::new(kind, args[0].words()[0] as i64);
    let cell = match open_source(h, caller, &args, span) {
        Some(cell) => cell,
        None => {
            let shown = h.state().sched.borrow().system.shown(key);
            let cell = h.state().signals.clone().cell(system_value(&shown));
            // A new fake measurement takes its first sample now, so the reader has a value at once; the ticks go on at the interval.
            let first = {
                let mut sched = h.state().sched.borrow_mut();
                if sched.system.subscribe(key, cell) && sched.system.fake().is_some() {
                    sched.system.fake_tick(key).and_then(|tick| {
                        sched.schedule(tick.delay, Action::SystemTick { key });
                        tick.changed.map(|(_, value)| value)
                    })
                } else {
                    None
                }
            };
            if let Some(value) = first {
                h.state().signals.clone().write(cell, system_value(&value));
            }
            let name = format!("source system.{}({})", kind_name(kind), show_of(&args[0]));
            record_source(h, caller, args, span, name, cell);
            cell
        }
    };
    read_source(h, cell)
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Cpu => "cpu",
        Kind::Memory => "memory",
        Kind::Processes => "processes",
        Kind::Graphics => "graphics",
        Kind::Temperatures => "temperatures",
        Kind::Fans => "fans",
        Kind::Traffic => "traffic",
        Kind::Disks => "disks",
    }
}

/// The actions `stop` and `force` of `kachel/system` (ADR 0121, #346): a signal to the process with the number and start. The
/// answer is the code (0 sent, 1 gone, 2 not allowed, 3 refused) and the text of a refusal. Not in a binding (E0510).
fn signal_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    force: bool,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    let name = if force { "processes.force" } else { "processes.stop" };
    if let Some(panic) = action_in_computation(caller, name, span) {
        return Err(panic);
    }
    let pid = args[0].words()[0] as i64;
    let start = args[1].words()[0] as i64;
    let answer = h.state().sched.borrow_mut().system.signal(pid, start, force);
    let info = rt::type_info(&Ty::Tuple(vec![Ty::Int, Ty::Str]));
    Ok(Owned::new(vec![answer.code() as u64, rt::str_new(&answer.text())], info))
}

/// The operations of `kachel/idle` (ADR 0118, #311). `LongerThan` is a source: its cell is opened once for each owner, call
/// site and time, and a new time opens a source of its own. Its name is `source idle.longer_than(TIME)`.
pub fn idle_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: IdleOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        IdleOp::LongerThan => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let ms = crate::idle::watch_ms(args[0].words()[0] as i64);
                    let value = h.state().sched.borrow().idle.value_of(ms);
                    let cell = h.state().signals.clone().cell(words::owned_bool(value));
                    h.state().sched.borrow_mut().idle_open(ms, cell);
                    let name = format!("source idle.longer_than({})", show_of(&args[0]));
                    record_source(h, caller, args, span, name, cell);
                    cell
                }
            };
            read_source(h, cell)
        }
    }
}

/// The value of the temperature of `kachel/nightlight`: (on, Kelvin), the Kelvin 0 while it is off (ADR 0121).
pub fn nightlight_temperature_value(wanted: Option<i64>) -> Owned {
    let info = rt::type_info(&Ty::Tuple(vec![Ty::Bool, Ty::Int]));
    Owned::new(vec![wanted.is_some() as u64, wanted.unwrap_or(0) as u64], info)
}

/// The value of the problem of `kachel/nightlight`: (kind, text), the kind -1 when there is none (0 Missing, 1 Taken).
pub fn nightlight_problem_value(problem: Option<&crate::nightlight::Problem>) -> Owned {
    let info = rt::type_info(&Ty::Tuple(vec![Ty::Int, Ty::Str]));
    let (tag, text) = match problem {
        None => (-1, String::new()),
        Some(p) => {
            let tag = match p.kind {
                crate::nightlight::Kind::Missing => 0,
                crate::nightlight::Kind::Taken => 1,
            };
            (tag, p.text.clone())
        }
    };
    Owned::new(vec![tag as u64, rt::str_new(&text)], info)
}

/// The value that a change of `kachel/nightlight` writes to its cell (ADR 0121).
pub fn nightlight_change_value(change: &crate::nightlight::Change) -> Owned {
    match change {
        crate::nightlight::Change::Temperature(wanted) => nightlight_temperature_value(*wanted),
        crate::nightlight::Change::Problem(problem) => nightlight_problem_value(problem.as_ref()),
    }
}

/// Writes the changed values of `kachel/nightlight` to their cells (ADR 0121).
pub fn write_nightlight<H: ServiceHost>(h: &mut H, changes: Vec<(NodeId, crate::nightlight::Change)>) {
    for (cell, change) in changes {
        h.state().signals.clone().write(cell, nightlight_change_value(&change));
    }
}

/// The operations of `kachel/nightlight` (ADR 0121, #347). `Temperature` and `Problem` are sources: each cell is written when its
/// value changes. `Set` and `Off` check the action context (E0510), then change the wanted temperature and the display.
pub fn nightlight_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: NightlightOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        NightlightOp::Temperature | NightlightOp::Problem => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let (cell, name) = {
                        let mut sched = h.state().sched.borrow_mut();
                        let (value, name) = if op == NightlightOp::Temperature {
                            (
                                nightlight_temperature_value(sched.nightlight.temperature()),
                                "source nightlight.temperature()",
                            )
                        } else {
                            let problem = sched.nightlight.problem();
                            (nightlight_problem_value(problem.as_ref()), "source nightlight.problem()")
                        };
                        let cell = h.state().signals.clone().cell(value);
                        if op == NightlightOp::Temperature {
                            sched.nightlight.subscribe_temperature(cell);
                        } else {
                            sched.nightlight.subscribe_problem(cell);
                        }
                        (cell, name)
                    };
                    record_source(h, caller, args, span, name.to_string(), cell);
                    cell
                }
            };
            read_source(h, cell)
        }
        NightlightOp::Set | NightlightOp::Off => {
            let name = if op == NightlightOp::Set { "nightlight.set" } else { "nightlight.off" };
            if let Some(panic) = action_in_computation(caller, name, span) {
                return Err(panic);
            }
            let changes = {
                let mut sched = h.state().sched.borrow_mut();
                if op == NightlightOp::Set {
                    let kelvin = args[0].words()[0] as i64;
                    let over_ms = (args[1].words()[0] as i64).max(0) as u64;
                    sched.nightlight.set(kelvin, over_ms);
                } else {
                    sched.nightlight.off();
                }
                sched.nightlight.changes()
            };
            write_nightlight(h, changes);
            Ok(words::owned_unit())
        }
    }
}

/// The operations of `kachel/clipboard` (ADR 0115, #292). `Entries` is a source: the cell of the history is written when it
/// changes, and its first value is the history as it is now. The actions check the action context (E0510) and then change
/// the history only; a change is written to the cells at once, so a reading later in the handler sees it.
pub fn clipboard_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: ClipboardOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    if op == ClipboardOp::Entries {
        let cell = match open_source(h, caller, &args, span) {
            Some(cell) => cell,
            None => {
                let value = {
                    let sched = h.state().sched.borrow();
                    clipboard_value(&sched.clipboard.entries())
                };
                let cell = h.state().signals.clone().cell(value);
                h.state().sched.borrow_mut().clipboard.subscribe(cell);
                record_source(h, caller, args, span, "source clipboard.entries()".to_string(), cell);
                cell
            }
        };
        return read_source(h, cell);
    }
    let name = match op {
        ClipboardOp::Put => "clipboard.put",
        ClipboardOp::Remove => "clipboard.remove",
        ClipboardOp::Clear => "clipboard.clear",
        _ => "clipboard.set_limits",
    };
    if let Some(panic) = action_in_computation(caller, name, span) {
        return Err(panic);
    }
    let number = |i: usize| args[i].words()[0] as i64;
    let changed = {
        let mut sched = h.state().sched.borrow_mut();
        match op {
            ClipboardOp::Put => sched.clipboard.put(number(0) as u64),
            ClipboardOp::Remove => sched.clipboard.remove(number(0) as u64),
            ClipboardOp::Clear => sched.clipboard.clear(),
            _ => {
                let limits = crate::clipboard::Limits::from_ints(number(0), number(1), number(2));
                sched.clipboard.set_limits(limits)
            }
        }
    };
    if changed {
        write_clipboard(h);
    }
    Ok(words::owned_unit())
}

/// The operations of `kachel/lock` (ADR 0117, #307). All are actions: an error inside a binding (E0510). `Claim`, `Check` and
/// `Linger` are E0518 outside `kachel lock`. A check is answered by its event, after the delay of the fake; while one runs, the
/// callback gets `(false, "a check is running")` as a handler, later in the same turn.
pub fn lock_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: LockOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        LockOp::StartArgv => {
            if let Some(panic) = action_in_computation(caller, "lock.start", span) {
                return Err(panic);
            }
            let program = text(&args[0]).to_string();
            // The compositor starts the lock in another directory, so a relative root (`kachel run bar`) becomes absolute here.
            let mut places = caller_places(h, caller);
            places.root = std::path::absolute(&places.root).unwrap_or(places.root);
            let exists = |path: &std::path::Path| path.exists();
            let argv =
                crate::lock::start_argv(&program, &places, std::env::current_exe().ok(), &exists, icons::headless());
            let strs_ty = Ty::Array(Box::new(Ty::Str));
            let items: Vec<Vec<u64>> = argv.iter().map(|s| vec![rt::str_new(s)]).collect();
            let info = rt::type_info(&strs_ty);
            Ok(Owned::new(rt::build::array(info, items), info))
        }
        LockOp::Linger => {
            if let Some(panic) = action_in_computation(caller, "lock.linger", span) {
                return Err(panic);
            }
            if !h.state().sched.borrow().lock.is_lock() {
                let message = "lock.linger: this program does not run as a lock (use `kachel lock`)";
                return Err(fail(caller, "E0518", message, span));
            }
            let ms = args[0].words()[0] as i64;
            h.state().sched.borrow_mut().lock.set_linger(ms);
            Ok(words::owned_unit())
        }
        LockOp::Claim | LockOp::Check => {
            let name = if op == LockOp::Claim { "lock.screen" } else { "lock.check" };
            if let Some(panic) = action_in_computation(caller, name, span) {
                return Err(panic);
            }
            if !h.state().sched.borrow().lock.is_lock() {
                let message = format!("{name}: this program does not run as a lock (use `kachel lock`)");
                return Err(fail(caller, "E0518", &message, span));
            }
            if op == LockOp::Claim {
                let first = h.state().sched.borrow_mut().lock.claim();
                if !first {
                    crate::logged_eprintln!(
                        "warning[W0029]: lock.screen: the lock has a screen already; the second one is not shown"
                    );
                }
                return Ok(words::owned_bool(first));
            }
            let callback = args.pop().expect("two arguments");
            let password = text(&args[0]).to_string();
            let started = h.state().sched.borrow_mut().lock.start(password);
            let mut sched = h.state().sched.borrow_mut();
            match started {
                Started::Event(delay) => {
                    sched.schedule(delay, Action::LockAnswer { callback, span });
                }
                Started::Waits => sched.lock.keep(callback, span),
                Started::Busy => {
                    let args = vec![words::owned_bool(false), words::owned_str("a check is running")];
                    sched.schedule(0, Action::Reply { callback, args, span, lent: None });
                }
            }
            Ok(words::owned_unit())
        }
        LockOp::Open => {
            if let Some(panic) = action_in_computation(caller, "lock.screen", span) {
                return Err(panic);
            }
            let root = args.pop().expect("two arguments");
            let output = text(&args[0]).to_string();
            h.state().sched.borrow_mut().open_surface(&output, Anchor::Lock, 0.0, root);
            Ok(words::owned_unit())
        }
    }
}

/// The operations of `kachel/apps` (ADR 0112, #285). `List` is a source: the cell of the list is written when a reading
/// ends, and its first value is the list as it is now (empty until the first reading). `Plan` reads the list as it is
/// now, and opens the source when none is open. `Report` writes its text to the program log.
pub fn apps_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: AppsOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        AppsOp::List => {
            let cell = match open_source(h, caller, &args, span) {
                Some(cell) => cell,
                None => {
                    let latest = {
                        let mut sched = h.state().sched.borrow_mut();
                        sched.apps.ensure_started();
                        sched.apps.latest()
                    };
                    let cell = h.state().signals.clone().cell(apps_value(&latest));
                    h.state().sched.borrow_mut().apps.subscribe(cell);
                    record_source(h, caller, args, span, "source apps.list()".to_string(), cell);
                    cell
                }
            };
            read_source(h, cell)
        }
        AppsOp::Plan => {
            // Checked here, so that a start that is refused is no quiet `Err` in a binding.
            if let Some(panic) = action_in_computation(caller, "apps.start", span) {
                return Err(panic);
            }
            let id = text(&args[0]).to_string();
            let action = text(&args[1]).to_string();
            let terminal = strings(&args[2]);
            let (latest, has_niri) = {
                let mut sched = h.state().sched.borrow_mut();
                sched.apps.ensure_started();
                (sched.apps.latest(), sched.niri_takes_actions())
            };
            let is_dir = |path: &str| std::path::Path::new(path).is_dir();
            let planned = crate::apps::plan_for(&latest, &id, &action, &terminal, &is_dir);
            Ok(match planned {
                // niri starts the program (ADR 0112), so without niri nothing would be started.
                Ok(crate::apps::Plan::Argv(_)) if !has_niri => {
                    plan_owned(0, "niri starts the programs, and there is no niri here: NIRI_SOCKET is not set", &[])
                }
                Ok(crate::apps::Plan::Argv(argv)) => plan_owned(1, "", &argv),
                Ok(crate::apps::Plan::DBus { action }) => plan_owned(2, &object_path(&id), &[id.clone(), action]),
                Err(error) => plan_owned(0, &error, &[]),
            })
        }
        AppsOp::Report => {
            // The error of a D-Bus start of `kachel/apps` (ADR 0112): a D-Bus warning, as the other D-Bus failures are.
            crate::logged_eprintln!("warning[W0021]: dbus: {}", text(&args[0]));
            Ok(words::owned_unit())
        }
    }
}

/// The operations of `std/proc` (SPEC 9.3, ADR 0026). `run_raw` and `lines_raw` are sources, identified like `time.now`;
/// `spawn_raw` is an action, which starts a process each time it is called.
pub fn proc_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: ProcOp,
    mut args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    match op {
        ProcOp::Spawn => {
            if let Some(panic) = action_in_computation(caller, "proc.spawn", span) {
                return Err(panic);
            }
            let callback = args.pop().expect("five arguments");
            let spec = process::spec(&spec_args(&args));
            h.state().sched.borrow_mut().open_proc(ProcKind::Spawn { callback, span }, spec);
            Ok(words::owned_unit())
        }
        ProcOp::Run => {
            let name = format!("source proc.run({})", show_nested_of(&args[0]));
            let owned_args = args.clone();
            let cell = match open_source(h, caller, &owned_args, span) {
                Some(cell) => cell,
                None => {
                    let pending = process::pending(caller.program);
                    let cell = h.state().signals.clone().cell(pending);
                    record_source(h, caller, owned_args, span, name, cell);
                    let spec = process::spec(&spec_args(&args));
                    h.state().sched.borrow_mut().open_proc(ProcKind::Run { cell }, spec);
                    cell
                }
            };
            read_source(h, cell)
        }
        ProcOp::Lines => {
            let keep = args[4].words()[0] as i64;
            let spec = process::spec(&spec_args(&args));
            if spec.argv.is_empty() {
                let message = "`proc.lines` needs a command, but its argv is empty";
                return Err(fail(caller, "E0512", message, span));
            }
            let owned_args = args.clone();
            let cell = match open_source(h, caller, &owned_args, span) {
                Some(cell) => cell,
                None => {
                    let info = rt::type_info(&Ty::Array(Box::new(Ty::Str)));
                    let owned = Owned::new(rt::build::array(info, Vec::new()), info);
                    let cell = h.state().signals.clone().cell(owned);
                    let name = format!("source proc.lines({})", show_nested_of(&args[0]));
                    record_source(h, caller, owned_args, span, name, cell);
                    let keep = usize::try_from(keep).unwrap_or(0);
                    let kind = ProcKind::Lines {
                        cell,
                        keep,
                        lines: std::collections::VecDeque::new(),
                        credits: process::Credits::new(process::LINE_CAPACITY),
                    };
                    h.state().sched.borrow_mut().open_proc(kind, spec);
                    cell
                }
            };
            read_source(h, cell)
        }
    }
}

/// The operations of `std/http` (ADR 0125, #342, #343). `send_raw` is an action: the request waits in the service, and its
/// callback runs as a handler when its answer comes (the fake's `after_ms`, or a thread of the pool), unless its owner has ended.
pub fn http_op<H: ServiceHost>(
    h: &mut H,
    caller: Caller<'_>,
    op: HttpOp,
    args: Vec<Owned>,
    span: Span,
) -> Result<Owned, Panic> {
    let HttpOp::Send = op;
    let request = crate::http::request_of(&args);
    // `get` is the `GET` of this action; the name of a refused call says which function it was.
    let name = if request.method == kachel_http::Method::Get { "http.get" } else { "http.send" };
    if let Some(panic) = action_in_computation(caller, name, span) {
        return Err(panic);
    }
    let callback = args[8].clone();
    let owner = h.state().owner;
    h.state().sched.borrow_mut().http_send(request, callback, span, owner);
    Ok(words::owned_unit())
}

/// The leading four arguments of a `*_raw` call on the runtime layout (`process::arg_types`), for `process::spec`.
fn spec_args(args: &[Owned]) -> Vec<Owned> {
    args.iter().take(process::arg_types().len()).cloned().collect()
}

/// Calls each `each_output` callback for the outputs it has not seen yet, as a handler, with the surfaces it opens in
/// the group of that output. The surfaces of an output that is gone are closed and the output is forgotten, so that it
/// is called again if it comes back. A callback that panics is reported and the others still run (ADR 0009, ADR 0030).
pub fn check_outputs<H: ServiceHost + ?Sized>(h: &mut H) {
    h.state().sched.borrow_mut().fit_surfaces();
    let watchers = h.state().sched.borrow().surfaces.watchers.len();
    for index in 0..watchers {
        let names: Vec<String> = {
            let state = h.state();
            let mut sched = state.sched.borrow_mut();
            sched.niri_start();
            sched.niri.output_names()
        };
        let gone: Vec<String> = {
            let sched = h.state().sched.borrow();
            sched.surfaces.watchers[index].known.iter().filter(|name| !names.contains(name)).cloned().collect()
        };
        for name in gone {
            let state = h.state();
            let mut sched = state.sched.borrow_mut();
            sched.surfaces.watchers[index].known.retain(|known| *known != name);
            sched.close_group(&name);
        }
        for name in names {
            let (callback, span, fresh) = {
                let sched = h.state().sched.borrow();
                let watcher = &sched.surfaces.watchers[index];
                (watcher.callback.clone(), watcher.span, !watcher.known.contains(&name))
            };
            if !fresh {
                continue;
            }
            let Some(record) = h.state().sched.borrow().niri.output_record(&name) else {
                continue;
            };
            // The name is known before the callback runs, so that a call that reenters the check does not call it again.
            h.state().sched.borrow_mut().surfaces.watchers[index].known.push(name.clone());
            let saved = h.state().sched.borrow_mut().surfaces.group.replace(name.clone());
            let result = h.call_closure(&callback, vec![record], span);
            h.state().sched.borrow_mut().surfaces.group = saved;
            if let Err(panic) = result {
                h.state().sched.borrow_mut().panics.push(panic);
            }
        }
    }
}

/// The value of a niri source now, from the service (ADR 0027).
pub fn niri_value(st: &SessionState, program: &Program, op: NiriOp) -> Owned {
    st.sched.borrow_mut().niri_value(program, op)
}

/// The name of a niri source in the scene (`source niri.NAME`).
fn niri_source_name(op: NiriOp) -> &'static str {
    match op {
        NiriOp::Outputs => "outputs",
        NiriOp::Monitors => "monitors",
        NiriOp::Workspaces => "workspaces",
        NiriOp::Windows => "windows",
        NiriOp::FocusedWindow => "focused_window",
        NiriOp::KeyboardLayouts => "keyboard_layouts",
        NiriOp::FocusWorkspace
        | NiriOp::FocusWindow
        | NiriOp::ChangeMonitor
        | NiriOp::Spawn
        | NiriOp::PowerOffMonitors
        | NiriOp::SwitchKeyboardLayout => {
            unreachable!("an action is not a source")
        }
    }
}

/// A string argument of a service operation (`shell.bar`). Sema has checked the type.
fn text(v: &Owned) -> &str {
    words::text_of(v).unwrap_or_else(|| unreachable!("sema checks that a string is passed, found {}", v.info().ty()))
}
