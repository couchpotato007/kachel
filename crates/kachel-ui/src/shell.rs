//! The surfaces of a shell (SPEC 10.4, 10.6, ADR 0030). The runtime queues the surfaces that the program opens and closes; this
//! module takes them, builds their trees (`Tree`), and runs the frame model: each iteration of the loop handles the events,
//! then lays out and renders the surfaces with damage and presents them on a backend. A surface without damage is not laid
//! out or rendered, so an idle shell renders nothing.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

use kachel_ir::{Anchor, FnId, Panic, Program, Runtime, SurfaceEvent, SurfaceRequest};
use kachel_render::{font_system, DrawList, FontSystem, Frame, Painter, RenderError};
use serde_json::{json, Value as Json};

use crate::inspect::{mark, Inspector, Pointer};
use crate::reload::{CarriedSurface, Carry, Check, Reload, QUIET_MS};
use crate::{layout, paint, scene, Node, Tree};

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
    /// The logical size of the next frame of the surface, if the backend can take one now. A surface that is not ready
    /// keeps its damage until it is (a Wayland surface is ready once it is configured and its last frame was shown).
    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)>;
    /// Presents what the surface paints: its draw list, at the surface's size in pixels (its logical size times the
    /// scale). A backend draws it with the renderer `KACHEL_RENDERER` names, or counts it (`Headless`). Ok(false) when
    /// the surface could not take the frame now (the damage stays, the frame is not counted); an error is the first one
    /// of the shell, and the surface then gets no frame.
    fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError>;
    /// What happened in the backend since the last call.
    fn take_events(&mut self) -> Vec<BackendEvent> {
        Vec::new()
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

/// An open surface of the shell: its id in the runtime and in the backend, its scope in the tree, what it was opened with,
/// its frames so far, and its last frame.
pub(crate) struct Open {
    pub(crate) request: u64,
    pub(crate) scope: usize,
    pub(crate) id: SurfaceId,
    pub(crate) desc: SurfaceDesc,
    pub(crate) frames: u64,
    /// The laid-out tree and the draw list of the last render (set by `frame`).
    pub(crate) last: Option<(Node, DrawList)>,
    /// The frame of `last`, drawn on demand (a screenshot, a snapshot) and cleared when a new list arrives.
    pub(crate) frame: Option<Frame>,
    /// The pointer over the surface: the hovered and the pressed nodes (SPEC 11.4), applied to each render.
    pub(crate) pointer: Pointer,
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
    pub(crate) open: Vec<Open>,
    /// The socket the inspector opens at the first surface, until it is open, and whether it holds the fake clock (ADR 0031).
    pub(crate) inspect_path: Option<(PathBuf, bool)>,
    /// The inspector, once its socket is open.
    pub(crate) inspector: Option<Inspector>,
    /// Gets the panics of the handlers of the inspector as they happen (ADR 0031).
    pub(crate) reporter: Option<Reporter>,
    /// The surfaces the backend refused to open (E0016).
    refused: usize,
    /// The hot reload of the shell (ADR 0034).
    pub(crate) reload: Reload,
    /// The surfaces of the last generation that this one may reuse; the ones it does not reopen are closed after its first
    /// pass over the loop (ADR 0034).
    carried: Vec<CarriedSurface>,
    /// Called once, when `run` has started `main` (ADR 0058, point 1). Set by `after_main_starts`.
    after_main: Option<Box<dyn FnOnce()>>,
    /// The first render that the renderer of `KACHEL_RENDERER` could not draw (E0024, E0028). Its surfaces get no frame.
    render_error: Option<kachel_render::RenderError>,
}

/// A function that is given the panics of the inspector's requests.
pub(crate) type Reporter = Box<dyn FnMut(&Panic)>;

impl<'s, 'a, B: SurfaceBackend> Shell<'s, 'a, B> {
    /// A shell of `program` on `runtime`, presented on `backend`. The runtime takes the surfaces of `shell.bar` from now on.
    pub fn new(runtime: &'s mut Runtime<'a>, program: &'a Program, backend: B) -> Self {
        runtime.enable_surfaces();
        Shell {
            tree: Tree::new(runtime, program),
            backend,
            fonts: font_system(),
            open: Vec::new(),
            inspect_path: None,
            inspector: None,
            reporter: None,
            refused: 0,
            reload: Reload::new(),
            carried: Vec::new(),
            after_main: None,
            render_error: None,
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
    pub fn resume(&mut self, carry: Carry) {
        self.reload.generation = carry.generation;
        self.reload.started = carry.started;
        self.reload.ms = carry.ms;
        self.reload.compiled = carry.compiled;
        self.tree.adopt(carry.states);
        self.carried = carry.surfaces;
    }

    /// The backend, and what the next generation of the program keeps: the generation, the states (ADR 0034), and the times
    /// of the reloads (ADR 0053, point 2).
    pub fn into_parts(self) -> (B, Carry) {
        let mut surfaces = self.carried;
        surfaces.extend(self.open.iter().map(|open| CarriedSurface {
            id: open.id,
            desc: open.desc.clone(),
            frames: open.frames,
        }));
        let carry = Carry {
            generation: self.reload.generation,
            states: self.tree.carry_out(),
            surfaces,
            started: self.reload.started,
            ms: self.reload.ms,
            compiled: self.reload.compiled,
        };
        (self.backend, carry)
    }

    /// The number of surfaces the backend refused to open (each was reported as E0016).
    pub fn refused(&self) -> usize {
        self.refused
    }

    /// Opens the inspector socket at `path` when the program opens its first surface (ADR 0031). The socket is removed when
    /// the shell is dropped. With `hold_clock`, a fake clock moves only with `time.advance`.
    pub fn inspect_at(&mut self, path: PathBuf, hold_clock: bool) {
        self.inspect_path = Some((path, hold_clock));
    }

    /// Calls `report` for each panic of an inspector request (a handler), as it happens (ADR 0031).
    pub fn report_panics(&mut self, report: impl FnMut(&Panic) + 'static) {
        self.reporter = Some(Box::new(report));
    }

    /// Calls `f` once, when `run` has started `main` and before its loop (ADR 0058, point 1).
    pub fn after_main_starts(&mut self, f: impl FnOnce() + 'static) {
        self.after_main = Some(Box::new(f));
    }

    /// Runs `main` and then the loop until nothing is pending (SPEC 7): the events are handled, the trees of the surfaces are
    /// settled, and the surfaces with damage are rendered, in each iteration (SPEC 10.4). Returns the panics of the callbacks
    /// and of the components, in order. A panic of `main` ends the run.
    pub fn run(&mut self, main: FnId) -> Result<Vec<Panic>, Panic> {
        self.backend.start(self.tree.runtime());
        self.tree.runtime().start_main(main)?;
        if let Some(hook) = self.after_main.take() {
            hook();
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
            if !self.tree.runtime().step() {
                break;
            }
            self.serve_inspector();
            if self.reload.run_due() {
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
            if open.last.is_some() {
                frame_of(open, &mut self.fonts)?;
            }
        }
        Ok(self
            .open
            .iter()
            .filter_map(|open| {
                let (node, _) = open.last.as_ref()?;
                let frame = open.frame.as_ref()?;
                let mut scene = scene(node, open.desc.width as u32, open.desc.height as u32, open.desc.scale);
                if let Json::Object(map) = &mut scene {
                    map.insert("frames".into(), json!(open.frames));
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
        for event in events {
            match event {
                BackendEvent::Outputs(outputs) => self.tree.runtime().set_outputs(outputs),
                BackendEvent::Pointer { surface, action, x, y } => self.pointer_event(surface, action, x, y),
            }
        }
        self.tree.settle();
        self.frame();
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
        };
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
                    eprintln!("error[E0016]: {message}");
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
            frames,
            last: None,
            frame: None,
            pointer: Pointer::default(),
        });
        if let Some((path, hold_clock)) = self.inspect_path.take() {
            match Inspector::open(path.clone(), self.tree.runtime(), hold_clock) {
                Ok(inspector) => self.inspector = Some(inspector),
                Err(message) => eprintln!("error[E0015]: {message}: {}", path.display()),
            }
        }
        if let Some(root) = self.reload.watch.take() {
            let (pending, due) = (Rc::clone(&self.reload.pending), Rc::clone(&self.reload.due));
            let on_change: Rc<dyn Fn()> = Rc::new(move || pending.set(true));
            let on_quiet: Rc<dyn Fn()> = Rc::new(move || due.set(true));
            if let Err(e) = self.tree.runtime().watch_files(&root, QUIET_MS, on_change, on_quiet) {
                eprintln!("warning[W0010]: hot reload cannot watch the project root {}: {e}", root.display());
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
        self.backend.close(open.id);
        self.tree.remove_surface(open.scope);
    }

    /// Lays out and renders each surface with damage, and presents its frame (SPEC 10.4). A surface without damage is not
    /// touched.
    pub(crate) fn frame(&mut self) {
        for scope in self.tree.take_damage() {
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
            let pointer = open.pointer.clone();
            let mut node = self.tree.surface_snapshot(scope);
            mark(&mut node, "0", &pointer);
            layout(&mut node, width, height, &mut self.fonts);
            let mut painter = Painter::new(&mut self.fonts, width as u32, height as u32, scale, BACKGROUND)
                .expect("a non-empty surface");
            paint(&node, &mut painter);
            let list = painter.finish();
            match self.backend.present(open.id, &list, &mut self.fonts) {
                Ok(true) => {}
                Ok(false) => {
                    self.tree.damage(scope);
                    continue;
                }
                Err(e) => {
                    self.render_error.get_or_insert(e);
                    continue;
                }
            }
            open.frames += 1;
            open.last = Some((node, list));
            open.frame = None;
        }
    }
}

/// The frame of the last list of an open surface, drawn now if it was not drawn yet. None if the surface has no list.
pub(crate) fn frame_of<'o>(open: &'o mut Open, fonts: &mut FontSystem) -> Result<Option<&'o Frame>, RenderError> {
    if open.frame.is_none() {
        let Some((_, list)) = &open.last else {
            return Ok(None);
        };
        open.frame = Some(kachel_render::render(list, fonts)?);
    }
    Ok(open.frame.as_ref())
}
