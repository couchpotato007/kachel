//! The render side of a shell (ADR 0078): the open surfaces and the backend they are presented on, their render trees, layout,
//! fonts, motion, pointer, focus and hit testing, and the places of popups and panels. It takes `ToRender` and gives
//! `ToProgram`, and holds nothing of the program: no value, no closure and no reference. A surface is drawn when the program
//! committed a change of its tree, or when it is stale or moves; otherwise it is not touched (SPEC 10.4). It lives on the thread
//! of the program or on its own (`link.rs`), and does not know which.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use kachel_ir::Anchor;
use kachel_render::{font_system, DrawList, FontSystem, Frame, Measure, RenderError};

use crate::backend::{
    BackendEvent, Button, Display, PanelDesc, PopupDesc, SurfaceBackend, SurfaceDesc, SurfaceId, Token, WindowDesc,
};
use crate::field::Fields;
use crate::frame_log::{thread_cpu_us, FrameLog};
use crate::layout::Offsets;
use crate::message::{BarChange, BarId, Commit, KeyPress, ToProgram, ToRender};
use crate::motion::Motion;
use crate::positioner;
use crate::render_tree::{Drawn, Exit, Reason, RenderTree, ScrollKey, TextureUse};
use crate::{popup_size, same_popup_size, Align, Bounds, Kind, Node, NodeData, Placement};

mod input;
mod question;
#[cfg(test)]
mod tests;

/// The ground of a background surface, which nothing is behind: opaque black, as `kachel render` paints it by default.
const BACKGROUND: [u8; 4] = [0, 0, 0, 0xff];

/// The size of a host, which is laid out but not shown (ADR 0099).
const HOST_SIZE: (f32, f32) = (1.0, 1.0);

/// What an open surface is (#118, #120, ADR 0099): a bar of an output, a host (the element of `shell.window`, which the backend does
/// not know: only its windows are shown), or a popup, a panel or a window of another surface, with
/// the ident of its node. A popup's position is in its parent's coordinates, a panel's in its output's; only the compositor
/// knows that of a window.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SurfaceKind {
    Bar,
    Host,
    Popup { parent: SurfaceId, ident: Arc<str>, position: (f32, f32) },
    Panel { parent: SurfaceId, ident: Arc<str>, position: (f32, f32) },
    Window { parent: SurfaceId, ident: Arc<str> },
}

impl SurfaceKind {
    /// The parent and the ident of a popup, a panel or a window; None for a bar or a host.
    pub(crate) fn child(&self) -> Option<(SurfaceId, &Arc<str>)> {
        match self {
            SurfaceKind::Bar | SurfaceKind::Host => None,
            SurfaceKind::Popup { parent, ident, .. }
            | SurfaceKind::Panel { parent, ident, .. }
            | SurfaceKind::Window { parent, ident } => Some((*parent, ident)),
        }
    }

    /// Whether it is a popup that grabs, with the `desc` it was opened with (#118).
    pub(crate) fn grabs(&self, desc: &SurfaceDesc) -> bool {
        matches!(self, SurfaceKind::Popup { .. }) && desc.popup.as_ref().is_some_and(|popup| popup.grab)
    }

    /// Whether it is a window (ADR 0099).
    pub(crate) fn is_window(&self) -> bool {
        matches!(self, SurfaceKind::Window { .. })
    }

    /// The position of a popup or a panel; None for the others.
    pub(crate) fn position(&self) -> Option<(f32, f32)> {
        match self {
            SurfaceKind::Bar | SurfaceKind::Host | SurfaceKind::Window { .. } => None,
            SurfaceKind::Popup { position, .. } | SurfaceKind::Panel { position, .. } => Some(*position),
        }
    }
}

/// How a popup, a panel or a window node is shown, as the sync decides it (#118, #120, ADR 0099).
enum Place {
    /// A popup, which grabs when it has an `on_dismiss`, and the inputs of its positioner (#119).
    Popup {
        grab: bool,
        anchor: Bounds,
        placement: Placement,
        align: Align,
        offset: f32,
        margin: f32,
    },
    Panel(PanelDesc),
    Window(WindowDesc),
}

/// The desc of the surface of a popup, a panel or a window `shown` of `parent` at `position` with `width` and `height`
/// (#118, #120, ADR 0099). The output and the scale are those of the parent.
fn child_desc(
    desc: &SurfaceDesc,
    parent: SurfaceId,
    (x, y): (f32, f32),
    (width, height): (f32, f32),
    shown: &Place,
) -> SurfaceDesc {
    SurfaceDesc {
        output: desc.output.clone(),
        anchor: desc.anchor,
        width,
        height,
        scale: desc.scale,
        popup: shown.popup(parent, (x, y)),
        panel: shown.panel(),
        window: shown.window(),
    }
}

impl Place {
    /// The popup description of the surface, in its parent's coordinates at `position`; None for the others.
    fn popup(&self, parent: SurfaceId, (x, y): (f32, f32)) -> Option<PopupDesc> {
        match self {
            Place::Popup { grab, anchor, placement, align, offset, margin } => Some(PopupDesc {
                parent,
                x,
                y,
                grab: *grab,
                anchor: *anchor,
                placement: *placement,
                align: *align,
                offset: *offset,
                margin: *margin,
            }),
            Place::Panel(_) | Place::Window(_) => None,
        }
    }

    /// The panel description of the surface; None for the others.
    fn panel(&self) -> Option<PanelDesc> {
        match self {
            Place::Panel(desc) => Some(desc.clone()),
            Place::Popup { .. } | Place::Window(_) => None,
        }
    }

    /// The window description of the surface; None for the others.
    fn window(&self) -> Option<WindowDesc> {
        match self {
            Place::Window(desc) => Some(desc.clone()),
            Place::Popup { .. } | Place::Panel(_) => None,
        }
    }

    /// The word the warning of a refused surface names it with (W0014).
    fn kind_name(&self) -> &'static str {
        match self {
            Place::Popup { .. } => "popup",
            Place::Panel(_) => "panel",
            Place::Window(_) => "window",
        }
    }
}

/// W0015 on stderr (#121): once for each surface and id that two nodes of its tree share, until the surface closes
/// (#127).
fn note_duplicate_ids(warned: &mut Vec<(String, String)>, surface: &str, root: &Node) {
    for (id, paths) in crate::duplicate_ids(root) {
        if warned.iter().any(|(s, i)| s == surface && *i == id) {
            continue;
        }
        kachel_ir::logged_eprintln!(
            "warning[W0015]: duplicate element id `{id}` on `{surface}` at {}",
            paths.join(", ")
        );
        warned.push((surface.to_string(), id));
    }
}

/// Presents `list` on `backend` (#128). With a frame log (#126) the CPU time of the calling thread in the present is added to the
/// frame's line; without a log nothing is timed.
fn present_timed<B: SurfaceBackend>(
    backend: &mut B,
    log: &mut Option<FrameLog>,
    id: SurfaceId,
    list: &DrawList,
    fonts: &mut FontSystem,
) -> Result<bool, RenderError> {
    let Some(log) = log.as_mut() else {
        return backend.present(id, list, fonts);
    };
    let cpu = thread_cpu_us();
    let presented = backend.present(id, list, fonts);
    log.add_present(thread_cpu_us() - cpu);
    presented
}

/// A surface of the last generation that the new one may reuse (ADR 0034): its id in the backend, what it was opened with, and
/// its frames.
struct CarriedSurface {
    id: SurfaceId,
    desc: SurfaceDesc,
    frames: u64,
    /// The time the shaders of the surface count from (M7-07): a hot reload keeps the time going.
    time_origin: Option<i64>,
    /// What finds the node of a window again (ADR 0099); None for the others.
    window: Option<CarriedWindow>,
    /// The offsets of the `Scroll`s of the surface, by identity (ADR 0100, point 10): a hot reload keeps them.
    offsets: Offsets,
    /// The state of the `TextField`s of the surface, by identity (ADR 0101, point 4): a hot reload keeps it.
    fields: Fields,
}

/// The place of a window of the last generation: its name, the name of the bar or host it is below, and the ident of its node.
struct CarriedWindow {
    name: String,
    root: String,
    ident: Arc<str>,
}

/// The last press on a `TextField` of an open surface: a second press on the same field soon after it, and near it, is
/// a double click (ADR 0101, #255, point 6).
pub(crate) struct FieldPress {
    /// The field that was pressed.
    pub(crate) ident: Arc<str>,
    /// When it was pressed, in ms of the render side's clock.
    pub(crate) at: i64,
    /// Where it was pressed, on the surface.
    pub(crate) point: (f32, f32),
    /// Whether this press was the second of a double click: a third press starts again.
    pub(crate) second: bool,
}

/// An open surface of the shell: the bar it belongs to, its id in the backend, what it was opened with,
/// its frames so far, and its last frame.
pub(crate) struct Open {
    pub(crate) bar: BarId,
    pub(crate) id: SurfaceId,
    pub(crate) desc: SurfaceDesc,
    /// A bar, or a popup of its parent (#118).
    pub(crate) kind: SurfaceKind,
    /// The name of the surface in the inspector: `bar-OUTPUT`, `background-OUTPUT`, or `host-N`, `popup-N`, `panel-N` or
    /// `window-N`, each counted from 1 per run (#118).
    pub(crate) name: String,
    /// Where the surface sits on its output, in logical pixels: a bar at its anchor, a popup at its parent's origin plus its
    /// position. A window is taken to be in the middle of its output, since only the compositor knows its place.
    pub(crate) origin: (f32, f32),
    pub(crate) frames: u64,
    /// The frame of the last render, drawn on demand (a screenshot, a snapshot) and cleared when a new list arrives.
    pub(crate) frame: Option<Frame>,
    /// The render tree of the surface: its last nodes and draw list, its layout, pointer, focus and motion (ADR 0078).
    pub(crate) view: RenderTree,
    /// The surface is presented on its next draw even when its draw list did not change (#128): it was moved or resized in
    /// place, and the compositor then waits for a commit. A present that the backend took clears it.
    pub(crate) must_present: bool,
    /// The number of the event that asked the program to dismiss the surface, until a commit names it as handled: until then
    /// the surface is not dismissed again.
    dismissing: Option<u64>,
    /// The press on a node with an `on_drag`, until the button is released (ADR 0096).
    drag: Option<input::Drag>,
    /// The press on the thumb of a `Scroll`, until the button is released: the bar is dragged, no node gets the press
    /// (#253).
    bar_drag: Option<input::BarDrag>,
    /// The field that a press took, until the button is released: its cursor follows the pointer (#255).
    field_drag: Option<Arc<str>>,
    /// The last press on a field, for a double click (#255).
    field_press: Option<FieldPress>,
    /// The identity of the node that a press of the right or the middle button took, with the button, until the button is
    /// released (ADR 0109). An identity, not a path: a sibling that comes or leaves moves the path.
    other_press: Option<(Button, Arc<str>)>,
    /// The key that an `on_key` may take, until the program has answered it (#251, #253): a Tab or a key that scrolls.
    /// While it is pending, the keys of the surface wait in `waiting`.
    pending: Option<PendingKey>,
    /// The `Scroll` that the last answered key moved, with its new offset (#253): the inspector's `key` replies with
    /// it.
    answered: Option<(String, f32)>,
    /// The keys that came while `pending` is set, in order; they are replayed when it is answered (#251, #253).
    waiting: VecDeque<KeyPress>,
    /// The paste that the backend answers later (ADR 0101, #255, point 10): its number, and the field that asked for
    /// it. While it is set, the keys of the surface wait in `waiting`.
    pasting: Option<(u64, Arc<str>)>,
    /// The number of the repeated key that the program has not answered yet (#251): a further repeat is dropped until then.
    repeating: Option<u64>,
}

/// Whether `press` is the chord that gives a lock program up (ADR 0117, #309): Ctrl+Alt+Escape without Shift or Super, not a
/// repeat, on a lock surface. Any other surface, or any other key, is no chord.
pub(crate) fn is_rescue_chord(anchor: Anchor, press: &KeyPress) -> bool {
    anchor == Anchor::Lock
        && press.ctrl
        && press.alt
        && !press.shift
        && !press.logo
        && !press.repeat
        && press.name == "Escape"
}

/// A key that was sent to the program and waits for its answer (#251, #253): the number of its event, and what it does
/// when no `on_key` takes it.
pub(crate) struct PendingKey {
    number: u64,
    default: DefaultKey,
}

/// What a key does when no `on_key` takes it (ADR 0101, point 3; ADR 0100, point 6).
pub(crate) enum DefaultKey {
    /// A Tab: it moves the focus, back when `back`.
    Tab { back: bool },
    /// A key that scrolls the `Scroll` that takes it when the answer comes.
    Scroll(ScrollKey),
    /// An edit or a submit of the `TextField` with this identity: the answer takes the program's text (ADR 0101, point
    /// 5).
    Field(Arc<str>),
}

impl Open {
    /// Whether it is the background of its output (ADR 0091).
    pub(crate) fn is_background(&self) -> bool {
        self.kind == SurfaceKind::Bar && self.desc.anchor == Anchor::All
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        bar: BarId,
        id: SurfaceId,
        desc: SurfaceDesc,
        kind: SurfaceKind,
        name: String,
        origin: (f32, f32),
        frames: u64,
        view: RenderTree,
    ) -> Open {
        Open {
            bar,
            id,
            desc,
            kind,
            name,
            origin,
            frames,
            frame: None,
            view,
            must_present: false,
            dismissing: None,
            drag: None,
            bar_drag: None,
            field_drag: None,
            field_press: None,
            other_press: None,
            pending: None,
            answered: None,
            waiting: VecDeque::new(),
            pasting: None,
            repeating: None,
        }
    }
}

/// The render side of a shell. Its fields are its own: the program side reaches it only with `apply`, `frame` and `take`.
pub struct RenderSide<B: SurfaceBackend> {
    backend: B,
    fonts: FontSystem,
    /// The text measurements of the layouts (ADR 0064). One per shell: a hot reload builds a new one, so it starts empty.
    measure: Measure,
    open: Vec<Open>,
    /// The messages for the program side that it has not taken yet, in order.
    out: Vec<ToProgram>,
    /// Whether the program was told the texture size (`ToProgram::TextureLimit`).
    limit_told: bool,
    /// The time of a fake clock (`ToRender::Tick`). None on a real clock: `started` counts then.
    tick: Option<i64>,
    started: Instant,
    /// The logical sizes of the outputs, by name.
    outputs: BTreeMap<String, (f32, f32)>,
    /// The number of the last event sent.
    events: u64,
    /// The activation requests that the backend answers later: its number, and the number of the request (ADR 0103,
    /// point 3).
    tokens: BTreeMap<u64, u64>,
    /// The generation of the program and the number of the commit that was applied last.
    generation: u64,
    committed: u64,
    /// A question is being answered: what waits for a surface the backend is not ready for is laid out now, and presented later
    /// (`catch_up`).
    answering: bool,
    /// The program was told that every surface of the generation has shown a frame.
    all_shown: bool,
    /// The program was replaced by the rescue of a lock program (`ToRender::Rescued`): the next generation's restart drops the
    /// `TextField` state of the shown trees (ADR 0117, #309).
    rescued: bool,
    /// The bars that get a frame of their whole tree: the program committed a change of it, or a surface of the bar could
    /// not be shown and its nodes are needed again. A bar whose surface is not ready stays here.
    due: BTreeSet<BarId>,
    /// The bars whose surfaces run a motion, and are drawn from their own nodes when no whole frame is due (#143).
    moving: BTreeSet<BarId>,
    /// The nodes of each bar whose facts the program keeps for it: those committed since, and those shown.
    kept: HashMap<BarId, HashSet<Arc<str>>>,
    /// The surfaces of the last generation that this one may reuse; the ones it does not reopen are closed with its first
    /// commit (ADR 0034). The windows wait for the first frame of their bar or host, whose tree says which are still there.
    carried: Vec<CarriedSurface>,
    /// A frame was presented on the backend.
    presented: bool,
    /// A frame could not be drawn: the program was told, and the run ends.
    failed: bool,
    /// The popups opened so far in this run, for their names (#118).
    popups_opened: u64,
    /// The panels opened so far in this run, for their names (#120).
    panels_opened: u64,
    /// The windows opened so far in this run, for their names (ADR 0099).
    windows_opened: u64,
    /// The hosts opened so far in this run, for their names (ADR 0099).
    hosts_opened: u64,
    /// The popups a backend refused, by parent and ident: they are not tried again while their node is there (#118). The
    /// entries of a parent are dropped when it closes (`forget_surface`, #127).
    skipped_popups: Vec<(SurfaceId, Arc<str>)>,
    /// The W0015 duplicate ids printed so far, by surface name and id (#121). The entries of a surface are dropped when it
    /// closes, so a surface opened again is warned about again (`forget_surface`, #127).
    warned_ids: Vec<(String, String)>,
    /// The popups the compositor dismissed (`BackendEvent::PopupDone`) whose node is still there: the next sync after the
    /// program handled the dismissal closes and opens them again (#119).
    compositor_dismissed: Vec<SurfaceId>,
    /// The surface that has the keyboard focus, as the last `BackendEvent::Focus` said (#125), or None.
    focused: Option<SurfaceId>,
    /// The focus that the last batch of backend events ended with, until `move_focus` applies it.
    next_focus: Option<Option<SurfaceId>>,
    /// Reduce Motion (#124): given to the `Motion` of each surface that opens.
    reduced_motion: bool,
    /// The frame log of the run (#126), set by `log_frames`. None: no frame is timed.
    frame_log: Option<FrameLog>,
}

impl<B: Display> RenderSide<B> {
    /// Reads and handles what the display has sent, without waiting.
    pub(crate) fn pump(&mut self) {
        self.backend.pump();
    }

    /// Takes the key repeat that is due (#251).
    pub(crate) fn woke(&mut self) {
        self.backend.woke();
    }
}

impl<B: SurfaceBackend> RenderSide<B> {
    pub(crate) fn new(backend: B) -> RenderSide<B> {
        RenderSide {
            backend,
            fonts: font_system(),
            measure: Measure::default(),
            open: Vec::new(),
            out: Vec::new(),
            limit_told: false,
            tokens: BTreeMap::new(),
            tick: None,
            started: Instant::now(),
            outputs: BTreeMap::new(),
            events: 0,
            generation: 0,
            committed: 0,
            answering: false,
            all_shown: false,
            rescued: false,
            due: BTreeSet::new(),
            moving: BTreeSet::new(),
            kept: HashMap::new(),
            carried: Vec::new(),
            presented: false,
            failed: false,
            popups_opened: 0,
            panels_opened: 0,
            windows_opened: 0,
            hosts_opened: 0,
            skipped_popups: Vec::new(),
            warned_ids: Vec::new(),
            compositor_dismissed: Vec::new(),
            focused: None,
            next_focus: None,
            reduced_motion: false,
            frame_log: None,
        }
    }

    /// Sets Reduce Motion (#124) for the surfaces opened from now on.
    pub(crate) fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
    }

    /// Writes the frame log (#126) to the file at `path`.
    pub(crate) fn log_frames(&mut self, path: &Path) {
        self.frame_log = FrameLog::open(path);
    }

    /// Makes room for a new generation of the program (ADR 0034): its first commit names every bar again, and the surfaces that
    /// are open may be reused for them. What the display and the program were told before no longer counts.
    fn restart(&mut self) {
        let open = std::mem::take(&mut self.open);
        let roots: HashMap<BarId, String> =
            open.iter().filter(|open| open.kind.child().is_none()).map(|open| (open.bar, open.name.clone())).collect();
        self.carried.extend(open.into_iter().filter(|open| open.kind != SurfaceKind::Host).map(|open| {
            let window = match open.kind {
                SurfaceKind::Window { ident, .. } => {
                    let root = roots.get(&open.bar).cloned().unwrap_or_default();
                    Some(CarriedWindow { name: open.name, root, ident })
                }
                _ => None,
            };
            let time_origin = open.view.time_origin();
            let offsets = open.view.offsets();
            // A rescued program's fields are not the next one's: they take no state, so its autofocus finds them new (#309).
            let fields = if self.rescued { Fields::new() } else { open.view.fields() };
            CarriedSurface { id: open.id, desc: open.desc, frames: open.frames, time_origin, window, offsets, fields }
        }));
        self.out.retain(ToProgram::outlives_generation);
        // The answers of the old generation's requests do not come to the program of this one (ADR 0053).
        self.tokens.clear();
        self.measure = Measure::default();
        kachel_render::forget_typefaces(&mut self.fonts);
        self.due.clear();
        self.moving.clear();
        self.kept.clear();
        self.presented = false;
        self.rescued = false;
        self.all_shown = false;
        self.popups_opened = 0;
        self.panels_opened = 0;
        // A window that stays keeps its name, so the numbers go on after it.
        if self.carried.iter().all(|kept| kept.window.is_none()) {
            self.windows_opened = 0;
        }
        self.hosts_opened = 0;
        self.skipped_popups.clear();
        self.warned_ids.clear();
        self.compositor_dismissed.clear();
        // The compositor does not say again that a window which stays has the focus.
        self.focused =
            self.focused.filter(|id| self.carried.iter().any(|kept| kept.id == *id && kept.window.is_some()));
        self.next_focus = None;
    }

    /// The generation of the program whose bars are shown; 0 before the first commit.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn backend(&self) -> &B {
        &self.backend
    }

    #[cfg(test)]
    pub(crate) fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// The backend, which the render side gives up (the unlock of `kachel lock` takes it).
    pub(crate) fn into_backend(self) -> B {
        self.backend
    }

    /// The messages for the program side since the last call, in order.
    pub(crate) fn take(&mut self) -> Vec<ToProgram> {
        // The texture size is told once, when the device's GPU exists (M7-12).
        if !self.limit_told {
            if let Some(limit) = self.backend.texture_limit() {
                self.limit_told = true;
                self.out.push(ToProgram::TextureLimit(limit));
            }
        }
        std::mem::take(&mut self.out)
    }

    /// Applies one message of the program side. Nothing is drawn before `frame`.
    pub(crate) fn apply(&mut self, message: ToRender) {
        match message {
            ToRender::Tick(time) => self.tick = Some(time),
            ToRender::Rescued => self.rescued = true,
            ToRender::Outputs(outputs) => self.outputs = outputs,
            ToRender::FrameDue => self.move_running(),
            ToRender::Commit(commit) => self.commit(commit),
            ToRender::Ask(question) => {
                let answer = self.answer(question);
                self.out.push(ToProgram::Answer(answer));
            }
            ToRender::Token { number } => match self.backend.activation_token() {
                Token::Now(token) => self.out.push(ToProgram::Token { number, token }),
                Token::Later(backend) => {
                    self.tokens.insert(backend, number);
                }
            },
        }
    }

    /// The time of the frames in ms: the fake time, or the time since the start.
    fn now(&self) -> i64 {
        self.tick.unwrap_or_else(|| i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX))
    }

    fn commit(&mut self, commit: Commit) {
        if commit.generation != self.generation {
            self.restart();
            self.generation = commit.generation;
        }
        self.committed = commit.number;
        for change in commit.bars {
            match change {
                BarChange::Open { bar, output, anchor, width, height, scale } => {
                    let scale = self.backend.render_scale(scale);
                    let (popup, panel, window) = (None, None, None);
                    self.open_bar(bar, SurfaceDesc { output, anchor, width, height, scale, popup, panel, window });
                }
                BarChange::Fit { bar, width, height, scale } => {
                    let scale = self.backend.render_scale(scale);
                    self.fit_bar(bar, (width, height), scale);
                }
                BarChange::Move { bar, anchor } => self.move_bar(bar, anchor),
                BarChange::Close(bar) => self.close_bar(bar),
            }
        }
        // The surfaces of the last generation that this one did not reopen (ADR 0034).
        let roots: Vec<String> =
            self.open.iter().filter(|open| open.kind.child().is_none()).map(|open| open.name.clone()).collect();
        self.close_carried(|kept| !kept.window.as_ref().is_some_and(|window| roots.contains(&window.root)));
        // The dismissals that the program has handled: a popup that is still there can be dismissed again.
        for open in &mut self.open {
            if open.dismissing.is_some_and(|event| event <= commit.handled) {
                open.dismissing = None;
                if self.compositor_dismissed.contains(&open.id) {
                    self.due.insert(open.bar);
                }
            }
        }
        for (bar, handed) in commit.trees {
            // A tree of a bar that is not open (the backend refused it) is ignored.
            if let Some(open) = self.open.iter_mut().find(|open| open.bar == bar) {
                handed.changed(self.kept.entry(bar).or_default());
                open.view.receive(handed);
                self.due.insert(bar);
            }
        }
        // The repeats that the program has answered (#251): a further repeat may come.
        for open in &mut self.open {
            if open.repeating.is_some_and(|event| event <= commit.handled) {
                open.repeating = None;
            }
        }
        // The keys that the program has answered (#251, #253): one that no `on_key` took does its default, and the keys
        // that waited behind it go on, in order, on the tree that is shown now (`replay_waiting`).
        let answered: Vec<(SurfaceId, PendingKey)> = self
            .open
            .iter_mut()
            .filter_map(|open| open.pending.take_if(|key| key.number <= commit.handled).map(|key| (open.id, key)))
            .collect();
        for (id, key) in answered {
            let Some(index) = self.open.iter().position(|open| open.id == id) else {
                continue;
            };
            match key.default {
                // Whatever the program did with the edit, the field now shows the program's text (ADR 0101, point 5).
                DefaultKey::Field(ident) => self.answer_field(index, &ident),
                _ if !commit.untaken.contains(&key.number) => {}
                DefaultKey::Tab { back } => {
                    self.step_focus(index, back);
                    // The hover is found again after the Scroll that the focus moved (#253, ADR 0100, point 10).
                    let scrolled = self.open[index].answered.clone();
                    let _ = self.moved_by_scroll(index, scrolled);
                }
                DefaultKey::Scroll(scroll) => {
                    self.open[index].answered = self.scroll_by_key(index, scroll).ok().and_then(|done| done.scrolled);
                }
            }
            self.replay_waiting(index);
        }
    }

    /// Shows the text that the program gave the `TextField` `ident` of the open surface at `index` (ADR 0101, point 5,
    /// #260). The text comes from the newest tree of the host of the surface: the open surface of the same bar that is
    /// no child. A child (window, panel, popup) gets its nodes later than its host, in `sync_popups`, so its own tree
    /// may be stale. A field that the host's tree does not hold is looked up in the tree of the surface itself.
    fn answer_field(&mut self, index: usize, ident: &str) {
        let bar = self.open[index].bar;
        let host = self.open.iter().position(|open| open.bar == bar && open.kind.child().is_none());
        let text = host
            .and_then(|host| self.open[host].view.program_text(ident))
            .or_else(|| self.open[index].view.program_text(ident));
        if let Some(text) = text {
            self.open[index].view.answer_field(ident, &text);
        }
    }

    /// Closes the surfaces of the last generation that are `gone`, the last opened first: a popup goes before its parent.
    fn close_carried(&mut self, gone: impl Fn(&CarriedSurface) -> bool) {
        for at in (0..self.carried.len()).rev() {
            if gone(&self.carried[at]) {
                let kept = self.carried.remove(at);
                self.backend.close(kept.id);
                self.backend.free_layers();
            }
        }
    }

    /// Takes over the window of the last generation that the node of `request` below `parent` showed (ADR 0099): it keeps its
    /// surface, its size and its name. It is the window with the same app id at the same place in the tree, else (an edit moved the
    /// node) the first one with the same app id that none of the windows in `idents` has, else the one at the same place.
    fn adopt_window(
        &mut self,
        parent: SurfaceId,
        request: &PopupRequest,
        idents: &[(Arc<str>, String)],
    ) -> Option<usize> {
        let Kind::Window { app_id, .. } = &request.data.kind else {
            return None;
        };
        if self.carried.is_empty() {
            return None;
        }
        let bar = self.open.iter().find(|open| open.id == parent)?.bar;
        let root = self.open.iter().find(|open| open.bar == bar)?.name.clone();
        let find = |wanted: &dyn Fn(&CarriedSurface, &CarriedWindow) -> bool| {
            self.carried
                .iter()
                .position(|kept| kept.window.as_ref().is_some_and(|window| window.root == root && wanted(kept, window)))
        };
        let same_app = |kept: &CarriedSurface, app_id: &str| {
            kept.desc.window.as_ref().is_some_and(|window| window.app_id == app_id)
        };
        // Another window of this tree that is still at its place keeps its surface.
        let taken = |kept: &CarriedSurface, window: &CarriedWindow| {
            idents.iter().any(|(ident, app_id)| *ident == window.ident && same_app(kept, app_id))
        };
        let at = find(&|kept, window| window.ident == request.ident && same_app(kept, app_id))
            .or_else(|| find(&|kept, window| same_app(kept, app_id) && !taken(kept, window)))
            .or_else(|| find(&|kept, window| window.ident == request.ident && !taken(kept, window)))?;
        let kept = self.carried.remove(at);
        let name = kept.window?.name;
        let kind = SurfaceKind::Window { parent, ident: request.ident.clone() };
        let origin = self.window_origin(&kept.desc.output, (kept.desc.width, kept.desc.height));
        let view =
            self.new_view().with_time_origin(kept.time_origin).with_offsets(kept.offsets).with_fields(kept.fields);
        let mut open = Open::new(bar, kept.id, kept.desc, kind, name, origin, kept.frames, view);
        open.must_present = true;
        self.open.push(open);
        Some(self.open.len() - 1)
    }

    /// Where a bar sits on its output: at the top, or at the bottom (its height from the bottom edge). A background
    /// covers it.
    fn origin_of(&self, desc: &SurfaceDesc) -> (f32, f32) {
        match (desc.anchor, self.outputs.get(&desc.output)) {
            (Anchor::Bottom, Some((_, height))) => (0.0, height - desc.height),
            _ => (0.0, 0.0),
        }
    }

    /// The output of `bar` has a new size or scale: the surface is kept and drawn again from its nodes.
    fn fit_bar(&mut self, bar: BarId, (width, height): (f32, f32), scale: f32) {
        let Some(at) = self.open.iter().position(|open| open.bar == bar && open.kind == SurfaceKind::Bar) else {
            return;
        };
        let desc = SurfaceDesc { width, height, scale, ..self.open[at].desc.clone() };
        let origin = self.origin_of(&desc);
        // A backend that cannot do it keeps the surface as it is.
        if !self.backend.resize(self.open[at].id, &desc) {
            return;
        }
        let open = &mut self.open[at];
        (open.desc, open.origin, open.must_present) = (desc, origin, true);
        self.moving.insert(bar);
    }

    /// `shell.move_bar` (ADR 0120): the bar is anchored to `anchor` in place, with its surface, its name and its tree kept. Its
    /// origin is the new edge, and it is drawn again with the free area of its output, which its panels and popups are placed
    /// in. A backend that cannot move it keeps it where it is.
    fn move_bar(&mut self, bar: BarId, anchor: Anchor) {
        let Some(at) = self.open.iter().position(|open| open.bar == bar && open.kind == SurfaceKind::Bar) else {
            return;
        };
        let desc = SurfaceDesc { anchor, ..self.open[at].desc.clone() };
        let origin = self.origin_of(&desc);
        if !self.backend.move_bar(self.open[at].id, &desc) {
            return;
        }
        let open = &mut self.open[at];
        (open.desc, open.origin, open.must_present) = (desc, origin, true);
        self.moving.insert(bar);
    }

    fn open_bar(&mut self, bar: BarId, desc: SurfaceDesc) {
        if desc.anchor == Anchor::Nowhere {
            return self.open_host(bar, desc);
        }
        let origin = self.origin_of(&desc);
        let kind = match desc.anchor {
            Anchor::All => "background",
            Anchor::Lock => "lock",
            _ => "bar",
        };
        let name = format!("{kind}-{}", desc.output);
        // A surface of the last generation on the same output and anchor is reused (ADR 0034): it is shown on the same
        // backend surface, and its frames go on counting.
        let reused = self
            .carried
            .iter()
            .position(|c| c.desc.is_bar() && c.desc.output == desc.output && c.desc.anchor == desc.anchor);
        let (id, frames, time_origin, offsets, fields) = match reused {
            Some(at) => {
                let kept = self.carried.remove(at);
                (kept.id, kept.frames, kept.time_origin, kept.offsets, kept.fields)
            }
            None => match self.backend.open(&desc) {
                Ok(id) => (id, 0, None, Offsets::new(), Fields::new()),
                Err(message) => {
                    kachel_ir::logged_eprintln!("error[E0016]: {message}");
                    self.out.push(ToProgram::Refused(bar));
                    return;
                }
            },
        };
        let view = self.new_view().with_time_origin(time_origin).with_offsets(offsets).with_fields(fields);
        // The backgrounds come first: they are below the bars.
        let behind = self.open.iter().take_while(|open| open.is_background()).count();
        let at = if desc.anchor == Anchor::All { behind } else { self.open.len() };
        self.open.insert(at, Open::new(bar, id, desc, SurfaceKind::Bar, name, origin, frames, view));
        self.out.push(ToProgram::Opened);
    }

    /// Opens the element of `shell.window` (ADR 0099). The backend is not told: it has no surface.
    fn open_host(&mut self, bar: BarId, desc: SurfaceDesc) {
        if let Err(message) = self.backend.shows() {
            kachel_ir::logged_eprintln!("error[E0016]: {message}");
            self.out.push(ToProgram::Refused(bar));
            return;
        }
        self.hosts_opened += 1;
        // The backends count their ids from 1.
        let id = SurfaceId(u64::MAX - bar);
        let name = format!("host-{}", self.hosts_opened);
        let view = self.new_view();
        self.open.push(Open::new(bar, id, desc, SurfaceKind::Host, name, (0.0, 0.0), 0, view));
        self.out.push(ToProgram::Opened);
    }

    fn close_bar(&mut self, bar: BarId) {
        let Some(at) = self.open.iter().position(|open| open.bar == bar) else {
            return;
        };
        let open = self.open.remove(at);
        self.remove_popups(open.id);
        self.close_carried(|kept| kept.window.as_ref().is_some_and(|window| window.root == open.name));
        if open.kind != SurfaceKind::Host {
            self.backend.close(open.id);
            self.backend.free_layers();
        }
        self.forget_surface(open.id, &open.name);
        self.kept.remove(&bar);
        self.due.remove(&bar);
        self.moving.remove(&bar);
    }

    /// Handles what the backend reported since the last call (ADR 0032). The focus that the batch ended with waits for
    /// `move_focus`. False when there was nothing.
    pub(crate) fn take_input(&mut self) -> bool {
        let events = self.backend.take_events();
        if events.is_empty() {
            return false;
        }
        for event in events {
            match event {
                BackendEvent::Focus(surface) => self.next_focus = Some(surface),
                BackendEvent::Outputs(outputs) => self.out.push(ToProgram::Outputs(outputs)),
                BackendEvent::Pointer { surface, action, button, x, y } => {
                    self.pointer_event(surface, action, button, x, y)
                }
                BackendEvent::Scroll { surface, x, y, dx, dy } => self.scroll_event(surface, (x, y), (dx, dy)),
                BackendEvent::Frame(surface) => self.frame_callback(surface),
                BackendEvent::Key { surface, name, text, ctrl, alt, shift, super_, repeat } => {
                    let target = self.key_target(surface);
                    self.key_event(target, KeyPress { name, text, ctrl, alt, shift, logo: super_, repeat });
                }
                BackendEvent::PopupPlaced { surface, x, y } => self.popup_placed(surface, (x, y)),
                BackendEvent::PopupDone(surface) => self.popup_done(surface),
                BackendEvent::CloseRequested(surface) => {
                    if let Some(index) = self.open.iter().position(|open| open.id == surface) {
                        self.ask_to_close(index);
                    }
                }
                BackendEvent::Resized(surface) => self.resized(surface),
                BackendEvent::Pasted { number, text } => self.pasted(number, text),
                BackendEvent::Token { number, token } => {
                    if let Some(request) = self.tokens.remove(&number) {
                        self.out.push(ToProgram::Token { number: request, token });
                    }
                }
            }
        }
        true
    }

    /// Whether a focus waits for `move_focus`.
    pub(crate) fn has_new_focus(&self) -> bool {
        self.next_focus.is_some()
    }

    /// Applies the focus of the last batch. It comes after the presses of the batch and a frame, because they may have
    /// dismissed a panel (#125): it leaves then, and a leaving panel is not dismissed again.
    pub(crate) fn move_focus(&mut self) {
        if let Some(surface) = self.next_focus.take() {
            self.focus_changed(surface);
        }
    }

    /// A frame callback of `surface` arrived (ADR 0032): its running transition is drawn again. A surface without a running
    /// transition is not drawn, so a settled one draws nothing.
    fn frame_callback(&mut self, surface: SurfaceId) {
        // The run of a panel that leaves is in the motion of its bar, so the whole bar is asked.
        if let Some(bar) = self.open.iter().find(|open| open.id == surface).map(|open| open.bar) {
            if self.bar_running(bar) {
                self.moving.insert(bar);
            }
        }
    }

    /// Tells the program which nodes of `bar` are gone (#142): those that were committed or shown, and that no surface of the
    /// bar shows any more. A popup's nodes are in the tree of its parent, so they are kept with it.
    fn release_nodes(&mut self, bar: BarId) {
        let mut shown = HashSet::new();
        for open in self.open.iter().filter(|open| open.bar == bar) {
            open.view.identities(&mut shown);
        }
        let kept = self.kept.entry(bar).or_default();
        let nodes: Vec<Arc<str>> = kept.iter().filter(|ident| !shown.contains(*ident)).cloned().collect();
        *kept = shown;
        if !nodes.is_empty() {
            self.out.push(ToProgram::Left { bar, nodes, commit: self.committed });
        }
    }

    /// Forgets what a closed surface left behind (#127): the popups its backend refused as its children, and the duplicate
    /// ids warned about on it.
    fn forget_surface(&mut self, id: SurfaceId, name: &str) {
        self.skipped_popups.retain(|(parent, _)| *parent != id);
        self.warned_ids.retain(|(surface, _)| surface != name);
    }

    /// Keeps that the renderer could not draw a frame, and tells the program the first error.
    fn fail(&mut self, error: RenderError) {
        if !std::mem::replace(&mut self.failed, true) {
            self.out.push(ToProgram::Failed(error));
        }
    }

    /// Marks the surfaces whose transitions run as moving: the frame they asked for is due (ADR 0067). A surface without a
    /// running transition is not drawn again: an idle shell requests no frame.
    fn move_running(&mut self) {
        let running = self.open.iter().filter(|open| open.view.motion().is_animating() || open.view.ticking());
        self.moving.extend(running.map(|open| open.bar));
    }

    /// Syncs the popups, panels and windows of the surface `parent`, whose desc is `desc` and origin on its output `origin`
    /// (#118, #120, ADR 0099), with the children of its laid-out tree (`requests`, in tree order). A new one is opened; one
    /// whose position or size changed is closed and opened again there; one whose node is gone is closed. A window that is
    /// open keeps the size the compositor gave it. Each is then drawn, with its own children after it. A surface the backend refuses is reported once and skipped (not a refused bar, no E0016).
    fn sync_popups(&mut self, parent: SurfaceId, desc: SurfaceDesc, origin: (f32, f32), requests: Vec<PopupRequest>) {
        let size = (desc.width, desc.height);
        // A popup is placed in the coordinates of its parent, a panel in those of its output. Without the output's size, a
        // popup is placed in the parent's own rectangle and a panel in the same rectangle on the output (ADR 0072).
        let (popup_area, panel_area) = match self.outputs.get(&desc.output).copied() {
            Some((width, height)) => (
                Bounds { x: 0.0 - origin.0, y: 0.0 - origin.1, w: width, h: height },
                Bounds { x: 0.0, y: 0.0, w: width, h: height },
            ),
            None => (
                Bounds { x: 0.0, y: 0.0, w: size.0, h: size.1 },
                Bounds { x: origin.0, y: origin.1, w: size.0, h: size.1 },
            ),
        };
        let now = self.now();
        let idents = if self.carried.is_empty() { Vec::new() } else { window_idents(&requests) };
        let mut seen: Vec<Arc<str>> = Vec::new();
        for mut request in requests {
            seen.push(request.ident.clone());
            if self.skipped_popups.iter().any(|(p, i)| *p == parent && *i == request.ident) {
                continue;
            }
            // A panel is placed in what the bars and the other panels of its output leave free (#181); a popup in the
            // whole output, and so is a panel with a negative zone, as layer-shell defines it (#429).
            let free = match request.data.kind {
                Kind::Panel { exclusive_zone, .. } if exclusive_zone < 0.0 => panel_area,
                _ => self.free_area(&desc.output, panel_area, (parent, &request.ident)),
            };
            let areas = (popup_area, free);
            let existing = self
                .open
                .iter()
                .position(|open| open.kind.child() == Some((parent, &request.ident)))
                .or_else(|| self.adopt_window(parent, &request, &idents));
            // A window that got another size is somewhere else on its output, and its popups are with it (ADR 0099).
            if let Some(open) = existing.map(|at| &mut self.open[at]) {
                if let SurfaceKind::Popup { position: (x, y), .. } = open.kind {
                    open.origin = (origin.0 + x, origin.1 + y);
                }
            }
            // A child that is leaving finishes its exit where it is: a dismissal by the compositor does not reopen it,
            // which would ask for a grab again (#182).
            if let (Some(at), Some(_)) = (existing, &request.exit) {
                let leaving = self.open[at].id;
                self.compositor_dismissed.retain(|dismissed| *dismissed != leaving);
            }
            // A child that is still is not drawn: nothing it shows changed (#143).
            if let (Some(at), None) = (existing, &request.node) {
                if self.keep_still(at, parent, &request, areas, now) {
                    continue;
                }
            }
            // The child is animated where it is, or as a new one, whose view is given to its surface when it is opened
            // (#125).
            let mut fresh = self.new_view();
            let begun = match existing {
                Some(at) => self.open[at].view.begin_child(request.node.take(), request.exit.take(), now),
                None => fresh.begin_child(request.node.take(), request.exit.take(), now),
            };
            let Some(node) = begun else {
                // The child has no nodes to draw from: the bar is drawn again, and its tree has them (#143).
                if let Some(bar) = self.open.iter().find(|open| open.id == parent).map(|open| open.bar) {
                    self.due.insert(bar);
                }
                continue;
            };
            // A frame that changes only paint values keeps the size of the last one (ADR 0064, #126).
            let kept = existing.and_then(|at| {
                let open = &self.open[at];
                let laid = open.view.laid();
                let fits = laid.is_at((open.desc.width, open.desc.height, open.desc.scale))
                    && same_popup_size(&node, open.view.root(), laid);
                fits.then_some((open.desc.width, open.desc.height))
            });
            let (width, height) = match existing.filter(|&at| self.open[at].kind.is_window()) {
                Some(at) => self.size_of(at),
                None => kept.unwrap_or_else(|| popup_size(&node, &mut self.fonts, &mut self.measure)),
            };
            let (position, shown) = place_child(&request.data, request.anchor, (width, height), areas);
            // The view of a child that is opened again: it keeps its motion and has no last tree (#125).
            let mut reopened: Option<RenderTree> = None;
            let index = match existing {
                Some(at) => {
                    let open = &self.open[at];
                    let marked = self.reopens(open);
                    if self.child_unchanged(at, parent, position, &shown, (width, height)) {
                        Some(at)
                    } else {
                        let id = open.id;
                        // Moved in place when the backend can: a panel, or a popup whose grab did not change (#119).
                        let resizable = match (&open.kind, &shown) {
                            (SurfaceKind::Panel { .. }, Place::Panel(_)) => true,
                            (SurfaceKind::Window { .. }, Place::Window(_)) => true,
                            (SurfaceKind::Popup { .. }, Place::Popup { grab, .. }) => {
                                open.desc.popup.as_ref().is_some_and(|popup| popup.grab == *grab)
                            }
                            _ => false,
                        };
                        let mut child = child_desc(&desc, parent, position, (width, height), &shown);
                        if open.kind.is_window() {
                            child.scale = self.window_scale(open);
                        }
                        if resizable && !marked && self.resize_child(at, child, position, origin, &request.ident) {
                            Some(at)
                        } else {
                            let blank = self.new_view();
                            reopened = Some(std::mem::replace(&mut self.open[at].view, blank).reopened());
                            // A panel is moved in place on a display, so its drag goes on where it is opened again too.
                            let drag = if resizable { self.open[at].drag.take() } else { None };
                            let bar_drag = if resizable { self.open[at].bar_drag.take() } else { None };
                            self.close_popup(id);
                            let index = self.open_child(
                                parent,
                                &desc,
                                &request.ident,
                                position,
                                (width, height),
                                origin,
                                shown,
                            );
                            if let Some(index) = index {
                                self.open[index].drag = drag;
                                self.open[index].bar_drag = bar_drag;
                            }
                            index
                        }
                    }
                }
                None => {
                    reopened = Some(fresh);
                    self.open_child(parent, &desc, &request.ident, position, (width, height), origin, shown)
                }
            };
            if let Some(index) = index {
                if let Some(view) = reopened {
                    self.open[index].view = view;
                }
                self.draw_popup(index, node, (width, height));
            }
        }
        let stale: Vec<SurfaceId> = self
            .open
            .iter()
            .filter(|open| matches!(open.kind.child(), Some((p, ident)) if p == parent && !seen.contains(ident)))
            .map(|open| open.id)
            .collect();
        for id in stale {
            self.close_popup(id);
        }
        self.skipped_popups.retain(|(p, i)| *p != parent || seen.contains(i));
    }

    /// Keeps the child at `at` as it is, when it is still (#143): it has no leaving node, is not stale, runs no motion,
    /// is not due a present, and its place is the one it has. Its surface is not drawn: its children's runs advance, or
    /// it rests, and its own popups are synced. False when the child is not still, or its place changed: the caller
    /// draws it.
    fn keep_still(
        &mut self,
        at: usize,
        parent: SurfaceId,
        request: &PopupRequest,
        areas: (Bounds, Bounds),
        now: i64,
    ) -> bool {
        let open = &self.open[at];
        // A child whose shader reads the time is drawn again, as its surface keeps drawing (#414).
        let still = request.exit.is_none()
            && !open.view.is_stale()
            && !open.view.is_running()
            && !open.view.ticking()
            && !open.must_present
            && open.view.root().is_some();
        if !still {
            return false;
        }
        let (width, height) = self.size_of(at);
        let (position, shown) = place_child(&request.data, request.anchor, (width, height), areas);
        if !self.child_unchanged(at, parent, position, &shown, (width, height)) {
            return false;
        }
        let open = &mut self.open[at];
        let size = (width, height, open.desc.scale);
        if open.view.motion().has_child_runs() {
            open.view.advance_unseen(size, now, &mut self.fonts, &mut self.measure);
        } else {
            open.view.rest();
        }
        let open = &self.open[at];
        let (id, desc, origin) = (open.id, open.desc.clone(), open.origin);
        let requests = open
            .view
            .root()
            .map_or_else(Vec::new, |root| popups_of(root, open.view.motion(), width, height, false, false));
        self.sync_popups(id, desc, origin, requests);
        true
    }

    /// Whether the compositor dismissed `open` and the program has handled it: its node is still there, so the surface is
    /// closed and opened again (#119).
    fn reopens(&self, open: &Open) -> bool {
        open.dismissing.is_none() && self.compositor_dismissed.contains(&open.id)
    }

    /// Whether the open child at `at` of `parent` keeps its desc and place: the position (`position`, `shown`) and the
    /// size are those it was opened with, and the compositor did not dismiss it (#119, #120).
    fn child_unchanged(
        &self,
        at: usize,
        parent: SurfaceId,
        position: (f32, f32),
        shown: &Place,
        (width, height): (f32, f32),
    ) -> bool {
        let open = &self.open[at];
        // A popup's position is the compositor's on Wayland (`PopupPlaced`), so the requested desc is compared, not the
        // reported position (#119). The anchor is left out: a move of it changes x and y if it moves the popup, and
        // changes nothing otherwise. A panel's position is the one it was opened at.
        let placed = match shown {
            Place::Popup { .. } | Place::Window(_) => true,
            Place::Panel(_) => open.kind.position() == Some(position),
        };
        !self.reopens(open)
            && placed
            && open.desc.width == width
            && open.desc.height == height
            && open.desc.popup.as_ref().map(popup_key) == shown.popup(parent, position).as_ref().map(popup_key)
            && open.desc.panel == shown.panel()
            && open.desc.window == shown.window()
            && self.window_scale(open) == open.desc.scale
    }

    /// Opens the surface of a popup, a panel or a window of `parent` at `position` with `size` (#118, #120, ADR 0099): a popup at
    /// the parent's `origin` plus its position, a panel at its position on the output, a window where the compositor puts it.
    /// Its index in `open`, or None when the backend refuses it: that is reported once (W0014) and the child is skipped.
    #[allow(clippy::too_many_arguments)]
    fn open_child(
        &mut self,
        parent: SurfaceId,
        desc: &SurfaceDesc,
        ident: &Arc<str>,
        (x, y): (f32, f32),
        (width, height): (f32, f32),
        origin: (f32, f32),
        shown: Place,
    ) -> Option<usize> {
        let (bar, in_host) =
            self.open.iter().find(|open| open.id == parent).map(|open| (open.bar, open.kind == SurfaceKind::Host))?;
        let child = child_desc(desc, parent, (x, y), (width, height), &shown);
        // What belongs to no output (ADR 0099): a popup needs a window around it, and a panel an output.
        let opened = match &shown {
            Place::Popup { .. } if in_host => {
                Err("a popup in `shell.window` is shown only inside a `Window`".to_string())
            }
            Place::Panel(_) if desc.output.is_empty() => {
                Err("a panel needs an output, and `shell.window` belongs to none".to_string())
            }
            _ => self.backend.open(&child),
        };
        match opened {
            Ok(id) => {
                let (kind, name, origin) = match &shown {
                    Place::Popup { .. } => {
                        self.popups_opened += 1;
                        let kind = SurfaceKind::Popup { parent, ident: ident.clone(), position: (x, y) };
                        (kind, format!("popup-{}", self.popups_opened), (origin.0 + x, origin.1 + y))
                    }
                    Place::Panel(_) => {
                        self.panels_opened += 1;
                        let kind = SurfaceKind::Panel { parent, ident: ident.clone(), position: (x, y) };
                        (kind, format!("panel-{}", self.panels_opened), (x, y))
                    }
                    Place::Window(_) => {
                        self.windows_opened += 1;
                        let kind = SurfaceKind::Window { parent, ident: ident.clone() };
                        let origin = self.window_origin(&desc.output, (width, height));
                        (kind, format!("window-{}", self.windows_opened), origin)
                    }
                };
                let view = self.new_view();
                self.open.push(Open::new(bar, id, child, kind, name, origin, 0, view));
                Some(self.open.len() - 1)
            }
            Err(message) => {
                kachel_ir::logged_eprintln!("warning[W0014]: {} `{ident}` is skipped: {message}", shown.kind_name());
                self.skipped_popups.push((parent, ident.clone()));
                None
            }
        }
    }

    /// Moves the open popup or panel at `index` to `child` at `position` in place (ADR 0073, #119), if the backend resizes it.
    /// Its popups are closed with it: they are opened again at its new origin when it is drawn. A window gets its new title and
    /// smallest size, and keeps its popups (ADR 0099). False when the backend cannot.
    fn resize_child(
        &mut self,
        index: usize,
        child: SurfaceDesc,
        position: (f32, f32),
        origin: (f32, f32),
        ident: &Arc<str>,
    ) -> bool {
        let id = self.open[index].id;
        let ident = ident.clone();
        let (kind, origin) = match self.open[index].kind {
            SurfaceKind::Popup { parent, .. } => {
                (SurfaceKind::Popup { parent, ident, position }, (origin.0 + position.0, origin.1 + position.1))
            }
            SurfaceKind::Panel { parent, .. } => (SurfaceKind::Panel { parent, ident, position }, position),
            SurfaceKind::Window { parent, .. } => {
                let origin = self.window_origin(&child.output, (child.width, child.height));
                (SurfaceKind::Window { parent, ident }, origin)
            }
            SurfaceKind::Bar | SurfaceKind::Host => return false,
        };
        if !self.backend.resize(id, &child) {
            return false;
        }
        if !kind.is_window() {
            self.remove_popups(id);
        }
        let open = &mut self.open[index];
        (open.kind, open.origin) = (kind, origin);
        open.desc = child;
        open.must_present = true;
        true
    }

    /// The size of the open surface at `index`: the one the backend has for its next frame, else the one it was drawn at.
    fn size_of(&self, index: usize) -> (f32, f32) {
        let open = &self.open[index];
        if !open.kind.is_window() {
            return (open.desc.width, open.desc.height);
        }
        self.backend.ready(open.id).unwrap_or((open.desc.width, open.desc.height))
    }

    /// The scale of `open` for its next frame: that of its desc, unless the compositor wants a window at another one.
    fn window_scale(&self, open: &Open) -> f32 {
        self.backend.window_scale(open.id).unwrap_or(open.desc.scale)
    }

    /// Where a window of `size` is taken to be on `output`, for the popups in it (ADR 0099): in the middle. A compositor tells
    /// no window its place, and places the popups itself.
    fn window_origin(&self, output: &str, size: (f32, f32)) -> (f32, f32) {
        self.outputs
            .get(output)
            .map_or((0.0, 0.0), |(width, height)| (((width - size.0) / 2.0).floor(), ((height - size.1) / 2.0).floor()))
    }

    /// The window `surface` has another size (ADR 0099): it is laid out in it and drawn, from its own nodes.
    fn resized(&mut self, surface: SurfaceId) {
        if let Some(open) = self.open.iter_mut().find(|open| open.id == surface) {
            open.must_present = true;
            self.moving.insert(open.bar);
        }
    }

    /// The compositor placed the popup `surface` at `position`, in its parent's coordinates (#119). The reported position and
    /// origin change; the popup is not opened again, and it is drawn again when its position moved.
    fn popup_placed(&mut self, surface: SurfaceId, position: (f32, f32)) {
        let Some(index) = self.open.iter().position(|open| open.id == surface) else {
            return;
        };
        let parent = match self.open[index].kind {
            SurfaceKind::Popup { parent, .. } => parent,
            _ => return,
        };
        let Some(parent_origin) = self.open.iter().find(|open| open.id == parent).map(|open| open.origin) else {
            return;
        };
        let open = &mut self.open[index];
        let moved = match &mut open.kind {
            SurfaceKind::Popup { position: at, .. } if *at != position => {
                *at = position;
                true
            }
            _ => false,
        };
        if moved {
            open.origin = (parent_origin.0 + position.0, parent_origin.1 + position.1);
            open.must_present = true;
            let bar = open.bar;
            self.due.insert(bar);
        }
    }

    /// The compositor dismissed the popup `surface` (#119): the popup and its open grabbing descendants are dismissed as a
    /// press outside dismisses them, the deepest first. A popup whose node is still there after the program handled that is
    /// closed and opened again at the next sync. A popup that is not open is ignored.
    fn popup_done(&mut self, surface: SurfaceId) {
        let Some(open) = self.open.iter().find(|open| open.id == surface) else {
            return;
        };
        if !matches!(open.kind, SurfaceKind::Popup { .. }) {
            return;
        }
        let bar = open.bar;
        let candidates: Vec<usize> = self
            .open
            .iter()
            .enumerate()
            .filter(|(_, open)| open.grabs() && self.ancestry(open.id).contains(&surface))
            .map(|(at, _)| at)
            .collect();
        self.dismiss(candidates);
        self.compositor_dismissed.push(surface);
        // While the dismissal is on its way the popup stays as it is; the commit that names it asks for the sync.
        self.due.insert(bar);
    }

    /// Presents the draw list `list` of the open surface at `index`, which was laid out by `pass` at `size` (#128). A list that
    /// is the list of the last frame, at the same size and scale, is not presented when the surface has no motion running and
    /// no move or resize asks for a commit (`must_present`): then the frame is logged as not presented, and the frame count, the
    /// cached frame and the damage are kept. Returns Some(true) when it was presented, Some(false) when it was skipped, and None
    /// when the backend did not take it: its bar gets another whole frame, or its error is sent, and the caller stops.
    fn present_drawn(&mut self, index: usize, drawn: &Drawn) -> Option<bool> {
        let open = &self.open[index];
        if open.kind == SurfaceKind::Host {
            return Some(false);
        }
        let pass = drawn.pass;
        let unchanged = !open.must_present && open.view.unchanged(drawn);
        let touched = open.view.touched();
        if unchanged {
            if let Some(log) = self.frame_log.as_mut() {
                log.drawn(&open.name, pass, false, touched, drawn.texture.name());
            }
            return Some(false);
        }
        let id = open.id;
        if self.answering && self.backend.ready(id).is_none() {
            // The surface shows this to the inspector now, and to the user with the next frame.
            let open = &mut self.open[index];
            open.frame = None;
            open.must_present = true;
            self.moving.insert(open.bar);
            return Some(false);
        }
        match present_timed(&mut self.backend, &mut self.frame_log, id, &drawn.list, &mut self.fonts) {
            Ok(true) => {
                if !std::mem::replace(&mut self.presented, true) {
                    self.out.push(ToProgram::Presented);
                }
                let open = &mut self.open[index];
                open.frames += 1;
                open.frame = None;
                open.must_present = false;
                if let Some(log) = self.frame_log.as_mut() {
                    log.drawn(&open.name, pass, true, touched, drawn.texture.name());
                }
                Some(true)
            }
            Ok(false) => {
                self.due.insert(self.open[index].bar);
                None
            }
            Err(e) => {
                self.fail(e);
                None
            }
        }
    }

    /// Lays out, paints and presents the popup at `index` from `node`, its surface's root, at `size` (#118). The popups
    /// below it are synced after it.
    fn draw_popup(&mut self, index: usize, node: Node, (width, height): (f32, f32)) {
        // A surface the backend is not ready to draw (a layer surface before its configure) is drawn on a later wake: its
        // bar stays due, which keeps the frame loop going (ADR 0073).
        if self.ready(index).is_none() {
            // The node was stepped by `begin_child`: it is given back, and drawn on the later wake.
            self.open[index].view.not_shown(node);
            self.due.insert(self.open[index].bar);
            return;
        }
        let open = &mut self.open[index];
        open.desc.width = width;
        open.desc.height = height;
        let scale = open.desc.scale;
        let margin = open.desc.popup.as_ref().map_or(0.0, |popup| popup.margin);
        let Some(drawn) =
            open.view.finish_child(node, (width, height, scale), margin, &mut self.fonts, &mut self.measure)
        else {
            self.fail(RenderError::EmptyFrame { width: width as u32, height: height as u32, scale });
            return;
        };
        let requests = popups_of(&drawn.node, self.open[index].view.motion(), width, height, true, false);
        let id = self.open[index].id;
        if self.present_drawn(index, &drawn).is_none() {
            self.open[index].view.not_shown(drawn.node);
            return;
        }
        note_duplicate_ids(&mut self.warned_ids, &self.open[index].name, &drawn.node);
        let open = &mut self.open[index];
        let (desc, origin) = (open.desc.clone(), open.origin);
        open.view.show(drawn);
        self.free_after_show(index);
        self.sync_popups(id, desc, origin, requests);
    }

    /// Frees the layer textures that are gone after the frame of the surface at `index` was shown: a frame that draws
    /// no layer leaves none behind (M7-05).
    fn free_after_show(&mut self, index: usize) {
        if self.open[index].view.texture() == TextureUse::None {
            self.backend.free_layers();
        }
    }

    /// Closes the popup `id` and the popups of it (#118).
    fn close_popup(&mut self, id: SurfaceId) {
        self.remove_popups(id);
        self.compositor_dismissed.retain(|dismissed| *dismissed != id);
        if let Some(at) = self.open.iter().position(|open| open.id == id) {
            self.lose_drag(at);
            let open = self.open.remove(at);
            self.backend.close(open.id);
            self.backend.free_layers();
            self.forget_surface(open.id, &open.name);
        }
    }

    /// Closes every popup and panel of `parent`, and their children (#118, #120).
    fn remove_popups(&mut self, parent: SurfaceId) {
        while let Some(at) = self.open.iter().position(|open| open.kind.child().is_some_and(|(p, _)| p == parent)) {
            let id = self.open[at].id;
            self.close_popup(id);
        }
    }

    /// One frame (ADR 0067). With a frame log (#126) the frame is timed, and its line is written after the timed part.
    pub(crate) fn frame(&mut self) {
        let Some(log) = self.frame_log.as_mut() else {
            return self.frame_body();
        };
        log.begin_frame();
        let t = self.now();
        let (wall, cpu) = (Instant::now(), thread_cpu_us());
        self.frame_body();
        let (wall_us, cpu_us) = (wall.elapsed().as_secs_f64() * 1e6, thread_cpu_us() - cpu);
        if self.frame_log.as_mut().is_some_and(|log| !log.finish_frame(t, wall_us, cpu_us)) {
            self.frame_log = None;
        }
    }

    /// The size of the open surface at `index` when it can be drawn: the backend is ready for it, or it has shown a frame and a
    /// question needs its state now (`catch_up`).
    fn ready(&self, index: usize) -> Option<(f32, f32)> {
        let open = &self.open[index];
        // A window that was kept across a reload has shown a frame of the last generation.
        let waits = self.answering && (open.view.root().is_some() || (open.kind.is_window() && open.frames > 0));
        self.backend_ready(open).or_else(|| waits.then_some((open.desc.width, open.desc.height)))
    }

    /// The size of the next frame of `open` when the backend can take one. A host has no frames, so it never waits.
    fn backend_ready(&self, open: &Open) -> Option<(f32, f32)> {
        if open.kind == SurfaceKind::Host {
            return Some(HOST_SIZE);
        }
        self.backend.ready(open.id)
    }

    /// Brings the surfaces that wait for the backend to the state of the last commit, so that an answer holds the nodes of the
    /// commit whose facts the program has (ADR 0078). They are laid out and painted, but presented only when the backend is
    /// ready: that may never be on an output that is off. A surface that has shown no frame yet is left out.
    fn catch_up(&mut self) {
        let waits =
            |open: &Open| (self.due.contains(&open.bar) || open.view.is_stale()) && self.backend_ready(open).is_none();
        if self.open.iter().any(waits) {
            self.answering = true;
            self.frame();
            self.answering = false;
        }
    }

    /// Draws each bar whose tree the program changed, with its popups and panels, and presents the frames (SPEC 10.4).
    /// A bar that is stale or runs a motion, and is not due, is drawn from its own nodes (`own_frames`, #143). The
    /// others are not touched. A new tree of a surface of this side: its large rasters are made on a worker when the
    /// backend has one (M7-12).
    fn new_view(&self) -> RenderTree {
        RenderTree::new(self.reduced_motion).with_worker(self.backend.rasters_on_worker())
    }

    /// What the bar, background or lock screen at `at` is drawn on. A lock screen is on opaque black: a compositor may draw a
    /// colour of its own behind it (niri a red), which a screen that fades out would show.
    fn ground(&self, at: usize) -> [u8; 4] {
        if self.open[at].is_background() || self.open[at].desc.anchor == Anchor::Lock {
            BACKGROUND
        } else {
            self.backend.bar_ground()
        }
    }

    fn frame_body(&mut self) {
        let now = self.now();
        let mut animating = false;
        let due = std::mem::take(&mut self.due);
        // Taken before anything is drawn: a bar that is put in from here on is meant for the next frame.
        let mut own = std::mem::take(&mut self.moving);
        for &bar in &due {
            let Some(at) = self.open.iter().position(|open| open.bar == bar) else {
                continue;
            };
            // A backend that cannot take a frame yet (ADR 0032) keeps the bar due for the next iteration.
            let Some((width, height)) = self.ready(at) else {
                self.due.insert(bar);
                continue;
            };
            let ground = self.ground(at);
            let open = &mut self.open[at];
            open.desc.width = width;
            open.desc.height = height;
            let scale = open.desc.scale;
            if !open.view.has_nodes() {
                continue;
            }
            // The last layout is reused only at the same size and scale (ADR 0064); a hot reload has no last layout.
            let Some(drawn) = open.view.frame((width, height, scale), now, &mut self.fonts, &mut self.measure, ground)
            else {
                // The surface is empty after scaling: the GPU cannot draw it (E0029), and the run ends (ADR 0063).
                let (width, height) = (width as u32, height as u32);
                self.fail(RenderError::EmptyFrame { width, height, scale });
                continue;
            };
            if self.present_drawn(at, &drawn).is_none() {
                // The backend did not take the frame: its nodes are kept, since the program does not hand them over again.
                self.open[at].view.not_shown(drawn.node);
                continue;
            }
            let open = &mut self.open[at];
            note_duplicate_ids(&mut self.warned_ids, &open.name, &drawn.node);
            let requests =
                popups_of(&drawn.node, open.view.motion(), width, height, true, open.kind == SurfaceKind::Host);
            let (id, origin, desc) = (open.id, open.origin, open.desc.clone());
            open.view.show(drawn);
            self.free_after_show(at);
            // The popups of the surface are drawn after it, whenever it is drawn (#118).
            self.sync_popups(id, desc, origin, requests);
            // The windows of the last generation that the tree does not have any more. A window that could not be drawn yet does
            // not say which windows are in it: the bar is due then, and drawn again.
            if !self.carried.is_empty() && !self.due.contains(&bar) {
                let root = self.open[at].name.clone();
                self.close_carried(|kept| kept.window.as_ref().is_some_and(|window| window.root == root));
            }
            self.release_nodes(bar);
            // Its popups and panels have their own motion (#125).
            animating |= self.bar_running(bar);
        }
        // The bars that moved or were restyled without the program (#143), unless they were drawn above.
        own.extend(self.open.iter().filter(|open| open.view.is_stale()).map(|open| open.bar));
        for bar in own {
            if !due.contains(&bar) {
                animating |= self.own_frames(bar, now);
            }
        }
        // A paced backend answers each frame with a callback (`frame_callback`): no timer is needed (ADR 0032).
        if animating && !self.backend.paces_frames() {
            self.out.push(ToProgram::NextFrame);
        }
        for open in &self.open {
            let wants = open.view.take_wants();
            if !wants.is_empty() {
                self.out.push(ToProgram::Pictures(wants));
            }
        }
        // A window that was kept across a reload can be out of sight, and then takes no frame until it is seen again.
        let has_shown = |open: &Open| open.view.root().is_some() || (open.kind.is_window() && open.frames > 0);
        let shown = self.committed > 0 && self.open.iter().all(has_shown);
        if shown && !std::mem::replace(&mut self.all_shown, true) {
            self.out.push(ToProgram::AllShown);
        }
    }

    /// Draws the surface of `bar` from its own nodes, without the program (#143): its bar when it is stale, resized,
    /// must present or runs a motion, and its popups and panels, which are synced from its tree. A bar that is not
    /// drawn lets the runs of its children advance, or rests. A surface the backend is not ready for is drawn on a
    /// later wake. Returns whether a run of the bar goes on.
    fn own_frames(&mut self, bar: BarId, now: i64) -> bool {
        let Some(at) = self.open.iter().position(|open| open.bar == bar) else {
            return false;
        };
        let Some((width, height)) = self.ready(at) else {
            self.moving.insert(bar);
            return false;
        };
        if !self.open[at].view.has_nodes() {
            // There are no nodes to draw from before the first commit of the bar's tree.
            return false;
        }
        let counts = self.bar_counts(bar);
        let open = &self.open[at];
        let resized = (width, height) != (open.desc.width, open.desc.height);
        let reason = if open.view.is_stale() || open.must_present || resized {
            Some(Reason::Restyle)
        } else if open.view.is_running() {
            Some(Reason::Motion)
        } else if open.view.ticking() {
            Some(Reason::Time)
        } else {
            None
        };
        match reason {
            Some(reason) => {
                let ground = self.ground(at);
                let open = &mut self.open[at];
                open.desc.width = width;
                open.desc.height = height;
                let scale = open.desc.scale;
                let drawn = open.view.own_frame(
                    reason,
                    (width, height, scale),
                    now,
                    &mut self.fonts,
                    &mut self.measure,
                    ground,
                );
                let Some(drawn) = drawn else {
                    // The surface is empty after scaling (E0029), or it is kept (`not_shown`) when only that failed.
                    if !self.open[at].view.has_nodes() {
                        return false;
                    }
                    self.fail(RenderError::EmptyFrame { width: width as u32, height: height as u32, scale });
                    return self.bar_running(bar);
                };
                if self.present_drawn(at, &drawn).is_none() {
                    self.open[at].view.not_shown(drawn.node);
                    return self.bar_running(bar);
                }
                self.open[at].view.show(drawn);
                self.free_after_show(at);
            }
            None if self.open[at].view.motion().has_child_runs() => {
                let open = &mut self.open[at];
                let size = (width, height, open.desc.scale);
                open.view.advance_unseen(size, now, &mut self.fonts, &mut self.measure);
            }
            None => self.open[at].view.rest(),
        }
        let open = &self.open[at];
        let (id, desc, origin) = (open.id, open.desc.clone(), open.origin);
        let requests = open.view.root().map_or_else(Vec::new, |root| {
            popups_of(root, open.view.motion(), desc.width, desc.height, false, open.kind == SurfaceKind::Host)
        });
        self.sync_popups(id, desc, origin, requests);
        // The program drops the facts of the nodes that left when a ghost went or a popup closed (#142).
        if self.bar_counts(bar) != counts {
            self.release_nodes(bar);
        }
        self.bar_running(bar)
    }

    /// The part of `area`, the output's rectangle, that the surfaces of `output` leave free for a panel (#181, ADR 0073).
    /// A bar takes its height at its edge. A panel with a positive exclusive zone takes it at its edge when it is placed at
    /// the centre of one edge (`TopCenter`, `BottomCenter`) or the middle of a side (`MiddleLeft`, `MiddleRight`), as
    /// layer-shell defines it; the other places reserve nothing. `own` is the panel being placed, which does not count.
    fn free_area(&self, output: &str, area: Bounds, own: (SurfaceId, &Arc<str>)) -> Bounds {
        let mut free = area;
        for open in self.open.iter().filter(|open| open.desc.output == output) {
            if open.kind.child() == Some(own) {
                continue;
            }
            match (open.kind.child(), &open.desc.panel) {
                (None, _) if open.desc.is_bar() => match open.desc.anchor {
                    Anchor::Top => {
                        free.y += open.desc.height;
                        free.h -= open.desc.height;
                    }
                    Anchor::Bottom => free.h -= open.desc.height,
                    Anchor::All | Anchor::Nowhere | Anchor::Lock => {}
                },
                (Some(_), Some(panel)) if panel.exclusive_zone > 0.0 => {
                    let zone = panel.exclusive_zone;
                    match panel.position {
                        crate::Position::TopCenter => {
                            free.y += zone;
                            free.h -= zone;
                        }
                        crate::Position::BottomCenter => free.h -= zone,
                        crate::Position::MiddleLeft => {
                            free.x += zone;
                            free.w -= zone;
                        }
                        crate::Position::MiddleRight => free.w -= zone,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        free
    }

    /// Whether a surface shows a shader that reads the time after its last frame (M7-07, ADR 0079).
    pub(crate) fn ticking(&self) -> bool {
        self.open.iter().any(|open| open.view.ticking())
    }

    /// Whether a surface of `bar` runs a motion after the last frame of it.
    fn bar_running(&self, bar: BarId) -> bool {
        self.open.iter().any(|open| open.bar == bar && (open.view.motion().is_animating() || open.view.ticking()))
    }

    /// The ghosts of the surfaces of `bar`, and the number of them: a change of either means that nodes may have left
    /// (#143).
    fn bar_counts(&self, bar: BarId) -> (usize, usize) {
        self.open
            .iter()
            .filter(|open| open.bar == bar)
            .fold((0, 0), |(ghosts, surfaces), open| (ghosts + open.view.motion().ghosts(), surfaces + 1))
    }
}

/// The ident and the app id of each window in `requests`.
fn window_idents(requests: &[PopupRequest]) -> Vec<(Arc<str>, String)> {
    requests
        .iter()
        .filter_map(|request| match &request.data.kind {
            Kind::Window { app_id, .. } => Some((request.ident.clone(), app_id.clone())),
            _ => None,
        })
        .collect()
}

/// The place of a popup, a panel or a window with `data` at `anchor`, laid out at `size`, in the coordinates of its parent
/// or of its output (`areas`, #118, #120), and what the surface shows as (`Place`).
fn place_child(
    data: &NodeData,
    anchor: Bounds,
    (width, height): (f32, f32),
    areas: (Bounds, Bounds),
) -> ((f32, f32), Place) {
    match data.kind {
        Kind::Popup { placement, align, offset } => {
            let at = positioner::place(anchor, (width, height), placement, align, offset, areas.0);
            let grab = data.handlers.dismiss;
            let margin = popup_margin(&data.look);
            (at, Place::Popup { grab, anchor, placement, align, offset, margin })
        }
        Kind::Panel { position, margin, keyboard, exclusive_zone, click_through } => {
            let at = positioner::place_panel(position, margin, (width, height), areas.1);
            let panel = PanelDesc {
                position,
                margin,
                keyboard,
                exclusive_zone,
                click_through,
                width: data.look.length("width"),
                height: data.look.length("height"),
            };
            (at, Place::Panel(panel))
        }
        Kind::Window { ref title, ref app_id, min } => {
            ((0.0, 0.0), Place::Window(WindowDesc { title: title.clone(), app_id: app_id.clone(), min }))
        }
        _ => unreachable!("a popup request is a popup, a panel or a window node"),
    }
}

/// A popup of a laid-out surface (#118): its ident, its anchor (the painted bounds of its nearest ancestor that is not
/// a component), and its data. Its node, the root of its own surface, is there when the program handed the tree over; a
/// surface drawn without the program asks for its popups without nodes (#143). `exit` is set when the popup or a node
/// above it leaves.
pub(crate) struct PopupRequest {
    ident: Arc<str>,
    anchor: Bounds,
    data: Arc<NodeData>,
    node: Option<Node>,
    exit: Option<Exit>,
}

/// The part of a popup desc that decides whether an open popup is kept (#119): everything but the anchor (see
/// `sync_popups`). The margin is in it: a margin that changes resizes the surface (ADR 0083, point 2).
fn popup_key(popup: &PopupDesc) -> (SurfaceId, f32, f32, bool, Placement, Align, f32, f32) {
    (popup.parent, popup.x, popup.y, popup.grab, popup.placement, popup.align, popup.offset, popup.margin)
}

/// The margin of a popup's surface (ADR 0083, point 2): the largest `margin` of the effects of its root, in any of its
/// states (its own props and each modifier block), rounded up to whole pixels. 0 without an effect. A running or
/// leaving effect is one of these, so the surface keeps its size while the popup opens, hovers and closes.
fn popup_margin(look: &crate::look::Look) -> f32 {
    let margin = |props: &[(&'static str, crate::look::Plain)]| crate::paint::effect_margin(props);
    let own = margin(&look.props);
    let blocks = look.blocks.iter().map(|(_, props)| margin(props));
    own.max(blocks.fold(0.0, f32::max)).ceil()
}

/// The popups of a laid-out surface of `width` x `height`, in tree order. `with_nodes` asks for their nodes too: the
/// program path sends them, a surface drawn without the program does not (#143). The root is the surface itself, but not in a host
/// (`in_host`): there it may be a window (ADR 0099).
fn popups_of(
    node: &Node,
    motion: &Motion,
    width: f32,
    height: f32,
    with_nodes: bool,
    in_host: bool,
) -> Vec<PopupRequest> {
    let mut out = Vec::new();
    let surface = Bounds { x: 0.0, y: 0.0, w: width, h: height };
    popups_in(node, motion, None, surface, !in_host, node.exiting, with_nodes, &mut out);
    out
}

/// The popups below `node` (#118), appended to `out`. A popup is not walked into: its content is its own surface. `anchor`
/// is the painted bounds of the nearest ancestor that is not a component, or `surface` when there is none. `root` is true
/// for the root of the surface, which is never a popup request. A popup below a leaving node is leaving too (`exiting`): the
/// ghost may be the component that builds it (#125).
fn popups_in(
    node: &Node,
    motion: &Motion,
    anchor: Option<Bounds>,
    surface: Bounds,
    root: bool,
    exiting: bool,
    with_nodes: bool,
    out: &mut Vec<PopupRequest>,
) {
    let exiting = exiting || node.exiting;
    if node.data.kind.is_own_surface() && !root {
        let exit = exiting.then(|| Exit::of(node, motion));
        let child = with_nodes.then(|| {
            let mut child = node.clone();
            child.exiting = exiting;
            child
        });
        let anchor = anchor.unwrap_or(surface);
        out.push(PopupRequest { ident: node.ident.clone(), anchor, data: Arc::clone(&node.data), node: child, exit });
        return;
    }
    let below = match node.data.kind {
        Kind::Component { .. } => anchor,
        _ => Some(node.painted),
    };
    for child in &node.children {
        popups_in(child, motion, below, surface, false, exiting, with_nodes, out);
    }
}

/// The frame of the last list of an open surface, drawn now if it was not drawn yet. None if the surface has no list.
pub(crate) fn frame_of<'o>(open: &'o mut Open, fonts: &mut FontSystem) -> Result<Option<&'o Frame>, RenderError> {
    if open.frame.is_none() {
        let Some(list) = open.view.list() else {
            return Ok(None);
        };
        open.frame = Some(kachel_render::render(list, fonts)?);
    }
    Ok(open.frame.as_ref())
}
