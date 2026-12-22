//! The surfaces of a shell (SPEC 10.4, 10.6, ADR 0030). The runtime queues the surfaces that the program opens and closes; this
//! module takes them, builds their trees (`Tree`), and runs the frame model: each iteration of the loop handles the events,
//! then lays out and renders the surfaces with damage and presents them on a backend. A surface without damage is not laid
//! out or rendered, so an idle shell renders nothing.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use kachel_ir::{Anchor, FnId, Owned, Panic, Program, Runtime, SurfaceEvent, SurfaceRequest};
use kachel_render::{font_system, DrawList, FontSystem, Frame, Measure, RenderError};
use serde_json::{json, Value as Json};

use crate::facts::Facts;
use crate::frame_log::{thread_cpu_us, FrameLog};
use crate::inspect::{can_dismiss, grabs, CarriedWait, Inspector, KeyPress};
use crate::motion::FRAME_MS;
use crate::positioner;
use crate::reload::{CarriedSurface, Carry, Check, Reload, QUIET_MS};
use crate::render_tree::{Drawn, Exit, Reason, RenderTree};
use crate::{
    popup_size, same_popup_size, scene, Align, Bounds, Keyboard, Kind, Node, NodeData, Placement, Position, Tree,
};

/// The background of a surface: opaque black, as `kachel render` paints it by default.
const BACKGROUND: [u8; 4] = [0, 0, 0, 0xff];

/// A surface in its backend: an id the backend gives it when it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SurfaceId(pub u64);

/// What a backend needs to open a surface: its output, its anchor, and its logical size and scale (the size of the output's
/// width, and the height of the bar).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceDesc {
    pub output: String,
    pub anchor: Anchor,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// The popup this surface shows, or None for a bar (#118).
    pub popup: Option<PopupDesc>,
    /// The panel this surface shows, or None (#120).
    pub panel: Option<PanelDesc>,
}

/// Where a popup surface sits (#118): its parent surface, and the top left corner of the popup in the parent's coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PopupDesc {
    pub parent: SurfaceId,
    pub x: f32,
    pub y: f32,
    /// Whether the popup grabs the pointer and the keyboard: it has an `on_dismiss` (#118). Wayland uses it in M5-12.
    pub grab: bool,
    /// The rectangle of the anchor, in the parent's coordinates: the input of the positioner (#119, ADR 0072 point 3).
    pub anchor: Bounds,
    pub placement: Placement,
    pub align: Align,
    pub offset: f32,
}

/// Where a panel surface sits and how it is shown (#120): its place on the output, its margin, its keyboard mode and the
/// space it reserves. `width` and `height` are the props when they are set. Wayland uses it in part B of M5-13.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelDesc {
    pub position: Position,
    pub margin: f32,
    pub keyboard: Keyboard,
    pub exclusive_zone: f32,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

/// What an open surface is (#118, #120): a bar of an output, a popup of another surface, or a panel of another surface, with
/// the ident of its node. A popup's position is in its parent's coordinates, a panel's in its output's.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SurfaceKind {
    Bar,
    Popup { parent: SurfaceId, ident: Arc<str>, position: (f32, f32) },
    Panel { parent: SurfaceId, ident: Arc<str>, position: (f32, f32) },
}

impl SurfaceKind {
    /// The parent and the ident of a popup or a panel; None for a bar.
    pub(crate) fn child(&self) -> Option<(SurfaceId, &Arc<str>)> {
        match self {
            SurfaceKind::Bar => None,
            SurfaceKind::Popup { parent, ident, .. } | SurfaceKind::Panel { parent, ident, .. } => {
                Some((*parent, ident))
            }
        }
    }

    /// The position of a popup or a panel; None for a bar.
    pub(crate) fn position(&self) -> Option<(f32, f32)> {
        match self {
            SurfaceKind::Bar => None,
            SurfaceKind::Popup { position, .. } | SurfaceKind::Panel { position, .. } => Some(*position),
        }
    }
}

/// How a popup or a panel node is shown, as the sync decides it (#118, #120).
enum Shown {
    /// A popup, which grabs when it has an `on_dismiss`, and the inputs of its positioner (#119).
    Popup {
        grab: bool,
        anchor: Bounds,
        placement: Placement,
        align: Align,
        offset: f32,
    },
    Panel(PanelDesc),
}

/// The desc of the surface of a popup or a panel `shown` of `parent` at `position` with `width` and `height` (#118, #120). The
/// output and the scale are those of the parent.
fn child_desc(
    desc: &SurfaceDesc,
    parent: SurfaceId,
    (x, y): (f32, f32),
    (width, height): (f32, f32),
    shown: &Shown,
) -> SurfaceDesc {
    SurfaceDesc {
        output: desc.output.clone(),
        anchor: desc.anchor,
        width,
        height,
        scale: desc.scale,
        popup: shown.popup(parent, (x, y)),
        panel: shown.panel(),
    }
}

impl Shown {
    /// The popup description of the surface, in its parent's coordinates at `position`; None for a panel.
    fn popup(&self, parent: SurfaceId, (x, y): (f32, f32)) -> Option<PopupDesc> {
        match self {
            Shown::Popup { grab, anchor, placement, align, offset } => Some(PopupDesc {
                parent,
                x,
                y,
                grab: *grab,
                anchor: *anchor,
                placement: *placement,
                align: *align,
                offset: *offset,
            }),
            Shown::Panel(_) => None,
        }
    }

    /// The panel description of the surface; None for a popup.
    fn panel(&self) -> Option<PanelDesc> {
        match self {
            Shown::Popup { .. } => None,
            Shown::Panel(desc) => Some(desc.clone()),
        }
    }

    /// The word the warning of a refused surface names it with (W0014).
    fn kind_name(&self) -> &'static str {
        match self {
            Shown::Popup { .. } => "popup",
            Shown::Panel(_) => "panel",
        }
    }
}

/// A pointer action on a surface (SPEC 11.4): the `action` of a `pointer` request and of `BackendEvent::Pointer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerAction {
    /// The pointer moved onto the surface or over it: the hover follows it.
    Move,
    /// The left button was pressed: the node under the pointer becomes pressed.
    Down,
    /// The left button was released: over the pressed node, its `on_click` runs.
    Up,
    /// The pointer left the surface: nothing is hovered or pressed.
    Leave,
}

/// What a backend reports between two iterations of the loop, in order (ADR 0032). The shell applies it.
#[derive(Debug)]
pub enum BackendEvent {
    /// The outputs are now these, by name, as niri describes them.
    Outputs(BTreeMap<String, niri_ipc::Output>),
    /// The pointer did `action` at (x, y), in logical pixels of the surface (SPEC 11.4). `x` and `y` are not used by
    /// `Leave`. The shell feeds it into the same session entry points as a `pointer` request.
    Pointer { surface: SurfaceId, action: PointerAction, x: f32, y: f32 },
    /// A frame callback of the surface arrived: the compositor is ready for its next frame (ADR 0032). Only a backend that
    /// `paces_frames` reports these.
    Frame(SurfaceId),
    /// A key was pressed while `surface` had the keyboard focus (#116, ADR 0071): `name` is the xkb keysym name (`Escape`,
    /// `Down`, `a`), `text` what the key produces (empty if none), and the modifiers. The shell delivers it as a `key`
    /// request does. Releases and repeats are not reported.
    Key { surface: SurfaceId, name: String, text: String, ctrl: bool, alt: bool, shift: bool, super_: bool },
    /// The compositor placed the popup `surface` at (x, y), in its parent's coordinates (#119, ADR 0072 point 6). The shell
    /// reports that position from now on; the popup is not opened again.
    PopupPlaced { surface: SurfaceId, x: f32, y: f32 },
    /// The compositor dismissed the popup `surface`: an outside click on another client's surface, or a press the compositor
    /// took for its grab (#119). The shell runs the dismissal of the popup as a press outside does (ADR 0072 point 9).
    PopupDone(SurfaceId),
    /// The keyboard focus is now on `surface` (one of the shell's surfaces), or on None when it is on no surface of the shell
    /// (#125, ADR 0073). The shell applies only the last one of a batch, after the other events of the batch.
    Focus(Option<SurfaceId>),
}

/// Where the surfaces are presented (SPEC 10.4, ADR 0030): offscreen for `kachel run --headless`; the Wayland backend
/// presents them as layer-shell surfaces (ADR 0032).
pub trait SurfaceBackend {
    /// Called once before `main`, with the runtime. A backend that waits on the display inserts its source here and gives
    /// the outputs it knows; the run is then kept alive by it (ADR 0032).
    fn start(&mut self, _runtime: &mut Runtime<'_>) {}
    /// Opens a surface and returns its id. An error is shown and the surface is not opened.
    fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String>;
    /// The scale a surface is rendered at, for the scale its output asks for. The default is the scale itself; a display
    /// whose buffers have whole-number scales renders at the next whole number (ADR 0032).
    fn render_scale(&self, scale: f32) -> f32 {
        scale
    }
    /// Closes a surface: it is not presented again.
    fn close(&mut self, id: SurfaceId);
    /// Moves an open surface to `desc` in place, if the backend can (ADR 0073): a panel's place, size or margin on Wayland, a
    /// popup's anchor and placement (#119).
    /// False when it cannot; the shell then closes the surface and opens it again. The surface is drawn again after it.
    fn resize(&mut self, _id: SurfaceId, _desc: &SurfaceDesc) -> bool {
        false
    }
    /// The logical size of the next frame of the surface, if the backend can take one now. A surface that is not ready
    /// keeps its damage until it is (a Wayland surface is ready once it is configured and its last frame was shown).
    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)>;
    /// Presents what the surface paints: its draw list, at the surface's size in pixels (its logical size times the
    /// scale). A backend draws it on the GPU, or counts it (`Headless`). Ok(false) when
    /// the surface could not take the frame now (the damage stays, the frame is not counted); an error is the first one
    /// of the shell, and the surface then gets no frame.
    fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError>;
    /// What happened in the backend since the last call.
    fn take_events(&mut self) -> Vec<BackendEvent> {
        Vec::new()
    }
    /// Whether the backend paces the frames of an animation with its own callbacks (`BackendEvent::Frame`, ADR 0032). Such
    /// a backend gets no timer for the next frame: a callback damages the animating surface instead.
    fn paces_frames(&self) -> bool {
        false
    }
}

/// The backend of a run without a display (`kachel run` with no `$WAYLAND_DISPLAY`, ADR 0032): no bar can be shown. Each
/// `shell.bar` is refused with E0016, and the run goes on without the bar.
pub struct NoDisplay;

impl SurfaceBackend for NoDisplay {
    fn open(&mut self, _desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        Err("there is no Wayland display (WAYLAND_DISPLAY is not set): the bar is not opened; \
             `kachel run` shows bars on $WAYLAND_DISPLAY, `--headless` renders them offscreen"
            .into())
    }

    fn close(&mut self, _id: SurfaceId) {}

    fn ready(&self, _id: SurfaceId) -> Option<(f32, f32)> {
        None
    }

    fn present(&mut self, _id: SurfaceId, _list: &DrawList, _fonts: &mut FontSystem) -> Result<bool, RenderError> {
        Ok(true)
    }
}

/// The headless backend: the surfaces are rendered and kept offscreen. It counts the frames it is given per surface.
#[derive(Default)]
pub struct Headless {
    next: u64,
    sizes: HashMap<SurfaceId, (f32, f32)>,
    presented: HashMap<SurfaceId, u64>,
}

impl Headless {
    /// The number of frames presented on the surface `id`.
    pub fn presented(&self, id: SurfaceId) -> u64 {
        self.presented.get(&id).copied().unwrap_or(0)
    }
}

impl SurfaceBackend for Headless {
    fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        self.next += 1;
        let id = SurfaceId(self.next);
        self.sizes.insert(id, (desc.width, desc.height));
        Ok(id)
    }

    fn close(&mut self, id: SurfaceId) {
        self.sizes.remove(&id);
        self.presented.remove(&id);
    }

    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
        self.sizes.get(&id).copied()
    }

    fn present(&mut self, id: SurfaceId, _list: &DrawList, _fonts: &mut FontSystem) -> Result<bool, RenderError> {
        *self.presented.entry(id).or_insert(0) += 1;
        Ok(true)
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

/// An open surface of the shell: its id in the runtime and in the backend, its scope in the tree, what it was opened with,
/// its frames so far, and its last frame.
pub(crate) struct Open {
    pub(crate) request: u64,
    pub(crate) scope: usize,
    pub(crate) id: SurfaceId,
    pub(crate) desc: SurfaceDesc,
    /// A bar, or a popup of its parent (#118).
    pub(crate) kind: SurfaceKind,
    /// The name of the surface in the inspector: `bar-OUTPUT`, or `popup-N` counted from 1 per run (#118).
    pub(crate) name: String,
    /// Where the surface sits on its output, in logical pixels: a bar at its anchor, a popup at its parent's origin plus its
    /// position.
    pub(crate) origin: (f32, f32),
    pub(crate) frames: u64,
    /// The frame of the last render, drawn on demand (a screenshot, a snapshot) and cleared when a new list arrives.
    pub(crate) frame: Option<Frame>,
    /// The render tree of the surface: its last nodes and draw list, its layout, pointer, focus and motion (ADR 0078).
    pub(crate) view: RenderTree,
    /// The surface is presented on its next draw even when its draw list did not change (#128): it was moved or resized in
    /// place, and the compositor then waits for a commit. A present that the backend took clears it.
    pub(crate) must_present: bool,
}

/// One open surface as the snapshot of a run shows it (ADR 0030): its output, the number of frames rendered for it, its scene
/// (as `kachel render` writes it, with `frames`), and its last frame.
pub struct SurfaceView<'v> {
    pub output: &'v str,
    pub frames: u64,
    pub scene: Json,
    pub frame: &'v Frame,
}

/// The shell of a run: the tree of its surfaces, the surfaces that are open, and the backend they are presented on.
pub struct Shell<'s, 'a, B: SurfaceBackend> {
    pub(crate) tree: Tree<'s, 'a>,
    backend: B,
    pub(crate) fonts: FontSystem,
    /// The text measurements of the layouts (ADR 0064). One per shell: a hot reload builds a new shell, so it starts empty.
    pub(crate) measure: Measure,
    pub(crate) open: Vec<Open>,
    /// The socket the inspector opens at the first surface, until it is open, and whether it holds the fake clock (ADR 0031).
    pub(crate) inspect_path: Option<(PathBuf, bool)>,
    /// The inspector, once its socket is open.
    pub(crate) inspector: Option<Inspector>,
    /// The `wait`s of the inspector that wait for the shell to become idle, on a real clock (#122).
    pub(crate) parked: Vec<crate::inspect::Parked>,
    /// Set on a resumed inspector until each surface of this generation has its first frame (#122): until then it answers
    /// nothing, so a `tree` right after a reload shows the new surfaces.
    pub(crate) awaits_first_frame: bool,
    /// Gets the panics of the handlers of the inspector as they happen (ADR 0031).
    pub(crate) reporter: Option<Reporter>,
    /// The surfaces the backend refused to open (E0016).
    refused: usize,
    /// The hot reload of the shell (ADR 0034).
    pub(crate) reload: Reload,
    /// The surfaces of the last generation that this one may reuse; the ones it does not reopen are closed after its first
    /// pass over the loop (ADR 0034).
    carried: Vec<CarriedSurface>,
    /// Set by the frame clock (ADR 0067) when the frame requested for the transitions is due; the next frame then renders
    /// the surfaces whose transitions run.
    pub(crate) frame_due: Rc<Cell<bool>>,
    /// The memory release (ADR 0058): called when `run` has started `main`, and after the first frame that is presented.
    /// Set by `after_main_starts`.
    release_memory: Option<Box<dyn FnMut()>>,
    /// A frame was presented on the backend.
    frame_presented: bool,
    /// The release after the first presented frame has run (it runs once).
    released_after_frame: bool,
    /// The first render that the GPU could not draw (E0028). Its surfaces get no frame.
    render_error: Option<kachel_render::RenderError>,
    /// The popups opened so far in this run, for their names (#118).
    popups_opened: u64,
    /// The panels opened so far in this run, for their names (#120).
    panels_opened: u64,
    /// The popups a backend refused, by parent and ident: they are not tried again while their node is there (#118). The
    /// entries of a parent are dropped when it closes (`forget_surface`, #127).
    skipped_popups: Vec<(SurfaceId, Arc<str>)>,
    /// The W0015 duplicate ids printed so far, by surface name and id (#121). The entries of a surface are dropped when it
    /// closes, so a surface opened again is warned about again (`forget_surface`, #127).
    warned_ids: Vec<(String, String)>,
    /// The facts of the nodes of each scope (ADR 0078, #142), by scope: a bar and its popups and panels share one. A frame
    /// merges the facts of its tree before it is shown; `retain_facts` drops those of the nodes that are gone.
    facts: HashMap<usize, Facts>,
    /// The revision of the tree (#121): it starts at 1 and counts the changes the inspector can see (see `sync_revision`).
    pub(crate) revision: u64,
    /// The hash of the tree structure the revision was last synced with (`shape_hash`). `None` before the first request.
    pub(crate) revision_seen: Option<u64>,
    /// The popups the compositor dismissed (`BackendEvent::PopupDone`) whose node is still requested: the next sync closes
    /// and opens them again (#119).
    compositor_dismissed: Vec<SurfaceId>,
    /// The surface that has the keyboard focus, as the last `BackendEvent::Focus` said (#125), or None.
    focused: Option<SurfaceId>,
    /// Reduce Motion (#124): given to the `Motion` of each surface the shell opens. Set by `set_reduced_motion`, read once
    /// from the environment by the caller (`motion::reduced_from_env`).
    reduced_motion: bool,
    /// The frame log of the run (#126), set by `log_frames`. None: no frame is timed.
    frame_log: Option<FrameLog>,
    /// The scopes whose surfaces run a motion, and are drawn from their own nodes when no program frame is due (#143).
    moving: BTreeSet<usize>,
}

/// A function that is given the panics of the inspector's requests.
pub(crate) type Reporter = Box<dyn FnMut(&Panic)>;

impl<'s, 'a, B: SurfaceBackend> Shell<'s, 'a, B> {
    /// Sets Reduce Motion (#124) for the surfaces opened from now on. The caller reads it once (`motion::reduced_from_env`).
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
    }

    /// Writes the frame log (`KACHEL_FRAME_LOG`, #126) to the file at `path`: one line per frame that presents a surface. A
    /// file that cannot be opened prints W0016 and the run goes on without the log.
    pub fn log_frames(&mut self, path: &Path) {
        self.frame_log = FrameLog::open(path);
    }

    /// A shell of `program` on `runtime`, presented on `backend`. The runtime takes the surfaces of `shell.bar` from now on.
    pub fn new(runtime: &'s mut Runtime<'a>, program: &'a Program, backend: B) -> Self {
        runtime.enable_surfaces();
        Shell {
            tree: Tree::new(runtime, program),
            backend,
            fonts: font_system(),
            measure: Measure::default(),
            open: Vec::new(),
            inspect_path: None,
            inspector: None,
            parked: Vec::new(),
            awaits_first_frame: false,
            reporter: None,
            refused: 0,
            reload: Reload::new(),
            carried: Vec::new(),
            release_memory: None,
            frame_presented: false,
            released_after_frame: false,
            render_error: None,
            reduced_motion: false,
            frame_log: None,
            moving: BTreeSet::new(),
            frame_due: Rc::new(Cell::new(false)),
            popups_opened: 0,
            panels_opened: 0,
            skipped_popups: Vec::new(),
            warned_ids: Vec::new(),
            facts: HashMap::new(),
            revision: 1,
            revision_seen: None,
            compositor_dismissed: Vec::new(),
            focused: None,
        }
    }

    /// The first error of the renderer, if a frame could not be drawn: the surfaces then show no frame.
    pub fn render_error(&self) -> Option<&kachel_render::RenderError> {
        self.render_error.as_ref()
    }

    /// Makes the shell hot-reloadable (ADR 0034): its project directory is watched from the first surface on, and `check`
    /// runs when the edits have settled. With `json`, the diagnostics of a failed reload are printed as JSON.
    pub fn hot_reload(&mut self, project: PathBuf, json: bool, check: Check) {
        self.reload.watch = Some(project);
        self.reload.json = json;
        self.reload.check = Some(check);
    }

    /// The program of a successful reload, if one ran. The driver runs it in the next generation (ADR 0034).
    pub fn take_reloaded(&mut self) -> Option<Program> {
        self.reload.reloaded.take()
    }

    /// Starts the shell as the next generation of a reloaded program: its generation and the states it keeps (ADR 0034).
    pub fn resume(&mut self, mut carry: Carry) {
        self.reload.generation = carry.generation;
        self.reload.started = carry.started;
        self.reload.ms = carry.ms;
        self.reload.compiled = carry.compiled;
        self.tree.adopt(carry.states);
        self.carried = carry.surfaces;
        self.revision = carry.revision + 1;
        // The inspector lives across the reload (#122): its listener is watched before `main` runs, so the socket never
        // goes away, and a connection made in the gap waits for this generation.
        if let Some(mut inspector) = carry.inspector.take() {
            let waits = std::mem::take(&mut inspector.waits);
            match Inspector::adopt(inspector, self.tree.runtime()) {
                Ok(adopted) => {
                    self.inspector = Some(adopted);
                    self.awaits_first_frame = true;
                    let now = self.tree.runtime().frame_time_ms();
                    self.parked = waits.into_iter().map(|wait| wait.adopt(now)).collect();
                    if !self.parked.is_empty() {
                        self.tree.runtime().wake_for_wait(FRAME_MS);
                    }
                }
                Err(message) => kachel_ir::logged_eprintln!("error[E0015]: {message}"),
            }
        }
    }

    /// The backend, and what the next generation of the program keeps: the generation, the states (ADR 0034), and the times
    /// of the reloads (ADR 0053, point 2).
    pub fn into_parts(mut self) -> (B, Carry) {
        let mut surfaces = self.carried;
        surfaces.extend(self.open.iter().map(|open| CarriedSurface {
            id: open.id,
            desc: open.desc.clone(),
            frames: open.frames,
        }));
        let now = self.tree.runtime().frame_time_ms();
        let waits: Vec<CarriedWait> =
            std::mem::take(&mut self.parked).into_iter().map(|wait| wait.carry(now)).collect();
        let inspector = self.inspector.take().map(|inspector| inspector.into_carry(waits));
        let carry = Carry {
            generation: self.reload.generation,
            states: self.tree.carry_out(),
            surfaces,
            started: self.reload.started,
            ms: self.reload.ms,
            compiled: self.reload.compiled,
            inspector,
            revision: self.revision,
        };
        (self.backend, carry)
    }

    /// The number of surfaces the backend refused to open (each was reported as E0016).
    pub fn refused(&self) -> usize {
        self.refused
    }

    /// Opens the inspector socket at `path` when the program opens its first surface (ADR 0031). The socket is removed when
    /// the shell is dropped. With `hold_clock`, a fake clock moves only with `clock.advance`.
    pub fn inspect_at(&mut self, path: PathBuf, hold_clock: bool) {
        self.inspect_path = Some((path, hold_clock));
    }

    /// Calls `report` for each panic of an inspector request (a handler), as it happens (ADR 0031).
    pub fn report_panics(&mut self, report: impl FnMut(&Panic) + 'static) {
        self.reporter = Some(Box::new(report));
    }

    /// Installs the memory release (ADR 0058): `f` runs once when `run` has started `main`, before its loop, and once more
    /// after the first frame that is presented. Never more often.
    pub fn after_main_starts(&mut self, f: impl FnMut() + 'static) {
        self.release_memory = Some(Box::new(f));
    }

    /// Runs `main` and then the loop until nothing is pending (SPEC 7): the events are handled, the trees of the surfaces are
    /// settled, and the surfaces with damage are rendered, in each iteration (SPEC 10.4). Returns the panics of the callbacks
    /// and of the components, in order. A panic of `main` ends the run, and so does the first frame the GPU cannot draw
    /// (`render_error`).
    pub fn run(&mut self, main: FnId) -> Result<Vec<Panic>, Panic> {
        self.backend.start(self.tree.runtime());
        self.tree.runtime().start_main(main)?;
        if let Some(release) = self.release_memory.as_mut() {
            release();
        }
        if let Some(started) = self.reload.started.take() {
            self.reload.ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        }
        loop {
            self.apply_backend_events();
            self.apply_events();
            self.close_carried();
            self.tree.settle();
            self.frame();
            self.release_after_first_frame();
            // A frame the GPU cannot draw ends the run with its error: the GPU is one per process, so no surface could
            // draw either, and a bar that stays open would show nothing (ADR 0063 amendment).
            if self.render_error.is_some() {
                break;
            }
            // The first frames of a resumed generation are there: what waited for them is answered before the loop sleeps,
            // and the next iteration applies what the answers changed (#122).
            if self.awaits_first_frame && self.open.iter().all(|open| open.view.root().is_some()) {
                self.awaits_first_frame = false;
                self.serve_inspector();
                if self.reload.reloaded.is_some() {
                    break;
                }
                continue;
            }
            if !self.tree.runtime().step() {
                break;
            }
            self.serve_inspector();
            // A reload that `reload` (the inspector) ran is the same as one of the watcher: the loop stops for the driver (#122).
            if self.reload.run_due() || self.reload.reloaded.is_some() {
                break;
            }
        }
        let mut panics = self.tree.runtime().take_panics();
        panics.splice(0..0, std::mem::take(&mut self.tree.panics));
        Ok(panics)
    }

    /// The open surfaces, in the order they were opened, for a snapshot. Each frame is drawn now, from the last list
    /// of the surface, if it was not drawn yet (ADR 0063). A surface without a list is left out.
    pub fn surfaces(&mut self) -> Result<Vec<SurfaceView<'_>>, RenderError> {
        for open in self.open.iter_mut() {
            if open.view.root().is_some() {
                frame_of(open, &mut self.fonts)?;
            }
        }
        Ok(self
            .open
            .iter()
            .filter_map(|open| {
                let node = open.view.root()?;
                let frame = open.frame.as_ref()?;
                let facts = self.facts_at_scope(open.scope);
                let mut scene = scene(node, facts, open.desc.width as u32, open.desc.height as u32, open.desc.scale);
                crate::mark_reduced_motion(&mut scene, open.view.motion().reduced());
                if let Json::Object(map) = &mut scene {
                    map.insert("frames".into(), json!(open.frames));
                    map.insert("layout".into(), json!(open.view.pass().name()));
                }
                Some(SurfaceView { output: &open.desc.output, frames: open.frames, scene, frame })
            })
            .collect())
    }

    /// The backend the surfaces were presented on.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// Applies what the backend reported: new outputs (the `each_output` callbacks run) and clicks (ADR 0032). The tree is
    /// settled and rendered after them, as after an event.
    fn apply_backend_events(&mut self) {
        let events = self.backend.take_events();
        if events.is_empty() {
            return;
        }
        let mut focus = None;
        for event in events {
            match event {
                BackendEvent::Focus(surface) => focus = Some(surface),
                BackendEvent::Outputs(outputs) => self.tree.runtime().set_outputs(outputs),
                BackendEvent::Pointer { surface, action, x, y } => self.pointer_event(surface, action, x, y),
                BackendEvent::Frame(surface) => self.frame_callback(surface),
                BackendEvent::Key { surface, name, text, ctrl, alt, shift, super_ } => {
                    let press = KeyPress { name, text, ctrl, alt, shift, logo: super_ };
                    let target = self.key_target(surface);
                    self.key_event(target, &press);
                }
                BackendEvent::PopupPlaced { surface, x, y } => self.popup_placed(surface, (x, y)),
                BackendEvent::PopupDone(surface) => self.popup_done(surface),
            }
        }
        // The focus comes last, after the presses of the batch, which may have dismissed a panel (#125): the frame makes the
        // dismissed panels leave, and a leaving panel is not dismissed again.
        if let Some(surface) = focus {
            self.tree.settle();
            self.frame();
            self.focus_changed(surface);
        }
        self.tree.settle();
        self.frame();
    }

    /// The keyboard focus moved to `surface` (#125, ADR 0073). The panels with an `on_dismiss` that hold the old focus and not
    /// the new one are dismissed, the deepest first. A focus that was on no surface dismisses nothing.
    fn focus_changed(&mut self, surface: Option<SurfaceId>) {
        let old = std::mem::replace(&mut self.focused, surface);
        if old == surface {
            return;
        }
        let Some(old) = old else {
            return;
        };
        let candidates: Vec<usize> = self
            .open
            .iter()
            .enumerate()
            .filter(|(_, open)| {
                matches!(open.kind, SurfaceKind::Panel { .. })
                    && can_dismiss(open)
                    && self.ancestry(old).contains(&open.id)
                    && !surface.is_some_and(|new| self.ancestry(new).contains(&open.id))
            })
            .map(|(at, _)| at)
            .collect();
        // A panic of a handler is reported by the handler's transaction; the others still run.
        let _ = self.dismiss(candidates);
    }

    /// The surface a key of the keyboard focus of `surface` goes to (#119): the most recently opened grabbing popup of it, its
    /// descendants included, which holds the keys while it grabs; `surface` itself when it has none. Sway gives a popup of a
    /// layer surface no keyboard focus, so the keys go through the parent. Only the backend's keys are routed: the inspector's
    /// `key` names its surface.
    fn key_target(&self, surface: SurfaceId) -> SurfaceId {
        self.open
            .iter()
            .enumerate()
            .filter(|(_, open)| open.id != surface && grabs(open) && self.ancestry(open.id).contains(&surface))
            .map(|(at, open)| (at, open.id))
            .max_by_key(|(at, _)| *at)
            .map_or(surface, |(_, id)| id)
    }

    /// A frame callback of `surface` arrived (ADR 0032): its running transition is drawn again. A surface without a running
    /// transition is not damaged, so a settled one draws nothing.
    fn frame_callback(&mut self, surface: SurfaceId) {
        // The run of a panel that leaves is in the motion of its bar, so the whole scope is asked.
        if let Some(scope) = self.open.iter().find(|open| open.id == surface).map(|open| open.scope) {
            if self.scope_running(scope) {
                self.moving.insert(scope);
            }
        }
    }

    /// Opens and closes the surfaces that the program asked for, in order (SPEC 10.6).
    fn apply_events(&mut self) {
        for event in self.tree.runtime().take_surface_events() {
            match event {
                SurfaceEvent::Open(request) => self.open_surface(request),
                SurfaceEvent::Close(request) => self.close_surface(request),
            }
        }
    }

    fn open_surface(&mut self, request: SurfaceRequest) {
        let desc = SurfaceDesc {
            output: request.output,
            anchor: request.anchor,
            width: request.width as f32,
            height: request.height as f32,
            scale: self.backend.render_scale(request.scale as f32),
            popup: None,
            panel: None,
        };
        // A bar sits at the top of its output, or at the bottom of it (its height from the bottom edge).
        let origin = match (desc.anchor, self.tree.runtime().output_size(&desc.output)) {
            (Anchor::Bottom, Some((_, height))) => (0.0, height - desc.height),
            _ => (0.0, 0.0),
        };
        let name = format!("bar-{}", desc.output);
        // A surface of the last generation on the same output and anchor is reused (ADR 0034): it is shown on the same
        // backend surface, and its frames go on counting.
        let reused = self.carried.iter().position(|c| c.desc.output == desc.output && c.desc.anchor == desc.anchor);
        let (id, frames) = match reused {
            Some(at) => {
                let kept = self.carried.remove(at);
                (kept.id, kept.frames)
            }
            None => match self.backend.open(&desc) {
                Ok(id) => (id, 0),
                Err(message) => {
                    kachel_ir::logged_eprintln!("error[E0016]: {message}");
                    self.refused += 1;
                    self.tree.runtime().refuse_surface(request.id);
                    return;
                }
            },
        };
        let scope = self.tree.add_surface(&request.root);
        self.open.push(Open {
            request: request.id,
            scope,
            id,
            desc,
            kind: SurfaceKind::Bar,
            name,
            origin,
            frames,
            frame: None,
            view: RenderTree::new(self.reduced_motion),
            must_present: false,
        });
        // A generation that resumed the inspector of the last one has its socket already (#122): it opens no second one.
        if let Some((path, hold_clock)) = self.inspect_path.take().filter(|_| self.inspector.is_none()) {
            match Inspector::open(path.clone(), self.tree.runtime(), hold_clock) {
                Ok(inspector) => self.inspector = Some(inspector),
                Err(message) => kachel_ir::logged_eprintln!("error[E0015]: {message}: {}", path.display()),
            }
        }
        if let Some(root) = self.reload.watch.take() {
            let (pending, due) = (Rc::clone(&self.reload.pending), Rc::clone(&self.reload.due));
            let on_change: Rc<dyn Fn()> = Rc::new(move || pending.set(true));
            let on_quiet: Rc<dyn Fn()> = Rc::new(move || due.set(true));
            if let Err(e) = self.tree.runtime().watch_files(&root, QUIET_MS, on_change, on_quiet) {
                kachel_ir::logged_eprintln!(
                    "warning[W0010]: hot reload cannot watch the project root {}: {e}",
                    root.display()
                );
            }
        }
    }

    /// Closes the surfaces of the last generation that this one did not reopen (ADR 0034).
    fn close_carried(&mut self) {
        for kept in std::mem::take(&mut self.carried) {
            self.backend.close(kept.id);
        }
    }

    fn close_surface(&mut self, request: u64) {
        let Some(at) = self.open.iter().position(|open| open.request == request) else {
            return;
        };
        let open = self.open.remove(at);
        self.remove_popups(open.id);
        self.backend.close(open.id);
        self.forget_surface(open.id, &open.name);
        self.tree.remove_surface(open.scope);
        // Its facts go with it, unless another surface of its scope (a bar, for its popup) still shows nodes of the scope.
        if self.open.iter().any(|other| other.scope == open.scope) {
            self.retain_facts(open.scope);
        } else {
            self.facts.remove(&open.scope);
        }
    }

    /// The facts of the nodes of the scope `scope`: its frames merge them before they are shown, so a shown surface has them.
    pub(crate) fn facts_at_scope(&self, scope: usize) -> &Facts {
        self.facts.get(&scope).expect("a surface with a frame has its facts")
    }

    /// The facts of the surface at `index` of `self.open`.
    pub(crate) fn facts_at(&self, index: usize) -> &Facts {
        self.facts_at_scope(self.open[index].scope)
    }

    /// Keeps the facts of `scope` only for the nodes of its open surfaces' last trees (#142): the nodes that are gone lose
    /// theirs. A popup's nodes are in the tree of its parent, so they are kept with it.
    fn retain_facts(&mut self, scope: usize) {
        let mut idents = HashSet::new();
        for open in self.open.iter().filter(|open| open.scope == scope) {
            if let Some(node) = open.view.root() {
                crate::identities(node, &mut idents);
            }
        }
        if let Some(facts) = self.facts.get_mut(&scope) {
            facts.retain(|ident| idents.contains(ident));
        }
    }

    /// Forgets what a closed surface left in the shell (#127): the popups its backend refused as its children, and the
    /// duplicate ids warned about on it.
    fn forget_surface(&mut self, id: SurfaceId, name: &str) {
        self.skipped_popups.retain(|(parent, _)| *parent != id);
        self.warned_ids.retain(|(surface, _)| surface != name);
    }

    /// Runs the memory release after the first presented frame, once (ADR 0058).
    fn release_after_first_frame(&mut self) {
        if self.frame_presented && !self.released_after_frame {
            self.released_after_frame = true;
            if let Some(release) = self.release_memory.as_mut() {
                release();
            }
        }
    }

    /// Marks the surfaces whose transitions run as moving, when the frame they asked for is due (ADR 0067). A surface
    /// without a running transition is not drawn again: an idle shell requests no frame.
    fn damage_animating(&mut self) {
        if !self.frame_due.replace(false) {
            return;
        }
        for open in &self.open {
            if open.view.motion().is_animating() {
                self.moving.insert(open.scope);
            }
        }
    }

    /// Syncs the popups and panels of the surface `parent`, whose desc is `desc` and origin on its output `origin` (#118,
    /// #120), with the children of its laid-out tree (`requests`, in tree order). A new one is opened; one whose position or
    /// size changed is closed and opened again there; one whose node is gone is closed. Each is then drawn, with its own
    /// children after it. A surface the backend refuses is reported once and skipped (not a refused bar, no E0016).
    fn sync_popups(&mut self, parent: SurfaceId, desc: SurfaceDesc, origin: (f32, f32), requests: Vec<PopupRequest>) {
        let size = (desc.width, desc.height);
        // A popup is placed in the coordinates of its parent, a panel in those of its output. Without the output's size, a
        // popup is placed in the parent's own rectangle and a panel in the same rectangle on the output (ADR 0072).
        let (popup_area, panel_area) = match self.tree.runtime().output_size(&desc.output) {
            Some((width, height)) => (
                Bounds { x: 0.0 - origin.0, y: 0.0 - origin.1, w: width, h: height },
                Bounds { x: 0.0, y: 0.0, w: width, h: height },
            ),
            None => (
                Bounds { x: 0.0, y: 0.0, w: size.0, h: size.1 },
                Bounds { x: origin.0, y: origin.1, w: size.0, h: size.1 },
            ),
        };
        let now = self.tree.runtime().frame_time_ms();
        let areas = (popup_area, panel_area);
        let mut seen: Vec<Arc<str>> = Vec::new();
        for mut request in requests {
            seen.push(request.ident.clone());
            if self.skipped_popups.iter().any(|(p, i)| *p == parent && *i == request.ident) {
                continue;
            }
            let existing = self.open.iter().position(|open| open.kind.child() == Some((parent, &request.ident)));
            // A child that is still is not drawn: nothing it shows changed (#143).
            if let (Some(at), None) = (existing, &request.node) {
                if self.keep_still(at, parent, &request, areas, now) {
                    continue;
                }
            }
            // The child is animated where it is, or as a new one, whose view is given to its surface when it is opened (#125).
            let mut fresh = RenderTree::new(self.reduced_motion);
            let begun = match existing {
                Some(at) => self.open[at].view.begin_child(request.node.take(), request.exit.take(), now),
                None => fresh.begin_child(request.node.take(), request.exit.take(), now),
            };
            let Some(node) = begun else {
                // The child has no nodes to draw from: the parent is drawn again, and the program hands them over
                // (#143).
                if let Some(scope) = self.open.iter().find(|open| open.id == parent).map(|open| open.scope) {
                    self.tree.damage(scope);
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
            let (width, height) = kept.unwrap_or_else(|| popup_size(&node, &mut self.fonts, &mut self.measure));
            let (position, shown) = place_child(&request.data, request.anchor, (width, height), areas);
            // The view of a child that is opened again: it keeps its motion and has no last tree (#125).
            let mut reopened: Option<RenderTree> = None;
            let index = match existing {
                Some(at) => {
                    let open = &self.open[at];
                    let marked = self.compositor_dismissed.contains(&open.id);
                    if self.child_unchanged(at, parent, position, &shown, (width, height)) {
                        Some(at)
                    } else {
                        let id = open.id;
                        // Moved in place when the backend can: a panel, or a popup whose grab did not change (#119).
                        let resizable = match (&open.kind, &shown) {
                            (SurfaceKind::Panel { .. }, Shown::Panel(_)) => true,
                            (SurfaceKind::Popup { .. }, Shown::Popup { grab, .. }) => {
                                open.desc.popup.as_ref().is_some_and(|popup| popup.grab == *grab)
                            }
                            _ => false,
                        };
                        let child = child_desc(&desc, parent, position, (width, height), &shown);
                        if resizable && !marked && self.resize_child(at, child, position, origin, &request.ident) {
                            Some(at)
                        } else {
                            reopened = Some(
                                std::mem::replace(&mut self.open[at].view, RenderTree::new(self.reduced_motion))
                                    .reopened(),
                            );
                            self.close_popup(id);
                            self.open_child(parent, &desc, &request.ident, position, (width, height), origin, shown)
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
        let still = request.exit.is_none()
            && !open.view.is_stale()
            && !open.view.is_running()
            && !open.must_present
            && open.view.root().is_some();
        if !still {
            return false;
        }
        let (width, height) = (open.desc.width, open.desc.height);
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
        let requests = open.view.root().map_or_else(Vec::new, |root| popups_of(root, width, height, false));
        self.sync_popups(id, desc, origin, requests);
        true
    }

    /// Whether the open child at `at` of `parent` keeps its desc and place: the position (`position`, `shown`) and the
    /// size are those it was opened with, and the compositor did not dismiss it (#119, #120).
    fn child_unchanged(
        &self,
        at: usize,
        parent: SurfaceId,
        position: (f32, f32),
        shown: &Shown,
        (width, height): (f32, f32),
    ) -> bool {
        let open = &self.open[at];
        // A popup's position is the compositor's on Wayland (`PopupPlaced`), so the requested desc is compared, not the
        // reported position (#119). The anchor is left out: a move of it changes x and y if it moves the popup, and
        // changes nothing otherwise. A panel's position is the one it was opened at.
        let placed = match shown {
            Shown::Popup { .. } => true,
            Shown::Panel(_) => open.kind.position() == Some(position),
        };
        !self.compositor_dismissed.contains(&open.id)
            && placed
            && open.desc.width == width
            && open.desc.height == height
            && open.desc.popup.as_ref().map(popup_key) == shown.popup(parent, position).as_ref().map(popup_key)
            && open.desc.panel == shown.panel()
    }

    /// Opens the surface of a popup or a panel of `parent` at `position` with `size` (#118, #120): a popup at the parent's
    /// `origin` plus its position, a panel at its position on the output. Its index in `open`, or None when the backend
    /// refuses it: that is reported once (W0014) and the child is skipped.
    #[allow(clippy::too_many_arguments)]
    fn open_child(
        &mut self,
        parent: SurfaceId,
        desc: &SurfaceDesc,
        ident: &Arc<str>,
        (x, y): (f32, f32),
        (width, height): (f32, f32),
        origin: (f32, f32),
        shown: Shown,
    ) -> Option<usize> {
        let scope = self.open.iter().find(|open| open.id == parent).map(|open| open.scope)?;
        let child = child_desc(desc, parent, (x, y), (width, height), &shown);
        match self.backend.open(&child) {
            Ok(id) => {
                let (kind, name, origin) = match &shown {
                    Shown::Popup { .. } => {
                        self.popups_opened += 1;
                        let kind = SurfaceKind::Popup { parent, ident: ident.clone(), position: (x, y) };
                        (kind, format!("popup-{}", self.popups_opened), (origin.0 + x, origin.1 + y))
                    }
                    Shown::Panel(_) => {
                        self.panels_opened += 1;
                        let kind = SurfaceKind::Panel { parent, ident: ident.clone(), position: (x, y) };
                        (kind, format!("panel-{}", self.panels_opened), (x, y))
                    }
                };
                self.open.push(Open {
                    request: u64::MAX,
                    scope,
                    id,
                    desc: child,
                    kind,
                    name,
                    origin,
                    frames: 0,
                    frame: None,
                    view: RenderTree::new(self.reduced_motion),
                    must_present: false,
                });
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
    /// Its popups are closed with it: they are opened again at its new origin when it is drawn. False when the backend cannot.
    fn resize_child(
        &mut self,
        index: usize,
        child: SurfaceDesc,
        position: (f32, f32),
        origin: (f32, f32),
        ident: &Arc<str>,
    ) -> bool {
        let id = self.open[index].id;
        let (parent, popup) = match &self.open[index].kind {
            SurfaceKind::Panel { parent, .. } => (*parent, false),
            SurfaceKind::Popup { parent, .. } => (*parent, true),
            SurfaceKind::Bar => return false,
        };
        if !self.backend.resize(id, &child) {
            return false;
        }
        self.remove_popups(id);
        let open = &mut self.open[index];
        if popup {
            open.kind = SurfaceKind::Popup { parent, ident: ident.clone(), position };
            open.origin = (origin.0 + position.0, origin.1 + position.1);
        } else {
            open.kind = SurfaceKind::Panel { parent, ident: ident.clone(), position };
            open.origin = position;
        }
        open.desc = child;
        open.must_present = true;
        true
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
            let scope = open.scope;
            self.tree.damage(scope);
        }
    }

    /// The compositor dismissed the popup `surface` (#119): the popup and its open grabbing descendants are dismissed as a
    /// press outside dismisses them, the deepest first. A popup whose node is still requested after that is closed and
    /// opened again at the next sync; its parent is damaged so that the sync runs. A popup that is not open is ignored.
    fn popup_done(&mut self, surface: SurfaceId) {
        let Some(index) = self.open.iter().position(|open| open.id == surface) else {
            return;
        };
        let SurfaceKind::Popup { parent, .. } = self.open[index].kind else {
            return;
        };
        let candidates: Vec<usize> = self
            .open
            .iter()
            .enumerate()
            .filter(|(_, open)| grabs(open) && self.ancestry(open.id).contains(&surface))
            .map(|(at, _)| at)
            .collect();
        // A panic of a handler is reported by the handler's transaction; the others still run.
        let _ = self.dismiss(candidates);
        self.compositor_dismissed.push(surface);
        if let Some(scope) = self.open.iter().find(|open| open.id == parent).map(|open| open.scope) {
            self.tree.damage(scope);
        }
    }

    /// Presents the draw list `list` of the open surface at `index`, which was laid out by `pass` at `size` (#128). A list that
    /// is the list of the last frame, at the same size and scale, is not presented when the surface has no motion running and
    /// no move or resize asks for a commit (`must_present`): then the frame is logged as not presented, and the frame count, the
    /// cached frame and the damage are kept. Returns Some(true) when it was presented, Some(false) when it was skipped, and None
    /// when the backend did not take it: its scope is damaged, or its error is kept, and the caller stops.
    fn present_drawn(&mut self, index: usize, drawn: &Drawn) -> Option<bool> {
        let open = &self.open[index];
        let pass = drawn.pass;
        let unchanged = !open.must_present && open.view.unchanged(drawn);
        let touched = open.view.touched();
        if unchanged {
            if let Some(log) = self.frame_log.as_mut() {
                log.drawn(&open.name, pass, false, touched);
            }
            return Some(false);
        }
        let id = open.id;
        match present_timed(&mut self.backend, &mut self.frame_log, id, &drawn.list, &mut self.fonts) {
            Ok(true) => {
                self.frame_presented = true;
                let open = &mut self.open[index];
                open.frames += 1;
                open.frame = None;
                open.must_present = false;
                if let Some(log) = self.frame_log.as_mut() {
                    log.drawn(&open.name, pass, true, touched);
                }
                Some(true)
            }
            Ok(false) => {
                let scope = self.open[index].scope;
                self.tree.damage(scope);
                None
            }
            Err(e) => {
                self.render_error.get_or_insert(e);
                None
            }
        }
    }

    /// Lays out, paints and presents the popup at `index` from `node`, its surface's root, at `size` (#118). The popups
    /// below it are synced after it.
    fn draw_popup(&mut self, index: usize, node: Node, (width, height): (f32, f32)) {
        // A surface the backend is not ready to draw (a layer surface before its configure) is drawn on a later wake: its
        // scope is damaged, which keeps the frame loop going (ADR 0073). Popups of a bar share its scope.
        if self.backend.ready(self.open[index].id).is_none() {
            let scope = self.open[index].scope;
            // The node was stepped by `begin_child`: it is given back, and drawn on the later wake.
            self.open[index].view.not_shown(node);
            self.tree.damage(scope);
            return;
        }
        let open = &mut self.open[index];
        open.desc.width = width;
        open.desc.height = height;
        let scale = open.desc.scale;
        let Some(drawn) = open.view.finish_child(node, (width, height, scale), &mut self.fonts, &mut self.measure)
        else {
            self.render_error.get_or_insert(RenderError::EmptyFrame {
                width: width as u32,
                height: height as u32,
                scale,
            });
            return;
        };
        let requests = popups_of(&drawn.node, width, height, true);
        let id = self.open[index].id;
        if self.present_drawn(index, &drawn).is_none() {
            self.open[index].view.not_shown(drawn.node);
            return;
        }
        note_duplicate_ids(&mut self.warned_ids, &self.open[index].name, &drawn.node);
        let open = &mut self.open[index];
        let (desc, origin) = (open.desc.clone(), open.origin);
        open.view.show(drawn);
        self.sync_popups(id, desc, origin, requests);
    }

    /// Closes the popup `id` and the popups of it (#118).
    fn close_popup(&mut self, id: SurfaceId) {
        self.remove_popups(id);
        self.compositor_dismissed.retain(|dismissed| *dismissed != id);
        if let Some(at) = self.open.iter().position(|open| open.id == id) {
            let open = self.open.remove(at);
            self.backend.close(open.id);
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
        let t = self.tree.runtime().frame_time_ms();
        let (wall, cpu) = (Instant::now(), thread_cpu_us());
        self.frame_body();
        let (wall_us, cpu_us) = (wall.elapsed().as_secs_f64() * 1e6, thread_cpu_us() - cpu);
        if self.frame_log.as_mut().is_some_and(|log| !log.finish_frame(t, wall_us, cpu_us)) {
            self.frame_log = None;
        }
    }

    /// Lays out and renders each surface with damage, and presents its frame (SPEC 10.4). A surface without damage is
    /// not touched. A surface that is stale or runs a motion, and has no damage, is drawn from its own nodes
    /// (`own_frames`, #143).
    fn frame_body(&mut self) {
        self.damage_animating();
        let now = self.tree.runtime().frame_time_ms();
        let mut animating = false;
        let damaged: BTreeSet<usize> = self.tree.take_damage().into_iter().collect();
        for &scope in &damaged {
            self.moving.remove(&scope);
            let Some(at) = self.open.iter().position(|open| open.scope == scope) else {
                continue;
            };
            // A backend that cannot take a frame yet (ADR 0032) keeps the damage for the next iteration.
            let Some((width, height)) = self.backend.ready(self.open[at].id) else {
                self.tree.damage(scope);
                continue;
            };
            let open = &mut self.open[at];
            open.desc.width = width;
            open.desc.height = height;
            let scale = open.desc.scale;
            // The last layout is reused only at the same size and scale (ADR 0064); a hot reload has no last layout.
            let (handed, snapshot_facts) = self.tree.surface_changes(scope);
            let Some(drawn) =
                open.view.frame(handed, (width, height, scale), now, &mut self.fonts, &mut self.measure, BACKGROUND)
            else {
                // The surface is empty after scaling: the GPU cannot draw it (E0029), and the run ends (ADR 0063).
                let (width, height) = (width as u32, height as u32);
                self.render_error.get_or_insert(RenderError::EmptyFrame { width, height, scale });
                continue;
            };
            if self.present_drawn(at, &drawn).is_none() {
                // The backend did not take the frame: its nodes are kept, since the program does not hand them over again.
                self.open[at].view.not_shown(drawn.node);
                continue;
            }
            self.facts.entry(scope).or_default().merge(snapshot_facts);
            let open = &mut self.open[at];
            note_duplicate_ids(&mut self.warned_ids, &open.name, &drawn.node);
            let requests = popups_of(&drawn.node, width, height, true);
            let (id, origin, desc) = (open.id, open.origin, open.desc.clone());
            open.view.show(drawn);
            // The popups of the surface are drawn after it, whenever it is drawn (#118).
            self.sync_popups(id, desc, origin, requests);
            self.retain_facts(scope);
            // Its popups and panels share its scope, and have their own motion (#125).
            animating |= self.scope_running(scope);
        }
        // The scopes that moved or were restyled without a program frame (#143), unless the damage above drew them.
        let mut own = std::mem::take(&mut self.moving);
        own.extend(self.open.iter().filter(|open| open.view.is_stale()).map(|open| open.scope));
        for scope in own {
            if !damaged.contains(&scope) {
                animating |= self.own_frames(scope, now);
            }
        }
        // A paced backend answers each frame with a callback (`frame_callback`): no timer is needed (ADR 0032).
        if animating && !self.backend.paces_frames() {
            let due = Rc::clone(&self.frame_due);
            self.tree.runtime().request_frame(FRAME_MS, Rc::new(move || due.set(true)));
        }
    }

    /// Draws the surface of `scope` from its own nodes, without the program (#143): its bar when it is stale, resized,
    /// must present or runs a motion, and its popups and panels, which are synced from its tree. A bar that is not
    /// drawn lets the runs of its children advance, or rests. A surface the backend is not ready for is drawn on a
    /// later wake. Returns whether a run of the scope goes on.
    fn own_frames(&mut self, scope: usize, now: i64) -> bool {
        let Some(at) = self.open.iter().position(|open| open.scope == scope) else {
            return false;
        };
        let Some((width, height)) = self.backend.ready(self.open[at].id) else {
            self.moving.insert(scope);
            return false;
        };
        if !self.open[at].view.has_nodes() {
            // There are no nodes to draw from: the program hands them over on the next frame of the scope.
            self.tree.damage(scope);
            return false;
        }
        let counts = self.scope_counts(scope);
        let open = &self.open[at];
        let resized = (width, height) != (open.desc.width, open.desc.height);
        let reason = if open.view.is_stale() || open.must_present || resized {
            Some(Reason::Restyle)
        } else if open.view.is_running() {
            Some(Reason::Motion)
        } else {
            None
        };
        match reason {
            Some(reason) => {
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
                    BACKGROUND,
                );
                let Some(drawn) = drawn else {
                    // The surface is empty after scaling (E0029), or it is kept (`not_shown`) when only that failed.
                    if !self.open[at].view.has_nodes() {
                        return false;
                    }
                    self.render_error.get_or_insert(RenderError::EmptyFrame {
                        width: width as u32,
                        height: height as u32,
                        scale,
                    });
                    return self.scope_running(scope);
                };
                if self.present_drawn(at, &drawn).is_none() {
                    self.open[at].view.not_shown(drawn.node);
                    return self.scope_running(scope);
                }
                self.open[at].view.show(drawn);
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
        let requests = open.view.root().map_or_else(Vec::new, |root| popups_of(root, desc.width, desc.height, false));
        self.sync_popups(id, desc, origin, requests);
        // The facts of the nodes that left are dropped when a ghost went or a popup closed (#142).
        if self.scope_counts(scope) != counts {
            self.retain_facts(scope);
        }
        self.scope_running(scope)
    }

    /// Whether a surface of `scope` runs a motion after the last frame of it.
    fn scope_running(&self, scope: usize) -> bool {
        self.open.iter().any(|open| open.scope == scope && open.view.motion().is_animating())
    }

    /// The ghosts of the surfaces of `scope`, and the number of them: a change of either means the facts may be stale
    /// (#143).
    fn scope_counts(&self, scope: usize) -> (usize, usize) {
        self.open
            .iter()
            .filter(|open| open.scope == scope)
            .fold((0, 0), |(ghosts, surfaces), open| (ghosts + open.view.motion().ghosts(), surfaces + 1))
    }
}

/// The place of a popup or a panel with `data` at `anchor`, laid out at `size`, in the coordinates of its parent or of
/// its output (`areas`, #118, #120), and what the surface shows as (`Shown`).
fn place_child(
    data: &NodeData,
    anchor: Bounds,
    (width, height): (f32, f32),
    areas: (Bounds, Bounds),
) -> ((f32, f32), Shown) {
    match data.kind {
        Kind::Popup { placement, align, offset } => {
            let at = positioner::place(anchor, (width, height), placement, align, offset, areas.0);
            let grab = data.handlers.dismiss;
            (at, Shown::Popup { grab, anchor, placement, align, offset })
        }
        Kind::Panel { position, margin, keyboard, exclusive_zone } => {
            let at = positioner::place_panel(position, margin, (width, height), areas.1);
            let panel = PanelDesc {
                position,
                margin,
                keyboard,
                exclusive_zone,
                width: data.look.length("width"),
                height: data.look.length("height"),
            };
            (at, Shown::Panel(panel))
        }
        _ => unreachable!("a popup request is a popup or a panel node"),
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

/// The part of a popup desc that decides whether an open popup is kept (#119): everything but the anchor (see `sync_popups`).
fn popup_key(popup: &PopupDesc) -> (SurfaceId, f32, f32, bool, Placement, Align, f32) {
    (popup.parent, popup.x, popup.y, popup.grab, popup.placement, popup.align, popup.offset)
}

/// The `on_dismiss` handler of a popup node (#118), if it has one: a popup with one grabs (see `PopupDesc::grab`).
pub(crate) fn dismiss_handler(node: &Node, facts: &Facts) -> Option<Owned> {
    if !node.data.handlers.dismiss {
        return None;
    }
    facts.handler(&node.ident, "on_dismiss")
}

/// The popups of a laid-out surface of `width` x `height`, in tree order. `with_nodes` asks for their nodes too: the
/// program path sends them, a surface drawn without the program does not (#143).
fn popups_of(node: &Node, width: f32, height: f32, with_nodes: bool) -> Vec<PopupRequest> {
    let mut out = Vec::new();
    let surface = Bounds { x: 0.0, y: 0.0, w: width, h: height };
    popups_in(node, None, surface, true, node.exiting, with_nodes, &mut out);
    out
}

/// The popups below `node` (#118), appended to `out`. A popup is not walked into: its content is its own surface. `anchor`
/// is the painted bounds of the nearest ancestor that is not a component, or `surface` when there is none. `root` is true
/// for the root of the surface, which is never a popup request. A popup below a leaving node is leaving too (`exiting`): the
/// ghost may be the component that builds it (#125).
fn popups_in(
    node: &Node,
    anchor: Option<Bounds>,
    surface: Bounds,
    root: bool,
    exiting: bool,
    with_nodes: bool,
    out: &mut Vec<PopupRequest>,
) {
    let exiting = exiting || node.exiting;
    if node.data.kind.is_own_surface() && !root {
        let exit = exiting.then(|| Exit { folded: node.folded.clone(), animations: node.animations.clone() });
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
        popups_in(child, below, surface, false, exiting, with_nodes, out);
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

#[cfg(test)]
mod layout_reuse_tests {
    use std::fs;
    use std::time::Instant;

    use kachel_ir::{lower, parse_fake_niri, Clock, Fake, FakeNiri};
    use kachel_sema::{analyze, Arg};

    use super::*;
    use crate::layout::{layout, Laid};
    use crate::render_tree::{mark, Pointer};
    use crate::{paint, Bounds, Kind, LayoutPass};
    use kachel_render::Painter;

    /// A bar with two buttons: the first changes only its colour when hovered, the second its padding (ADR 0064).
    const PROGRAM: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  Row { padding = 4px,
    Text { text = "colour", padding = 8px, paint = [Fill(p.slate_700)], hover = { paint = [Fill(p.slate_500)] } },
    Text { text = "padding", padding = 8px, hover = { padding = 16px } },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

    /// One output, HEADLESS-1, with three workspaces (the first focused), for the fake niri service.
    const FAKE: &str = r#"{"outputs": {"HEADLESS-1": {"name": "HEADLESS-1", "make": "Acme", "model": "One", "modes": [],
  "current_mode": null, "is_custom_mode": false, "vrr_supported": false, "vrr_enabled": false,
  "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}}},
  "workspaces": [
    {"id": 1, "idx": 1, "name": null, "output": "HEADLESS-1", "is_urgent": false, "is_active": true, "is_focused": true, "active_window_id": null},
    {"id": 2, "idx": 2, "name": null, "output": "HEADLESS-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null},
    {"id": 3, "idx": 3, "name": null, "output": "HEADLESS-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null}
  ],
  "windows": [], "events": []}"#;

    /// Runs the program of `files` on a headless shell, with the fake niri `fake`, until the fake clock's 1000 ms, then calls
    /// `check` with the shell.
    fn with_program(files: &[PathBuf], fake: &str, check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
        with_program_on(files, fake, Headless::default(), check);
    }

    /// `with_program` on the backend `backend`.
    fn with_program_on<B: SurfaceBackend>(
        files: &[PathBuf],
        fake: &str,
        backend: B,
        check: impl FnOnce(&mut Shell<'_, '_, B>),
    ) {
        let args: Vec<Arg> = files
            .iter()
            .map(|path| Arg { display: path.file_name().unwrap().to_string_lossy().into_owned(), path: path.clone() })
            .collect();
        let analysis = analyze(&args).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = lower(&analysis);
        let main = program.main.expect("a main");
        let niri = parse_fake_niri(fake).expect("the fake file parses");
        let mut out: Vec<u8> = Vec::new();
        let clock = Clock::Fake(Fake { start: 0, until: 1_000, zone: None });
        let fake = Some(FakeNiri { file: niri, log: None, recorded: Vec::new() });
        let mut runtime = Runtime::with_niri(&program, &mut out, clock, fake).expect("a runtime");
        let mut shell = Shell::new(&mut runtime, &program, backend);
        assert_eq!(shell.measure.misses(), 0, "a new shell starts with an empty measurement cache");
        let panics = shell.run(main).expect("main runs");
        assert!(panics.is_empty(), "no panic: {panics:?}");
        check(&mut shell);
    }

    /// `with_program` for `PROGRAM`, one bar on HEADLESS-1.
    fn with_bar(check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
        // One directory per call: the tests of this module run in parallel and each removes its directory at the end.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kachel-layout-reuse-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, PROGRAM).expect("the program is written");
        with_program(std::slice::from_ref(&file), FAKE, check);
        let _ = fs::remove_dir_all(&dir);
    }

    /// The memory release (ADR 0058) runs once after `main` starts and once after the first presented frame, and not again
    /// however many frames follow.
    #[test]
    fn the_memory_release_runs_after_main_and_after_the_first_frame() {
        let dir = std::env::temp_dir().join(format!("kachel-release-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file.clone() }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = lower(&analysis);
        let main = program.main.expect("a main");
        let niri = parse_fake_niri(FAKE).expect("the fake file parses");
        let mut out: Vec<u8> = Vec::new();
        let clock = Clock::Fake(Fake { start: 0, until: 1_000, zone: None });
        let fake = Some(FakeNiri { file: niri, log: None, recorded: Vec::new() });
        let mut runtime = Runtime::with_niri(&program, &mut out, clock, fake).expect("a runtime");
        let mut shell = Shell::new(&mut runtime, &program, Headless::default());
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = std::rc::Rc::clone(&calls);
        shell.after_main_starts(move || counter.set(counter.get() + 1));
        let panics = shell.run(main).expect("main runs");
        assert!(panics.is_empty(), "no panic: {panics:?}");
        assert!(shell.open[0].frames >= 1, "the bar is presented at least once");
        assert_eq!(calls.get(), 2, "the release runs after main and after the first frame, and not again");
        let _ = fs::remove_dir_all(&dir);
    }

    /// The centre of the button `index` (0 or 1) of the last frame: the bar's root is its `Row`, whose children are the buttons.
    fn button_centre(shell: &Shell<'_, '_, Headless>, index: usize) -> (f32, f32) {
        let root = shell.open[0].view.root().expect("a frame");
        let b = root.children[0].children[index].bounds;
        (b.x + b.w / 2.0, b.y + b.h / 2.0)
    }

    fn bounds_of(node: &Node) -> Vec<Bounds> {
        let mut out = vec![node.bounds];
        for child in &node.children {
            out.extend(bounds_of(child));
        }
        out
    }

    /// The bounds of the last frame are those of a layout that runs taffy from scratch on the same tree.
    fn assert_same_as_full_layout(shell: &Shell<'_, '_, Headless>) {
        let open = &shell.open[0];
        let last = open.view.root().expect("a frame");
        let (mut full, _) = shell.tree.surface_snapshot(open.scope);
        mark(&mut full, "0", &open.view.pointer(), open.view.focus().map(|focus| &**focus));
        let (width, height) = (open.desc.width, open.desc.height);
        let (pass, _) = layout(
            &mut full,
            (width, height, open.desc.scale),
            &mut font_system(),
            &mut Measure::default(),
            &Laid::default(),
            None,
        );
        assert_eq!(pass, LayoutPass::Full);
        assert_eq!(bounds_of(last), bounds_of(&full), "the reused bounds are the bounds of a full layout");
    }

    fn pointer_to(shell: &mut Shell<'_, '_, Headless>, x: f32, y: f32) {
        let id = shell.open[0].id;
        shell.pointer_event(id, PointerAction::Move, x, y);
        shell.frame();
    }

    #[test]
    fn a_hover_that_changes_only_the_colour_reuses_the_layout() {
        with_bar(|shell| {
            assert_eq!(shell.open[0].view.pass(), LayoutPass::Full, "the first frame runs taffy");
            let (x, y) = button_centre(shell, 0);
            let frames = shell.open[0].frames;
            pointer_to(shell, x, y);
            assert_eq!(shell.open[0].frames, frames + 1, "the hover is drawn");
            assert_eq!(shell.open[0].view.pass(), LayoutPass::Reused);
            assert_same_as_full_layout(shell);
        });
    }

    #[test]
    fn a_hover_that_changes_the_padding_relayouts_and_the_cache_answers_its_texts() {
        with_bar(|shell| {
            let (x, y) = button_centre(shell, 1);
            let hits = shell.measure.hits();
            pointer_to(shell, x, y);
            assert_eq!(shell.open[0].view.pass(), LayoutPass::Full);
            assert!(shell.measure.hits() > hits, "the full layout measures the texts from the cache");
            assert_same_as_full_layout(shell);
        });
    }

    #[test]
    fn leaving_the_padding_button_relayouts_back_to_the_base() {
        with_bar(|shell| {
            let (x, y) = button_centre(shell, 1);
            pointer_to(shell, x, y);
            let id = shell.open[0].id;
            shell.pointer_event(id, PointerAction::Leave, 0.0, 0.0);
            shell.frame();
            assert_eq!(shell.open[0].view.pass(), LayoutPass::Full);
            assert_same_as_full_layout(shell);
        });
    }

    /// The bounds of the first button of the tree, in pre-order.
    /// A bar with one button that changes to its hover colour over 200 ms (ADR 0067).
    const FADE_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Text {
    text = "fade",
    padding = 8px, paint = [Fill(#333333)] ~ Linear(200ms), hover = { paint = [Fill(#5e81ac)] },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// `with_program` for `FADE_PROGRAM`, one bar on HEADLESS-1.
    fn with_fade(check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
        let dir = std::env::temp_dir().join(format!("kachel-fade-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, FADE_PROGRAM).expect("the program is written");
        with_program(std::slice::from_ref(&file), FAKE, check);
        let _ = fs::remove_dir_all(&dir);
    }

    /// A hover that starts a 200 ms transition draws frames while it runs, one every 16 ms of fake time, and none after it
    /// has settled: between 250 ms and 10 s the frame count does not move (ADR 0067).
    #[test]
    fn a_hover_transition_draws_frames_until_it_settles() {
        with_fade(|shell| {
            let b = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
            let before = shell.open[0].frames;
            pointer_to(shell, x, y);
            assert!(shell.open[0].view.is_running(), "the hover starts the transition");
            let mut at_256 = 0;
            for elapsed in (16..=10_000).step_by(16) {
                shell.tree.runtime().advance(16).expect("a fake clock");
                shell.frame();
                if elapsed == 256 {
                    at_256 = shell.open[0].frames;
                }
            }
            assert!(at_256 >= before + 8, "frames while the transition runs: {before} -> {at_256}");
            assert_eq!(shell.open[0].frames, at_256, "no frame after the transition has settled");
            assert!(!shell.open[0].view.is_running());
        });
    }

    /// A bar with a button that toggles an `if` item: a box with no `~` and no opacity, whose `starting` and `exiting`
    /// move it (#124). Under Reduce Motion the item does not move: it fades in and out.
    const REDUCED_PROGRAM: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  state open = false
  Row { padding = 4px,
    Text { text = "toggle", on_click = fn() open = not open end },
    if open then
      Box { paint = [Fill(p.slate_700)], starting = { translate_y = 32px }, exiting = { translate_y = 32px },
        Text { text = "item" } },
    end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {output = "HEADLESS-1"})
end
"#;

    /// `with_program` for `program` on a headless shell with Reduce Motion on (#124), one bar on HEADLESS-1.
    fn with_reduced_program(program: &str, check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
        let dir = std::env::temp_dir().join(format!("kachel-reduced-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, program).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file.clone() }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = lower(&analysis);
        let main = program.main.expect("a main");
        let niri = parse_fake_niri(FAKE).expect("the fake file parses");
        let mut out: Vec<u8> = Vec::new();
        let clock = Clock::Fake(Fake { start: 0, until: 1_000, zone: None });
        let fake = Some(FakeNiri { file: niri, log: None, recorded: Vec::new() });
        let mut runtime = Runtime::with_niri(&program, &mut out, clock, fake).expect("a runtime");
        let mut shell = Shell::new(&mut runtime, &program, Headless::default());
        shell.set_reduced_motion(true);
        let panics = shell.run(main).expect("main runs");
        assert!(panics.is_empty(), "no panic: {panics:?}");
        check(&mut shell);
        let _ = fs::remove_dir_all(&dir);
    }

    /// The `if` item of REDUCED_PROGRAM in the tree of the bar: its only box.
    fn toggled_item(node: &Node) -> Option<&Node> {
        if matches!(node.data.kind, Kind::Box) {
            return Some(node);
        }
        node.children.iter().find_map(toggled_item)
    }

    /// One click on the button of the bar (a move, a press and a release over it), then a frame.
    fn click_toggle(shell: &mut Shell<'_, '_, Headless>) {
        let root = shell.open[0].view.root().expect("a frame");
        let b = first_button(root).expect("a button");
        let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
        let id = shell.open[0].id;
        for action in [PointerAction::Move, PointerAction::Down, PointerAction::Up] {
            shell.pointer_event(id, action, x, y);
        }
        shell.tree.settle();
        shell.frame();
    }

    /// Advances the fake clock by `ms` and draws the frame of that time, as the loop of `run` does.
    fn advance_and_draw(shell: &mut Shell<'_, '_, Headless>, ms: i64) {
        shell.tree.runtime().advance(ms).expect("a fake clock");
        shell.frame_due.set(true);
        shell.tree.settle();
        shell.frame();
    }

    /// The opacity of the `if` item of REDUCED_PROGRAM, and whether it is a ghost (#124).
    fn item_opacity(shell: &Shell<'_, '_, Headless>) -> Option<(f32, bool, [f32; 2])> {
        let root = shell.open[0].view.root().expect("a frame");
        toggled_item(root).map(|item| {
            let folded = item.folded.as_ref().expect("a built-in node");
            (folded.computed.opacity, item.exiting, folded.computed.translate)
        })
    }

    /// Reduce Motion (#124), with no `~` and no opacity of its own: an item that enters does not move, and fades in
    /// from opacity 0 over 150 ms. When it leaves it fades out over 150 ms, as a ghost, and is gone at 150 ms, with no
    /// ghost left behind.
    #[test]
    fn reduced_motion_fades_an_item_in_and_out_without_moving_it() {
        with_reduced_program(REDUCED_PROGRAM, |shell| {
            assert!(item_opacity(shell).is_none(), "the item is not there yet");
            click_toggle(shell);
            let (opacity, exiting, translate) = item_opacity(shell).expect("the item after the click");
            assert_eq!(
                (opacity, exiting, translate),
                (0.0, false, [0.0, 0.0]),
                "the first frame of the fade, no movement"
            );
            let mut last = 0.0;
            for _ in 0..9 {
                advance_and_draw(shell, 16);
                let (opacity, _, translate) = item_opacity(shell).expect("the item in its fade");
                assert_eq!(translate, [0.0, 0.0], "the item does not move");
                assert!(opacity > last && opacity < 1.0, "the fade goes up, mid-way: {last} -> {opacity}");
                last = opacity;
            }
            advance_and_draw(shell, 6);
            let item = toggled_item(shell.open[0].view.root().expect("a frame")).expect("the item at 150 ms");
            assert_eq!(item.folded.as_ref().expect("a built-in node").computed.opacity, 1.0, "faded in at 150 ms");
            assert!(item.animations.is_empty(), "no run left at 150 ms");
            click_toggle(shell);
            let (opacity, exiting, translate) = item_opacity(shell).expect("the item as it leaves");
            assert_eq!((opacity, exiting), (1.0, true), "a ghost from its opacity");
            assert_eq!(translate, [0.0, 0.0], "the ghost stays in its place");
            let mut last = 1.0;
            for _ in 0..9 {
                advance_and_draw(shell, 16);
                let (opacity, exiting, translate) = item_opacity(shell).expect("the ghost in its fade");
                assert!(exiting && translate == [0.0, 0.0], "the ghost does not move while it fades");
                assert!(opacity < last && opacity > 0.0, "the ghost fades out, mid-way: {last} -> {opacity}");
                last = opacity;
            }
            advance_and_draw(shell, 6);
            assert!(item_opacity(shell).is_none(), "the ghost is gone at 150 ms, and no ghost is left behind");
        });
    }

    /// A backend that paces its frames as the Wayland one does (ADR 0032): it asks for no timer, and its `Frame` events are
    /// the ones the test queues.
    struct Paced {
        inner: Headless,
        queued: Rc<std::cell::RefCell<Vec<BackendEvent>>>,
    }

    impl SurfaceBackend for Paced {
        fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
            self.inner.open(desc)
        }

        fn close(&mut self, id: SurfaceId) {
            self.inner.close(id);
        }

        fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
            self.inner.ready(id)
        }

        fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
            self.inner.present(id, list, fonts)
        }

        fn paces_frames(&self) -> bool {
            true
        }

        fn take_events(&mut self) -> Vec<BackendEvent> {
            std::mem::take(&mut self.queued.borrow_mut())
        }
    }

    /// On a paced backend a running transition is drawn only when a frame callback arrives, and a settled one draws nothing
    /// on a callback (ADR 0032). The fake time passes without a callback in between, and nothing is drawn.
    #[test]
    fn a_transition_on_a_paced_backend_is_drawn_on_frame_callbacks_only() {
        let dir = std::env::temp_dir().join(format!("kachel-paced-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, FADE_PROGRAM).expect("the program is written");
        let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
        let backend = Paced { inner: Headless::default(), queued: Rc::clone(&queued) };
        with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
            let b = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
            let id = shell.open[0].id;
            shell.pointer_event(id, PointerAction::Move, x, y);
            shell.frame();
            assert!(shell.open[0].view.is_running(), "the hover starts the transition");
            let start = shell.open[0].frames;
            // Three frames' time (48 ms of the 200 ms transition) without a callback.
            for _ in 0..3 {
                shell.tree.runtime().advance(16).expect("a fake clock");
                shell.frame();
            }
            assert_eq!(shell.open[0].frames, start, "no frame without a callback");
            let mut callbacks = 0;
            while shell.open[0].view.is_running() {
                assert!(callbacks < 1_000, "the transition settles");
                shell.tree.runtime().advance(16).expect("a fake clock");
                queued.borrow_mut().push(BackendEvent::Frame(id));
                shell.apply_backend_events();
                callbacks += 1;
            }
            let settled = shell.open[0].frames;
            assert!(settled >= start + 8, "a frame per callback while it runs: {start} -> {settled}");
            queued.borrow_mut().push(BackendEvent::Frame(id));
            shell.apply_backend_events();
            assert_eq!(shell.open[0].frames, settled, "a callback after the transition settled draws nothing");
        });
        let _ = fs::remove_dir_all(&dir);
    }

    /// A bar whose root takes keys and shows the name of the last one (#116).
    const KEY_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state seen = "none"
  Row {
    on_key = fn(k)
      seen = k.name
      true
    end,
    Text { text = seen },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// A key of the keyboard focus runs the `on_key` of the root of its surface (#116): the backend queues it as
    /// `BackendEvent::Key`, and the shell delivers it on the next iteration of the loop.
    #[test]
    fn a_key_event_runs_the_on_key_of_its_surface() {
        let dir = std::env::temp_dir().join(format!("kachel-key-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, KEY_PROGRAM).expect("the program is written");
        let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
        let backend = Paced { inner: Headless::default(), queued: Rc::clone(&queued) };
        with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
            let id = shell.open[0].id;
            queued.borrow_mut().push(BackendEvent::Key {
                surface: id,
                name: "Down".to_string(),
                text: String::new(),
                ctrl: false,
                alt: false,
                shift: false,
                super_: false,
            });
            shell.apply_backend_events();
            let root = shell.open[0].view.root().expect("a frame");
            assert!(texts(root).iter().any(|t| t == "Down"), "the key ran on_key: {:?}", texts(root));
        });
        let _ = fs::remove_dir_all(&dir);
    }

    /// A bar whose popup is open from the start. Its text shows how often the `on_dismiss` of the popup ran (#119).
    const POPUP_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state open = true
  state dismissed = 0
  Box {
    Text { text = "{dismissed}" },
    if open then
      Popup { placement = Below, offset = 4px,
        on_dismiss = fn()
          open = false
          dismissed = dismissed + 1
        end,
        width = 80px, height = 40px },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// A key that the backend reports for a bar with an open grabbing popup goes to the popup (#119): the bar has no `on_key`, so
    /// an Escape the popup does not handle dismisses it. Without the routing the bar would take the key and nothing would close.
    #[test]
    fn a_backend_key_goes_to_the_grabbing_popup_of_its_surface() {
        let dir = std::env::temp_dir().join(format!("kachel-route-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, POPUP_PROGRAM).expect("the program is written");
        let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened = Rc::new(Cell::new(0));
        let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
        with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
            let bar = shell.open[0].id;
            queued.borrow_mut().push(BackendEvent::Key {
                surface: bar,
                name: "Escape".to_string(),
                text: String::new(),
                ctrl: false,
                alt: false,
                shift: false,
                super_: false,
            });
            shell.apply_backend_events();
            let root = shell.open[0].view.root().expect("a frame");
            assert_eq!(texts(root), vec!["1".to_string()], "the Escape reached the popup and dismissed it");
            assert_eq!(shell.open.len(), 1, "the popup is closed");
        });
        let _ = fs::remove_dir_all(&dir);
    }

    /// A backend that gives the events the test queues, and counts the surfaces it opens (#119).
    struct Scripted {
        inner: Headless,
        queued: Rc<std::cell::RefCell<Vec<BackendEvent>>>,
        opened: Rc<Cell<usize>>,
    }

    impl SurfaceBackend for Scripted {
        fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
            self.opened.set(self.opened.get() + 1);
            self.inner.open(desc)
        }

        fn close(&mut self, id: SurfaceId) {
            self.inner.close(id);
        }

        fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
            self.inner.ready(id)
        }

        fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
            self.inner.present(id, list, fonts)
        }

        fn take_events(&mut self) -> Vec<BackendEvent> {
            std::mem::take(&mut self.queued.borrow_mut())
        }
    }

    /// `PopupPlaced` gives the position the compositor chose: the popup is not opened again, and the position it reports is
    /// the compositor's, with the origin on the output (#119, ADR 0072 point 6).
    #[test]
    fn a_popup_placed_by_the_compositor_keeps_its_surface_and_reports_its_position() {
        let dir = std::env::temp_dir().join(format!("kachel-placed-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, POPUP_PROGRAM).expect("the program is written");
        let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened = Rc::new(Cell::new(0));
        let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
        with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
            assert_eq!(shell.open.len(), 2, "the bar and its popup are open");
            let popup = shell.open[1].id;
            let opens = opened.get();
            queued.borrow_mut().push(BackendEvent::PopupPlaced { surface: popup, x: 5.0, y: -44.0 });
            shell.apply_backend_events();
            assert_eq!(opened.get(), opens, "the popup is not opened again");
            assert_eq!(shell.open.len(), 2, "the popup stays open");
            assert_eq!(shell.open[1].kind.position(), Some((5.0, -44.0)), "the reported position is the compositor's");
            assert_eq!(shell.open[1].origin, (5.0, -44.0), "the origin is the bar's origin plus the position");
        });
        let _ = fs::remove_dir_all(&dir);
    }

    /// `PopupDone` runs the `on_dismiss` of the popup once, and closes the popup, whose node is gone then. A second
    /// `PopupDone` for the closed popup does nothing (#119, ADR 0072 point 9).
    #[test]
    fn a_popup_done_runs_its_on_dismiss_once_and_a_closed_popup_does_nothing() {
        let dir = std::env::temp_dir().join(format!("kachel-done-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, POPUP_PROGRAM).expect("the program is written");
        let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened = Rc::new(Cell::new(0));
        let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
        with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
            let popup = shell.open[1].id;
            queued.borrow_mut().push(BackendEvent::PopupDone(popup));
            shell.apply_backend_events();
            let root = shell.open[0].view.root().expect("a frame");
            assert_eq!(texts(root), vec!["1".to_string()], "on_dismiss ran once");
            assert_eq!(shell.open.len(), 1, "the popup is closed: its node is gone");
            queued.borrow_mut().push(BackendEvent::PopupDone(popup));
            shell.apply_backend_events();
            let root = shell.open[0].view.root().expect("a frame");
            assert_eq!(texts(root), vec!["1".to_string()], "a closed popup runs nothing");
        });
        let _ = fs::remove_dir_all(&dir);
    }

    /// A bar with a clock button, and a panel open from the start with an `on_dismiss` that counts its runs and closes it. The
    /// panel holds a popup of its own (#125). The first text of the bar is the count of dismissals, the second the clicks.
    const PANEL_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state open = true
  state dismissed = 0
  state clicks = 0
  Row {
    Text { text = "{dismissed}" },
    Text { id = "clock", text = "clock", on_click = fn() clicks = clicks + 1 end },
    Text { text = "{clicks}" },
    if open then
      Panel { position = TopRight, keyboard = OnDemand,
        on_dismiss = fn()
          open = false
          dismissed = dismissed + 1
        end,
        width = 80px, height = 40px,
        Popup { placement = Below, Text { text = "p" } },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// Opens the panel program with a queued backend; calls `body` with the shell (#125).
    fn with_panel_program(
        name: &str,
        body: impl FnOnce(&mut Shell<'_, '_, Scripted>, &Rc<std::cell::RefCell<Vec<BackendEvent>>>),
    ) {
        let dir = std::env::temp_dir().join(format!("kachel-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, PANEL_PROGRAM).expect("the program is written");
        let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened = Rc::new(Cell::new(0));
        let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
        with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| body(shell, &queued));
        let _ = fs::remove_dir_all(&dir);
    }

    /// The dismissals and the clicks of the program (#125): the first and the third text of the bar, the button is between them.
    fn counts(shell: &Shell<'_, '_, Scripted>) -> (String, String) {
        let root = shell.open[0].view.root().expect("a frame");
        let texts = texts(root);
        (texts[0].clone(), texts[2].clone())
    }

    /// A focus that leaves a panel with an `on_dismiss` dismisses it once (#125). A focus that moves to the panel's own popup
    /// dismisses nothing, and a focus that stays on no surface does nothing.
    #[test]
    fn a_focus_that_leaves_a_panel_dismisses_it_once() {
        with_panel_program("focus-leaves", |shell, queued| {
            let panel = shell.open[1].id;
            let popup = shell.open[2].id;
            queued.borrow_mut().push(BackendEvent::Focus(Some(panel)));
            shell.apply_backend_events();
            assert_eq!(counts(shell).0, "0", "a focus that arrives dismisses nothing");
            queued.borrow_mut().push(BackendEvent::Focus(Some(popup)));
            shell.apply_backend_events();
            assert_eq!(counts(shell).0, "0", "the panel's own popup keeps the panel");
            queued.borrow_mut().push(BackendEvent::Focus(None));
            shell.apply_backend_events();
            assert_eq!(counts(shell).0, "1", "the focus left the panel: it is dismissed");
            assert_eq!(shell.open.len(), 1, "the panel is closed");
            queued.borrow_mut().push(BackendEvent::Focus(None));
            shell.apply_backend_events();
            assert_eq!(counts(shell).0, "1", "no focus again dismisses nothing");
        });
    }

    /// A batch of a focus loss, a press on the clock button and its release dismisses the panel once, and the press is
    /// consumed: the button's `on_click` does not run (#125). The focus is looked at after the press.
    #[test]
    fn a_press_outside_in_the_batch_of_a_focus_loss_dismisses_once() {
        with_panel_program("batch", |shell, queued| {
            let bar = shell.open[0].id;
            let panel = shell.open[1].id;
            queued.borrow_mut().push(BackendEvent::Focus(Some(panel)));
            shell.apply_backend_events();
            queued.borrow_mut().extend([
                BackendEvent::Focus(None),
                BackendEvent::Pointer { surface: bar, action: PointerAction::Down, x: 2.0, y: 2.0 },
                BackendEvent::Pointer { surface: bar, action: PointerAction::Up, x: 2.0, y: 2.0 },
            ]);
            shell.apply_backend_events();
            assert_eq!(
                counts(shell),
                ("1".to_string(), "0".to_string()),
                "dismissed once, and the press did not click"
            );
            assert_eq!(shell.open.len(), 1, "the panel is closed");
        });
    }

    /// A bar with a button that opens a panel which slides in (ADR 0067), beside the bar (#128).
    const SLIDE_PROGRAM: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  state open = false
  Row { padding = 4px,
    Text { id = "toggle", text = "panel", on_click = fn() open = not open end },
    if open then
      Panel { position = TopRight, margin = 4px,
        padding = 16px, translate_y = 0px ~ Ease(200ms), opacity = 1.0 ~ Ease(200ms), paint = [Fill(p.slate_700)],
        starting = { opacity = 0.0, translate_y = -8px },
        exiting = { opacity = 0.0, translate_y = -8px },
        Text { text = "sliding" } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// A bar with a button whose hover transition waits 150 ms before it starts (#128).
    const DELAY_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Text {
    text = "delay",
    padding = 8px, paint = [Fill(#333333)] ~ Delay(150ms, Linear(200ms)), hover = { paint = [Fill(#5e81ac)] },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// A bar with a button that moves a panel from the left to the right, and a button that sets a state to the value it has
    /// (#128). The panel's content does not change when it moves.
    const MOVE_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state right = false
  Row { padding = 4px,
    Text { text = "move", on_click = fn() right = not right end },
    Text { text = "same", on_click = fn() right = true end },
    Panel { position = if right then TopRight else TopLeft end, width = 80px, height = 40px,
      Text { text = "p" } },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// A headless backend that also moves a surface in place when the shell asks (ADR 0073), as a compositor does for a
    /// panel, and gives the events the test queues (#128).
    struct Movable {
        inner: Headless,
        queued: Rc<std::cell::RefCell<Vec<BackendEvent>>>,
    }

    impl SurfaceBackend for Movable {
        fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
            self.inner.open(desc)
        }

        fn close(&mut self, id: SurfaceId) {
            self.inner.close(id);
        }

        fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
            self.inner.ready(id)
        }

        fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
            self.inner.present(id, list, fonts)
        }

        fn resize(&mut self, id: SurfaceId, desc: &SurfaceDesc) -> bool {
            self.inner.sizes.insert(id, (desc.width, desc.height));
            true
        }

        fn take_events(&mut self) -> Vec<BackendEvent> {
            std::mem::take(&mut self.queued.borrow_mut())
        }
    }

    /// Runs `program` on a `Movable` backend, then calls `check` with the shell and the queue of its events (#128).
    fn with_movable(
        name: &str,
        program: &str,
        check: impl FnOnce(&mut Shell<'_, '_, Movable>, &Rc<std::cell::RefCell<Vec<BackendEvent>>>),
    ) {
        let dir = std::env::temp_dir().join(format!("kachel-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, program).expect("the program is written");
        let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
        let backend = Movable { inner: Headless::default(), queued: Rc::clone(&queued) };
        with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| check(shell, &queued));
        let _ = fs::remove_dir_all(&dir);
    }

    /// A press and a release at the centre of `at` on `surface`, as the backend reports them (#128).
    fn click_centre<B: SurfaceBackend>(
        shell: &mut Shell<'_, '_, B>,
        queued: &Rc<std::cell::RefCell<Vec<BackendEvent>>>,
        surface: SurfaceId,
        at: Bounds,
    ) {
        let (x, y) = (at.x + at.w / 2.0, at.y + at.h / 2.0);
        queued.borrow_mut().extend([
            BackendEvent::Pointer { surface, action: PointerAction::Down, x, y },
            BackendEvent::Pointer { surface, action: PointerAction::Up, x, y },
        ]);
        shell.apply_backend_events();
        shell.frame();
    }

    /// The number of frames the backend presented on `id` (#128).
    fn presented(shell: &Shell<'_, '_, Movable>, id: SurfaceId) -> u64 {
        shell.backend().inner.presented(id)
    }

    /// A headless backend that refuses every popup, as the backend did before M5-12 (W0014), and gives the events the test
    /// queues (#127).
    struct RefusingPopups {
        inner: Headless,
        queued: Rc<std::cell::RefCell<Vec<BackendEvent>>>,
    }

    impl SurfaceBackend for RefusingPopups {
        fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
            if desc.popup.is_some() {
                return Err("popups are refused".to_string());
            }
            self.inner.open(desc)
        }

        fn close(&mut self, id: SurfaceId) {
            self.inner.close(id);
        }

        fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
            self.inner.ready(id)
        }

        fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
            self.inner.present(id, list, fonts)
        }

        fn take_events(&mut self) -> Vec<BackendEvent> {
            std::mem::take(&mut self.queued.borrow_mut())
        }
    }

    /// A button opens a panel that holds a popup the backend refuses, and two texts of a `for` with the same id (#127).
    /// No literal is duplicated, so `check` is silent (as in `duplicate_id_runtime`).
    const REFUSED_POPUP_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state open = false
  state items = [1, 2]
  Row { padding = 4px,
    Text { text = "toggle", on_click = fn() open = not open end },
    if open then
      Panel { position = TopRight, margin = 4px, width = 120px, height = 40px,
        for n in items key n do
          Text { id = "same", text = "item {n}" },
        end,
        Popup { width = 80px, height = 40px, Text { text = "p" } },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// A closed surface leaves no entry behind: the refused popup of its panel (`skipped_popups`) and the duplicate id
    /// it warned about (`warned_ids`) are dropped when it closes, so opening and closing the panel three times ends with
    /// both lists empty (#127).
    #[test]
    fn a_closed_surface_leaves_no_skipped_popup_or_warned_id_behind() {
        let dir = std::env::temp_dir().join(format!("kachel-closed-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, REFUSED_POPUP_PROGRAM).expect("the program is written");
        let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
        let backend = RefusingPopups { inner: Headless::default(), queued: Rc::clone(&queued) };
        with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
            let bar = shell.open[0].id;
            let at = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            for cycle in 1..=3 {
                click_centre(shell, &queued, bar, at);
                assert_eq!(shell.open.len(), 2, "cycle {cycle}: the panel is open");
                assert!(!shell.skipped_popups.is_empty(), "cycle {cycle}: the refused popup is recorded while open");
                let panel = format!("panel-{cycle}");
                assert!(
                    shell.warned_ids.iter().any(|(surface, _)| *surface == panel),
                    "cycle {cycle}: the duplicate id of the panel is recorded while it is open: {:?}",
                    shell.warned_ids
                );
                click_centre(shell, &queued, bar, at);
                assert_eq!(shell.open.len(), 1, "cycle {cycle}: the panel is closed");
            }
            assert!(shell.skipped_popups.is_empty(), "no refused popup is left: {:?}", shell.skipped_popups);
            // The bar stays open and its own tree holds the panel's content, so its W0015 entry stays (once per surface).
            assert!(
                shell.warned_ids.iter().all(|(surface, _)| !surface.starts_with("panel-")),
                "no duplicate id of a closed panel is left: {:?}",
                shell.warned_ids
            );
        });
        let _ = fs::remove_dir_all(&dir);
    }

    /// A panel that slides in beside a still bar: every frame of the slide presents the panel, and the bar at most once
    /// (#128). The bar's draw list does not change while the panel slides.
    #[test]
    fn a_panel_sliding_beside_a_still_bar_presents_the_bar_once_and_the_panel_every_frame() {
        with_movable("slide-beside", SLIDE_PROGRAM, |shell, queued| {
            let bar = shell.open[0].id;
            let at = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            click_centre(shell, queued, bar, at);
            assert_eq!(shell.open.len(), 2, "the panel opened");
            let panel = shell.open[1].id;
            let bar_start = presented(shell, bar);
            let mut steps = 0;
            while shell.open[1].view.is_running() {
                assert!(steps < 100, "the slide settles");
                shell.tree.runtime().advance(16).expect("a fake clock");
                let before = presented(shell, panel);
                shell.frame();
                assert_eq!(presented(shell, panel), before + 1, "the panel is presented on each frame of its slide");
                steps += 1;
            }
            assert!(steps >= 5, "the panel slides over several frames: {steps}");
            assert!(presented(shell, bar) - bar_start <= 1, "the bar is presented at most once while the panel slides");
        });
    }

    /// A transition with a delay is presented during the delay too, since its motion runs: the frames go on until it has
    /// finished (#128). An unchanged draw list is not presented unless its motion runs.
    #[test]
    fn a_transition_with_a_delay_is_presented_during_the_delay_and_finishes() {
        with_movable("delay-presents", DELAY_PROGRAM, |shell, _| {
            let b = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
            let id = shell.open[0].id;
            shell.pointer_event(id, PointerAction::Move, x, y);
            shell.frame();
            assert!(shell.open[0].view.is_running(), "the hover starts the transition");
            let mut elapsed = 0;
            let mut during_delay = 0;
            let mut steps = 0;
            while shell.open[0].view.is_running() {
                assert!(steps < 1_000, "the transition settles");
                shell.tree.runtime().advance(16).expect("a fake clock");
                elapsed += 16;
                let before = presented(shell, id);
                shell.frame();
                assert_eq!(presented(shell, id), before + 1, "a frame of the transition is presented at {elapsed} ms");
                if elapsed <= 150 {
                    during_delay += 1;
                }
                steps += 1;
            }
            assert!(during_delay >= 1, "a frame is presented during the delay");
            assert!(elapsed >= 200 + 150, "the transition ends after its delay and duration: {elapsed} ms");
        });
    }

    /// A panel moved in place, with the same content, is presented, since the compositor waits for a commit (#128).
    #[test]
    fn a_panel_moved_in_place_with_an_unchanged_list_is_presented() {
        with_movable("moved-panel", MOVE_PROGRAM, |shell, queued| {
            let bar = shell.open[0].id;
            let at = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            let panel = shell.open[1].id;
            let before = presented(shell, panel);
            click_centre(shell, queued, bar, at);
            assert_eq!(shell.open[1].id, panel, "the panel is moved in place, not opened again");
            assert!(matches!(shell.open[1].kind.position(), Some((x, _)) if x > 0.0), "the panel moved to the right");
            assert_eq!(presented(shell, panel), before + 1, "the moved panel is presented once");
        });
    }

    /// A state change that paints the same draw list presents nothing (#128): the frame is drawn, and not presented.
    #[test]
    fn a_state_change_that_paints_the_same_presents_nothing() {
        with_movable("same-paint", MOVE_PROGRAM, |shell, queued| {
            let bar = shell.open[0].id;
            let at = buttons(shell.open[0].view.root().expect("a frame"))[1];
            let before = (presented(shell, bar), shell.open[0].frames);
            click_centre(shell, queued, bar, at);
            assert_eq!(
                (presented(shell, bar), shell.open[0].frames),
                before,
                "a redraw with the same list is not presented, and no frame is counted"
            );
        });
    }

    /// A bar whose button removes a panel that has an `exiting` modifier, with a popup inside the panel. The panel leaves with
    /// its content and its popup (#128).
    const LEAVING_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state open = true
  Row {
    Text { id = "toggle", text = "toggle", on_click = fn() open = not open end },
    if open then
      Panel { position = TopRight, width = 80px, height = 40px, opacity = 1.0 ~ Ease(200ms), exiting = { opacity = 0.0 },
        Text { text = "content" },
        Popup { placement = Below, Text { text = "inner" } },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// A panel that leaves still shows its content and its popup while it leaves (#128): its surface keeps the content it
    /// showed last, and the popup stays with it until the leaving has finished.
    #[test]
    fn a_leaving_panel_shows_its_content_and_its_popup_until_it_has_left() {
        with_movable("leaving-panel", LEAVING_PROGRAM, |shell, queued| {
            let bar = shell.open[0].id;
            assert_eq!(shell.open.len(), 3, "the bar, the panel and its popup are open");
            let at = buttons(shell.open[0].view.root().expect("a frame"))[0];
            click_centre(shell, queued, bar, at);
            assert!(shell.open.len() >= 2, "the panel is still open while it leaves");
            let panel =
                shell.open.iter().find(|open| matches!(open.kind, SurfaceKind::Panel { .. })).expect("the panel");
            assert!(
                texts(panel.view.root().expect("a frame")).contains(&"content".to_string()),
                "the panel shows its content"
            );
            let mut steps = 0;
            while shell.open.len() > 1 {
                assert!(steps < 200, "the leaving panel closes");
                shell.tree.runtime().advance(16).expect("a fake clock");
                shell.frame();
                steps += 1;
            }
            assert!(steps >= 5, "the panel leaves over several frames: {steps}");
        });
    }

    fn texts(node: &Node) -> Vec<String> {
        let mut out = Vec::new();
        if let Kind::Text { text } = &node.data.kind {
            out.push(text.clone());
        }
        for child in &node.children {
            out.extend(texts(child));
        }
        out
    }

    /// Whether `node` is a button of the test programs: an element with a click handler or a `hover` block.
    fn is_button(node: &Node) -> bool {
        node.data.handlers.click
            || node.data.look.blocks.iter().any(|(kind, _)| matches!(kind, crate::style::ModifierKind::Hover))
    }

    /// The bounds of the buttons of `node`, in tree order (#128).
    fn buttons(node: &Node) -> Vec<Bounds> {
        let mut out = Vec::new();
        if is_button(node) {
            out.push(node.bounds);
        }
        for child in &node.children {
            out.extend(buttons(child));
        }
        out
    }

    fn first_button(node: &Node) -> Option<Bounds> {
        if is_button(node) {
            return Some(node.bounds);
        }
        node.children.iter().find_map(first_button)
    }

    /// One frame's work after a change: a snapshot of the tree, the pointer marked, the layout with `previous`, and the paint.
    /// Returns the pass and the time in microseconds (the backend is not timed).
    fn timed_frame(
        shell: &Shell<'_, '_, Headless>,
        pointer: &Pointer,
        laid: &Laid,
        fs: &mut FontSystem,
        measure: &mut Measure,
    ) -> (LayoutPass, f64) {
        let open = &shell.open[0];
        let (width, height, scale) = (open.desc.width, open.desc.height, open.desc.scale);
        let start = Instant::now();
        let (mut node, _) = shell.tree.surface_snapshot(open.scope);
        mark(&mut node, "0", pointer, None);
        let (pass, _) = layout(&mut node, (width, height, scale), fs, measure, laid, None);
        let mut painter =
            Painter::new(fs, width as u32, height as u32, scale, BACKGROUND).expect("a non-empty surface");
        paint(&node, &mut painter);
        let _ = painter.finish();
        (pass, start.elapsed().as_secs_f64() * 1e6)
    }

    fn median(mut times: Vec<f64>) -> f64 {
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    }

    /// A bar whose first text takes the hover colour, and whose `on_hover` writes a state that the second text shows
    /// (#143).
    const HOVER_STATE_PROGRAM: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  state entered = false
  Row { padding = 4px,
    Text { text = "hover", padding = 8px, paint = [Fill(p.slate_700)], hover = { paint = [Fill(p.slate_500)] },
      on_hover = fn(inside) entered = inside end },
    Text { text = if entered then "in" else "out" end },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// A bar with a button that opens a panel, whose text has a hover colour (#143).
    const PANEL_HOVER_PROGRAM: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  state open = false
  Row { padding = 4px,
    Text { id = "toggle", text = "panel", on_click = fn() open = not open end },
    if open then
      Panel { position = TopRight, margin = 4px, width = 120px, height = 40px,
        Text { text = "inside", padding = 8px, hover = { paint = [Fill(p.slate_500)] } } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

    /// Runs the one-bar program `source` on a headless shell with the fake niri `FAKE`, then calls `check` (#143).
    fn with_source(source: &str, check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kachel-source-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, source).expect("the program is written");
        with_program(std::slice::from_ref(&file), FAKE, check);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Steps the fake clock by 16 ms and draws the frame, until no surface runs a motion (#143).
    fn run_motion<B: SurfaceBackend>(shell: &mut Shell<'_, '_, B>) {
        let mut steps = 0;
        while shell.open.iter().any(|open| open.view.motion().is_animating()) {
            assert!(steps < 200, "the motion settles");
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
            steps += 1;
        }
    }

    /// The vertical translation of the root of the surface `open`, as its last frame shows it (#143).
    fn translate_y(open: &Open) -> f32 {
        let root = open.view.root().expect("a frame");
        root.folded.as_ref().expect("a built-in node").computed.translate[1]
    }

    /// A hover without a handler is drawn without the program: the walks of the tree do not change (#143).
    #[test]
    fn a_hover_without_a_handler_does_not_reach_the_program() {
        with_bar(|shell| {
            let walks = shell.tree.walks.get();
            let frames = shell.open[0].frames;
            let (x, y) = button_centre(shell, 0);
            pointer_to(shell, x, y);
            assert_eq!(shell.tree.walks.get(), walks, "the hover runs no program code");
            assert_eq!(shell.open[0].frames, frames + 1, "the hover is drawn");
            let button = &shell.open[0].view.root().expect("a frame").children[0].children[0];
            assert!(button.hovered, "the button shows its hover");
        });
    }

    /// A hover whose `on_hover` writes a state reaches the program, and its tree is walked (#143).
    #[test]
    fn a_hover_whose_handler_writes_state_reaches_the_program() {
        with_source(HOVER_STATE_PROGRAM, |shell| {
            let walks = shell.tree.walks.get();
            let (x, y) = button_centre(shell, 0);
            pointer_to(shell, x, y);
            assert!(shell.tree.walks.get() > walks, "the handler runs in the program, which walks the tree");
        });
    }

    /// A panel that slides in and out runs no program code while it moves, and the bar is not presented again (#143).
    #[test]
    fn a_slide_runs_no_program_code() {
        with_movable("slide-walks", SLIDE_PROGRAM, |shell, queued| {
            let bar = shell.open[0].id;
            let at = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            click_centre(shell, queued, bar, at);
            assert_eq!(shell.open.len(), 2, "the panel opened");
            let panel = shell.open[1].id;
            let (bar_start, panel_start) = (presented(shell, bar), presented(shell, panel));
            let walks = shell.tree.walks.get();
            run_motion(shell);
            assert_eq!(shell.tree.walks.get(), walks, "the slide runs no program code");
            assert!(presented(shell, panel) > panel_start, "the panel was presented during its slide");
            assert_eq!(presented(shell, bar), bar_start, "the bar was not presented again");
            // Closing the panel runs the program once; the slide out runs none.
            let walks = shell.tree.walks.get();
            click_centre(shell, queued, bar, at);
            assert_eq!(shell.tree.walks.get(), walks + 1, "the click that closes the panel walks the tree once");
            run_motion(shell);
            assert_eq!(shell.tree.walks.get(), walks + 1, "the slide out runs no program code");
        });
    }

    /// A panel closed in the middle of its slide leaves from the values it shows, and does not jump back (#143).
    #[test]
    fn a_panel_closed_in_the_middle_of_its_slide_leaves_from_what_it_shows() {
        with_movable("slide-close", SLIDE_PROGRAM, |shell, queued| {
            let bar = shell.open[0].id;
            let at = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            click_centre(shell, queued, bar, at);
            for _ in 0..6 {
                shell.tree.runtime().advance(16).expect("a fake clock");
                shell.frame();
            }
            assert!(shell.open[1].view.is_running(), "the slide is still going");
            let before = translate_y(&shell.open[1]);
            click_centre(shell, queued, bar, at);
            let after = translate_y(&shell.open[1]);
            assert!(
                (after - before).abs() < 2.0,
                "the panel leaves from {before} px, and it shows {after} px after the close"
            );
        });
    }

    /// A hover in a panel draws the panel, and not the bar that holds it: the bar's frames and list are the same
    /// (#143).
    #[test]
    fn a_hover_in_a_panel_does_not_draw_the_bar() {
        with_movable("hover-in-panel", PANEL_HOVER_PROGRAM, |shell, queued| {
            let bar = shell.open[0].id;
            let at = first_button(shell.open[0].view.root().expect("a frame")).expect("a button");
            click_centre(shell, queued, bar, at);
            assert_eq!(shell.open.len(), 2, "the panel opened");
            run_motion(shell);
            let (bar_frames, bar_list) = (shell.open[0].frames, shell.open[0].view.list().cloned());
            let (panel, panel_frames) = (shell.open[1].id, shell.open[1].frames);
            let text = shell.open[1].view.root().expect("a frame").children[0].bounds;
            let (x, y) = (text.x + text.w / 2.0, text.y + text.h / 2.0);
            shell.pointer_event(panel, PointerAction::Move, x, y);
            shell.frame();
            assert_eq!(shell.open[0].frames, bar_frames, "the bar is not drawn again");
            assert_eq!(shell.open[0].view.list().cloned(), bar_list, "the bar's list is the same");
            assert!(shell.open[1].frames > panel_frames, "the panel is drawn");
            assert!(
                shell.open[1].view.root().expect("a frame").children[0].hovered,
                "the text of the panel is hovered"
            );
        });
    }

    /// The time of one hover frame of the sample bar (`examples/bar`, three workspaces): the layout reused from the idle
    /// frame, and a full layout, each the median of 50 frames, in microseconds (ADR 0064). Run it on a release build:
    /// `cargo test --release -p kachel-ui hover_frame_timing -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing: cargo test --release -p kachel-ui hover_frame_timing -- --ignored --nocapture"]
    fn hover_frame_timing() {
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/bar");
        with_program(std::slice::from_ref(&project), FAKE, |shell| {
            let idle = shell.open[0].view.root().expect("a frame").clone();
            let button = first_button(&idle).expect("a button");
            let (x, y) = (button.x + button.w / 2.0, button.y + button.h / 2.0);
            let id = shell.open[0].id;
            shell.pointer_event(id, PointerAction::Move, x, y);
            let hovered = shell.open[0].view.pointer().clone();
            let mut fs = font_system();
            let mut measure = Measure::default();
            let (mut reused, mut full) = (Vec::new(), Vec::new());
            let open = &shell.open[0];
            let idle_laid = Laid::of(&idle, (open.desc.width, open.desc.height, open.desc.scale));
            for _ in 0..50 {
                let (pass, us) = timed_frame(shell, &hovered, &idle_laid, &mut fs, &mut measure);
                assert_eq!(pass, LayoutPass::Reused, "the hover changes only paint values");
                reused.push(us);
                let (pass, us) = timed_frame(shell, &hovered, &Laid::default(), &mut fs, &mut measure);
                assert_eq!(pass, LayoutPass::Full);
                full.push(us);
            }
            println!(
                "hover frame of examples/bar, median of 50: layout reused {:.1} us, full layout {:.1} us",
                median(reused),
                median(full)
            );
        });
    }
}
