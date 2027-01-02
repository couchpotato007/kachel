//! The program side of a shell (SPEC 10.4, 10.6, ADR 0030, ADR 0078): the tree of the program, the facts of its nodes, the
//! handlers, the inspector and the hot reload. The runtime queues the surfaces that the program opens and closes; this module
//! builds their trees (`Tree`), commits what changed to the render side, and runs the handlers of the events that come back.
//! On a display the render side has its own thread; else both run on the loop of the runtime, in turns (`link.rs`).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use kachel_ir::{
    drag_argument, load_argument, owned_bool, owned_record, owned_str, wheel_argument, FileEvent, FnId, Owned, Panic,
    Program, Runtime, SurfaceEvent, SurfaceRequest, ROOT_OWNER,
};
use kachel_render::{Frame, RenderError};
use serde_json::{json, Value as Json};

use crate::backend::{Button, SurfaceBackend};
use crate::engine::Engine;
use crate::facts::Facts;
use crate::inspect::{CarriedWait, Inspector};
use crate::link::{Render, RenderSettings};
use crate::message::{
    join_moves, Action, Answer, BarChange, BarId, Commit, Event, KeyPress, NodeRef, Question, Shown, ToProgram,
    ToRender,
};
use crate::motion::FRAME_MS;
use crate::reload::{Carry, Check, Reload, QUIET_MS};
use crate::render_side::SurfaceKind;
use crate::{scene, Tree};

/// One open bar as the snapshot of a run shows it (ADR 0030): its name, its output, the number of frames rendered for
/// it, its scene (as `kachel render` writes it, with `frames`), and its last frame.
pub struct SurfaceView {
    pub name: String,
    pub output: String,
    pub frames: u64,
    pub scene: Json,
    pub frame: Frame,
}

/// The shell of a run: the program side, and the render side that it exchanges messages with.
pub struct Shell<'s, 'a, B: SurfaceBackend> {
    pub(crate) tree: Tree<'s, 'a>,
    pub(crate) render: Render<B>,
    /// The number of the generation that this shell runs (ADR 0034).
    generation: u64,
    /// The messages of the render side that wait until the inspector has its reply.
    later: Vec<ToProgram>,
    /// The secret texts that the answers of the inspector hide, seen since the call that asked (ADR 0119, point 6).
    pub(crate) secret_seen: Vec<String>,
    /// The secret texts of the last collection that worked: they stay hidden while the trees cannot be read (ADR 0119).
    pub(crate) secret_last: Vec<String>,
    /// The open bars: their names and the scopes of their trees.
    bars: Vec<(BarId, usize)>,
    /// The bars opened and closed since the last commit.
    changes: Vec<BarChange>,
    /// The number of the last event that was handled, and the one that the last commit named.
    handled: u64,
    acknowledged: u64,
    /// The Tab events that no `on_key` took, since the last commit (#251): the commit lists them.
    untaken: Vec<u64>,
    /// The number of the last commit of this generation; 0 before the first.
    commits: u64,
    /// Every surface of this generation has shown a frame.
    all_shown: bool,
    /// The sizes of the outputs, as the render side has them.
    outputs: BTreeMap<String, (f32, f32)>,
    /// The facts of the nodes of each bar and of its popups and panels (ADR 0078, #142). A commit merges the facts of its
    /// tree; those of the nodes that are gone are dropped when the render side shows them no more (`ToProgram::Left`).
    facts: HashMap<BarId, Facts>,
    /// The socket the inspector opens at the first surface, until it is open, and whether it holds the fake clock (ADR 0031).
    pub(crate) inspect_path: Option<(PathBuf, bool)>,
    /// The absolute path of the program that runs, as `kachel run` was given it: `call.list` names it (ADR 0111).
    pub(crate) program: Option<PathBuf>,
    /// The inspector, once its socket is open.
    pub(crate) inspector: Option<Inspector>,
    /// The `wait`s of the inspector that wait for the shell to become idle, on a real clock (#122).
    pub(crate) parked: Vec<crate::inspect::Parked>,
    /// Set on a resumed inspector until each surface of this generation has its first frame (#122): until then it answers
    /// nothing, so a `tree` right after a reload shows the new surfaces.
    pub(crate) awaits_first_frame: bool,
    /// Gets the panics of the handlers as they happen (ADR 0031).
    reporter: Option<Reporter>,
    /// Whether the panics of components and callbacks go to the reporter as they happen (`report_as_they_happen`).
    live_panics: bool,
    /// Whether such a panic was reported: the exit code of the run knows it by this.
    reported_live: bool,
    /// The bars the backend refused to open (E0016).
    refused: usize,
    /// The hot reload of the shell (ADR 0034).
    pub(crate) reload: Reload,
    /// The engine of this generation as `backend` reports it (ADR 0110). The command that runs the shell sets it.
    pub(crate) engine: Engine,
    /// Set by the frame clock (ADR 0067) when the frame that the render side asked for is due.
    pub(crate) frame_due: Rc<Cell<bool>>,
    /// The memory release (ADR 0058): called when `run` has started `main`, and after the first frame that is presented.
    /// Set by `after_main_starts`.
    release_memory: Option<Box<dyn FnMut()>>,
    /// The first frame that could not be drawn (E0028). The surfaces get no frame.
    render_error: Option<RenderError>,
    /// The texture size of the device, once it is known: the loader was given it (M7-12).
    texture_limit: Option<u32>,
    /// A picture changed by the texture size, which the frame after the wait of a fake clock shows (M7-12).
    pictures_changed: bool,
    /// The revision of the tree (#121): it starts at 1 and counts the changes the inspector can see (see
    /// `sync_revision`).
    pub(crate) revision: u64,
    /// The hash of the tree structure the revision was last synced with. `None` before the first request.
    pub(crate) revision_seen: Option<u64>,
    /// The program that replaces a failed lock program (ADR 0117, #309), made when the rescue happens. Set by `rescue_with`
    /// for the first generation of a lock program with a DIR; None otherwise, and after the rescue.
    rescue: Option<Box<dyn FnOnce() -> Program>>,
    /// The reason of the rescue, once it happened: the driver prints W0030 with it and `lock.status` names it.
    rescued: Option<String>,
    /// A check was granted and then the content panicked: nothing is committed any more and the run ends (ADR 0117, #309).
    ending: bool,
}

/// A function that is given the panics of the handlers.
type Reporter = Box<dyn FnMut(&Panic)>;

/// Which part of an event ran, for the answer of the inspector.
#[derive(Default)]
pub(crate) struct Delivered {
    /// The path of the node whose `on_key` took the key.
    pub(crate) taken_by: Option<String>,
    /// The key was taken by no node and dismissed its surface.
    pub(crate) escaped: bool,
    /// The path of the node whose `on_click` ran for an Enter or a Space (#251).
    pub(crate) clicked: Option<String>,
}

/// The record a key handler takes (#115): its labels are sorted, as the record type of `on_key` is.
fn key_record(press: &KeyPress) -> Owned {
    owned_record(vec![
        (Arc::from("alt"), owned_bool(press.alt)),
        (Arc::from("ctrl"), owned_bool(press.ctrl)),
        (Arc::from("name"), owned_str(&press.name)),
        (Arc::from("shift"), owned_bool(press.shift)),
        (Arc::from("super"), owned_bool(press.logo)),
        (Arc::from("text"), owned_str(&press.text)),
    ])
}

/// How often a frame looks for `on_load` handlers, as one may show another picture that is ready.
const LOAD_ROUNDS: usize = 16;

impl<'s, 'a, B: SurfaceBackend> Shell<'s, 'a, B> {
    /// A shell of `program` on `runtime`, presented on `backend` from the thread of the program.
    pub fn new(runtime: &'s mut Runtime<'a>, program: &'a Program, backend: B) -> Self {
        Shell::on(runtime, program, Render::here(backend, &RenderSettings::default()))
    }

    /// A shell of `program` on `runtime`, shown by `render`. The runtime takes the surfaces of `shell.bar` from now on.
    pub fn on(runtime: &'s mut Runtime<'a>, program: &'a Program, render: Render<B>) -> Self {
        runtime.enable_surfaces();
        runtime.enable_token_requests();
        let tree = Tree::new(runtime, program);
        tree.read_pictures_by_need();
        Shell {
            tree,
            render,
            generation: 1,
            later: Vec::new(),
            secret_seen: Vec::new(),
            secret_last: Vec::new(),
            bars: Vec::new(),
            changes: Vec::new(),
            handled: 0,
            acknowledged: 0,
            untaken: Vec::new(),
            commits: 0,
            all_shown: false,
            outputs: BTreeMap::new(),
            facts: HashMap::new(),
            inspect_path: None,
            program: None,
            inspector: None,
            parked: Vec::new(),
            awaits_first_frame: false,
            texture_limit: None,
            pictures_changed: false,
            reporter: None,
            live_panics: false,
            reported_live: false,
            refused: 0,
            reload: Reload::new(),
            frame_due: Rc::new(Cell::new(false)),
            release_memory: None,
            render_error: None,
            revision: 1,
            revision_seen: None,
            engine: Engine::default(),
            rescue: None,
            rescued: None,
            ending: false,
        }
    }

    /// The first error of the renderer, if a frame could not be drawn: the surfaces then show no frame.
    pub fn render_error(&self) -> Option<&RenderError> {
        self.render_error.as_ref()
    }

    /// Sets the engine that `backend` reports for this generation (ADR 0110), filled by the command that runs the shell.
    pub fn set_engine(&mut self, engine: Engine) {
        self.engine = engine;
    }

    /// Makes the shell hot-reloadable (ADR 0034): its project directory is watched from the first surface on, and `check`
    /// runs when the edits have settled. With `json`, the diagnostics of a failed reload are printed as JSON.
    pub fn hot_reload(&mut self, project: PathBuf, json: bool, check: Check) {
        self.reload.watch = Some(project);
        self.reload.json = json;
        self.reload.check = Some(check);
    }

    /// Makes the lock program of this shell rescuable (ADR 0117, #309): when it fails, `make` gives the built-in fallback, which
    /// replaces the program in place (`take_reloaded`). Called only for a lock with a DIR, in its first generation.
    pub fn rescue_with(&mut self, make: impl FnOnce() -> Program + 'static) {
        self.rescue = Some(Box::new(make));
    }

    /// The reason of the rescue, once the lock program was replaced by the fallback (ADR 0117, #309).
    pub fn rescued(&self) -> Option<&str> {
        self.rescued.as_deref()
    }

    /// The program of a successful reload, if one ran. The driver runs it in the next generation (ADR 0034).
    pub fn take_reloaded(&mut self) -> Option<Program> {
        self.reload.reloaded.take()
    }

    /// Starts the shell as the next generation of a reloaded program: its generation and the states it keeps (ADR 0034).
    pub fn resume(&mut self, mut carry: Carry) {
        self.generation = carry.generation;
        self.reload.generation = carry.generation;
        self.reload.started = carry.started;
        self.reload.ms = carry.ms;
        self.reload.compiled = carry.compiled;
        self.tree.adopt(carry.states);
        self.tree.adopt_pictures(carry.pictures);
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

    /// The render side, and what the next generation of the program keeps: the generation, the states (ADR 0034), and the times
    /// of the reloads (ADR 0053, point 2).
    pub fn into_parts(mut self) -> (Render<B>, Carry) {
        let now = self.tree.runtime().frame_time_ms();
        let waits: Vec<CarriedWait> =
            std::mem::take(&mut self.parked).into_iter().map(|wait| wait.carry(now)).collect();
        let inspector = self.inspector.take().map(|inspector| inspector.into_carry(waits));
        let states = self.tree.carry_out();
        let carry = Carry {
            generation: self.reload.generation,
            states,
            started: self.reload.started,
            ms: self.reload.ms,
            compiled: self.reload.compiled,
            inspector,
            revision: self.revision,
            pictures: self.tree.carry_pictures(),
        };
        (self.render, carry)
    }

    /// The number of surfaces the backend refused to open (each was reported as E0016).
    pub fn refused(&self) -> usize {
        self.refused
    }

    /// Whether a check of `kachel lock` was granted (ADR 0117): the run then ends unlocked.
    pub fn lock_granted(&mut self) -> bool {
        self.tree.runtime().lock_granted()
    }

    /// The proof of a granted check of `kachel lock`, given once: the unlock takes it (ADR 0117).
    pub fn take_lock_granted(&mut self) -> Option<kachel_lock::Granted> {
        self.tree.runtime().take_lock_granted()
    }

    /// The absolute path of the program that runs, which `call.list` names (ADR 0111).
    pub fn set_program(&mut self, path: PathBuf) {
        self.program = Some(path);
    }

    /// Opens the inspector socket at `path` when the program opens its first surface (ADR 0031). The socket is removed when
    /// the shell is dropped. With `hold_clock`, a fake clock moves only with `clock.advance`.
    pub fn inspect_at(&mut self, path: PathBuf, hold_clock: bool) {
        self.inspect_path = Some((path, hold_clock));
    }

    /// Calls `report` for each panic of a handler, as it happens (ADR 0031).
    pub fn report_panics(&mut self, report: impl FnMut(&Panic) + 'static) {
        self.reporter = Some(Box::new(report));
    }

    /// The panics of the components and of the callbacks go to the reporter as they happen too (ADR 0023, point 6): a shell runs
    /// until it is ended from outside, so a report at the end of `run` is never seen. `run` does not return them then;
    /// `reported_live` says that there was one.
    pub fn report_as_they_happen(&mut self) {
        self.live_panics = true;
    }

    /// Whether a panic of a component or of a callback was reported as it happened.
    pub fn reported_live(&self) -> bool {
        self.reported_live
    }

    /// Reports the panics that the tree and the callbacks hold now, when they are reported as they happen.
    fn report_live(&mut self) {
        if !self.live_panics {
            return;
        }
        let callbacks = self.tree.runtime().take_panics();
        if self.tree.panics.is_empty() && callbacks.is_empty() {
            return;
        }
        self.reported_live = true;
        self.report_content_panics();
        for panic in &callbacks {
            self.report(panic);
        }
    }

    /// Installs the memory release (ADR 0058): `f` runs once when `run` has started `main`, before its loop, and once more
    /// after the first frame that is presented. Never more often. After a reload it runs after the first frame only.
    pub fn after_main_starts(&mut self, f: impl FnMut() + 'static) {
        self.release_memory = Some(Box::new(f));
    }

    /// Ends the time of the reload that runs (`reload.status`, `ms`): from its start to now.
    fn end_reload_time(&mut self) {
        if let Some(started) = self.reload.started.take() {
            self.reload.ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        }
    }

    /// Runs `main` and then the loop until nothing is pending (SPEC 7): the events are handled, the trees of the surfaces are
    /// settled, and the surfaces with changes are rendered, in each iteration (SPEC 10.4). Returns the panics of the callbacks
    /// and of the components that were not reported as they happened, in order. A panic of `main` ends the run, and so does the first frame the GPU cannot draw
    /// (`render_error`).
    pub fn run(&mut self, main: FnId) -> Result<Vec<Panic>, Panic> {
        self.render.attach(self.tree.runtime());
        if let Err(panic) = self.tree.runtime().start_main(main) {
            // A panic of `main` is printed at once; a lock program with a rescue gives way to the fallback instead (ADR 0117, #309).
            if self.rescue.is_none() {
                return Err(panic);
            }
            self.report(&panic);
            self.rescue("`main` panicked");
            return Ok(Vec::new());
        }
        // A reload gives the memory back after its first frame only: before it, the user waits (ADR 0097).
        if self.reload.started.is_none() {
            self.release_memory();
        }
        // The time of a reload ends with its first frame (`Presented`, #282, point 4); a shell without a bar has no frame, and
        // its time ends here, at the start of the generation.
        if self.bars.is_empty() {
            self.end_reload_time();
        }
        loop {
            self.handle_input();
            if self.ends() {
                break;
            }
            self.apply_surface_events();
            self.apply_file_events();
            self.tree.settle();
            self.frame();
            // A frame the GPU cannot draw ends the run with its error: the GPU is one per process, so no surface could
            // draw either, and a bar that stays open would show nothing (ADR 0063 amendment). A rescue or a grant that
            // ended the content ends it too (ADR 0117, #309).
            if self.render_error.is_some() || self.ends() {
                break;
            }
            // The first frames of a resumed generation are there: what waited for them is answered before the loop sleeps,
            // and the next iteration applies what the answers changed (#122).
            if self.awaits_first_frame && self.all_shown {
                self.awaits_first_frame = false;
                self.await_pictures();
                self.serve_inspector();
                if self.reload.reloaded.is_some() {
                    break;
                }
                continue;
            }
            if !self.tree.runtime().step() {
                // A lock program that ends without its lock screen gives way to the fallback (ADR 0117, #309).
                if self.render_error.is_none() && self.bars.is_empty() && !self.lock_granted() {
                    self.rescue("it ended without a lock screen");
                }
                break;
            }
            self.await_pictures();
            self.serve_inspector();
            // A reload that `reload` (the inspector) ran is the same as one of the watcher: the loop stops for the driver (#122).
            if self.reload.run_due() || self.reload.reloaded.is_some() {
                break;
            }
        }
        // The content of a replaced or ended program is not the run's any more: its panics were printed when they happened, so
        // a panic that its tree raises before the loop ends is dropped here, not printed a second time (ADR 0117, #309).
        if self.ends() {
            self.tree.panics.clear();
            self.tree.panic_components.clear();
        }
        self.report_live();
        let mut panics = self.tree.runtime().take_panics();
        panics.splice(0..0, std::mem::take(&mut self.tree.panics));
        Ok(panics)
    }

    /// On a fake clock the loop waits for the pictures that the worker reads (#177): each is waited for, settled and
    /// drawn before the next thing runs, so that the inspector sees the same pictures on every run. The colors of
    /// `kachel/material` are waited for as well (ADR 0092). A picture that the
    /// texture size changed is drawn too. A real clock does not wait.
    pub(crate) fn await_pictures(&mut self) {
        if !self.tree.runtime().is_fake() {
            return;
        }
        loop {
            if self.ends() {
                break;
            }
            let changed = std::mem::take(&mut self.pictures_changed);
            let colors = self.tree.runtime().colors_loading();
            if !changed && !colors && !self.tree.images_loading() {
                break;
            }
            self.tree.runtime().wait_colors();
            self.tree.wait_pictures();
            self.tree.settle();
            self.frame();
        }
    }

    /// The texture size of the device is given to the loader once (M7-12): the computed pictures larger than it fail.
    fn apply_texture_limit(&mut self, limit: u32) {
        if self.texture_limit.replace(limit).is_none() && self.tree.set_texture_limit(limit) {
            self.pictures_changed = true;
        }
    }

    /// The open surfaces, in the order they were opened, for a snapshot. Each frame is drawn now, from the last list
    /// of the surface, if it was not drawn yet (ADR 0063). A surface without a list is left out.
    pub fn surfaces(&mut self) -> Result<Vec<SurfaceView>, RenderError> {
        let shown = self.shown(true)?;
        // The secret texts of every shown tree hide in every scene of the snapshot (ADR 0119, point 6).
        let mut texts = Vec::new();
        for surface in &shown {
            crate::inspect::secret_texts_of(&surface.root, &mut texts);
        }
        Ok(shown
            .into_iter()
            .filter(|surface| surface.kind != SurfaceKind::Host)
            .filter_map(|mut surface| {
                let frame = surface.frame.take()?;
                let scene = crate::inspect::conceal_texts(self.scene_of(&surface), &texts);
                Some(SurfaceView {
                    name: surface.name.clone(),
                    output: surface.desc.output,
                    frames: surface.frames,
                    scene,
                    frame,
                })
            })
            .collect())
    }

    /// The scene of a shown surface, with its frames and its last layout.
    pub(crate) fn scene_of(&self, surface: &Shown) -> Json {
        let desc = &surface.desc;
        let facts = self.facts_of(surface.bar);
        let mut scene = scene(&surface.root, facts, desc.width as u32, desc.height as u32, desc.scale);
        crate::mark_reduced_motion(&mut scene, surface.reduced);
        if let Json::Object(map) = &mut scene {
            map.insert("frames".into(), json!(surface.frames));
            map.insert("layout".into(), json!(surface.pass.name()));
        }
        scene
    }

    /// The backend the surfaces were presented on, for a shell that has no render thread.
    pub fn backend(&self) -> &B {
        self.render.backend().expect("the backend is on this thread")
    }

    /// The facts of the nodes of `bar`: a commit merges them before the render side can show its nodes, so a shown surface has
    /// them.
    pub(crate) fn facts_of(&self, bar: BarId) -> &Facts {
        self.facts.get(&bar).expect("a surface with a frame has its facts")
    }

    /// Handles what the render thread has sent, or lets a render side on this thread take the input of its backend and handles
    /// what comes of it (ADR 0032). The trees are settled and drawn after it, as after an event.
    pub(crate) fn handle_input(&mut self) {
        if !self.render.take_input() {
            self.receive();
            return;
        }
        self.receive();
        if self.render.has_new_focus() {
            self.tree.settle();
            self.frame();
            self.render.move_focus();
            self.receive();
        }
        self.tree.settle();
        self.frame();
    }

    /// Takes the surfaces that the program opened and closed, in order (SPEC 10.6): a tree is built or removed for each, and
    /// the next commit names them.
    fn apply_surface_events(&mut self) {
        for event in self.tree.runtime().take_surface_events() {
            match event {
                SurfaceEvent::Open(SurfaceRequest { id: bar, output, anchor, width, height, scale, root }) => {
                    let scope = self.tree.add_surface(&root);
                    self.bars.push((bar, scope));
                    let (width, height, scale) = (width as f32, height as f32, scale as f32);
                    self.changes.push(BarChange::Open { bar, output, anchor, width, height, scale });
                }
                SurfaceEvent::Fit { id: bar, width, height, scale } => {
                    if self.bars.iter().any(|(open, _)| *open == bar) {
                        let (width, height, scale) = (width as f32, height as f32, scale as f32);
                        self.changes.push(BarChange::Fit { bar, width, height, scale });
                    }
                }
                SurfaceEvent::Move { id: bar, anchor } => {
                    if self.bars.iter().any(|(open, _)| *open == bar) {
                        self.changes.push(BarChange::Move { bar, anchor });
                    }
                }
                SurfaceEvent::Close(bar) => {
                    if self.remove_bar(bar) {
                        self.changes.push(BarChange::Close(bar));
                    }
                }
            }
        }
    }

    /// The scope of the tree of the open bar `bar`.
    #[cfg(test)]
    pub(crate) fn scope_of(&self, bar: BarId) -> usize {
        self.bars.iter().find(|(open, _)| *open == bar).expect("the bar is open").1
    }

    /// Drops the tree of `bar` and its facts. False when it is not open.
    fn remove_bar(&mut self, bar: BarId) -> bool {
        let Some(at) = self.bars.iter().position(|(open, _)| *open == bar) else {
            return false;
        };
        let (_, scope) = self.bars.remove(at);
        self.tree.remove_surface(scope);
        self.facts.remove(&bar);
        true
    }

    /// Opens the inspector and starts the watch of the project, when the first surface is open.
    fn first_surface_opened(&mut self) {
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
            let files = Rc::clone(&self.reload.files);
            let on_files: Rc<dyn Fn(Vec<FileEvent>)> = Rc::new(move |events| files.borrow_mut().extend(events));
            match self.tree.runtime().watch_files(&root, QUIET_MS, on_change, on_quiet, on_files) {
                Ok(()) => self.reload.watching = true,
                Err(e) => kachel_ir::logged_eprintln!(
                    "warning[W0010]: hot reload cannot watch the project root {}: {e}",
                    root.display()
                ),
            }
        }
    }

    /// Applies the file events of the project watch (M7-12). A fixed picture that changed is a reload, as a shader file
    /// is (#173). A computed picture whose file was written is read again, without a reload. Then the directories of
    /// the computed pictures are watched, the ones outside the project too. A font file of `fonts/` that changed, was
    /// made or was removed is a reload when the program uses `font` (M7-13).
    fn apply_file_events(&mut self) {
        if !self.reload.watching {
            return;
        }
        let events = std::mem::take(&mut *self.reload.files.borrow_mut());
        let root = self.tree.picture_root();
        let fonts_dir = lexical(&root.join("fonts"));
        for event in events {
            let path = lexical(&event.path);
            let font_file = self.tree.uses_fonts()
                && path.parent() == Some(fonts_dir.as_path())
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf"));
            if font_file || self.tree.fixed_picture_paths().iter().any(|fixed| lexical(&root.join(fixed)) == path) {
                self.reload.pending.set(true);
                let due = Rc::clone(&self.reload.due);
                self.tree.runtime().debounce("watch.quiet", QUIET_MS, Rc::new(move || due.set(true)));
                continue;
            }
            if !event.written() {
                continue;
            }
            let computed = self.tree.computed_picture_paths();
            if let Some(path_as_written) = computed.iter().find(|p| lexical(&self.tree.picture_file(p)) == path) {
                self.tree.reread_picture(path_as_written);
            }
        }
        let dirs: BTreeSet<PathBuf> = self
            .tree
            .computed_picture_paths()
            .iter()
            .filter_map(|p| self.tree.picture_file(p).parent().map(Path::to_path_buf))
            .collect();
        self.tree.runtime().watch_extra(&dirs);
    }

    /// Whether the run ends here: the program was replaced by the rescue, or the content ended after a grant (ADR 0117, #309).
    fn ends(&self) -> bool {
        self.rescued.is_some() || self.ending
    }

    /// Prints the panics of the content that the tree holds, each once, and takes them (ADR 0117, #309): they are not returned
    /// for the end of the run any more.
    fn report_content_panics(&mut self) {
        let panics = std::mem::take(&mut self.tree.panics);
        let components = std::mem::take(&mut self.tree.panic_components);
        // The tree can record one failure twice in a settle (the same component, the same panic at the same place): it is
        // printed once. Two failures that differ in any of these are two prints.
        let same = |at: usize| {
            at > 0
                && components[at] == components[at - 1]
                && panics[at].code == panics[at - 1].code
                && panics[at].message == panics[at - 1].message
                && panics[at].file == panics[at - 1].file
                && panics[at].span == panics[at - 1].span
        };
        for (at, panic) in panics.iter().enumerate() {
            if !same(at) {
                self.report(panic);
            }
        }
    }

    /// Called when the tree holds a component panic. After a grant the run ends (the panics are reported), else the rescue
    /// happens when the shell has one. True when nothing may be committed.
    fn content_failed(&mut self) -> bool {
        if self.lock_granted() {
            self.report_content_panics();
            self.ending = true;
            return true;
        }
        let component = self.tree.panic_components.first().cloned().unwrap_or_else(|| "Element".to_string());
        self.rescue(&format!("component {component} panicked"))
    }

    /// Replaces the lock program by its fallback, once (ADR 0117, #309): the content panics are printed, the maker's program
    /// is the next generation, and the loop ends. False without a maker, which is every run that is no lock with a DIR.
    fn rescue(&mut self, reason: &str) -> bool {
        let Some(make) = self.rescue.take() else {
            return false;
        };
        self.report_content_panics();
        self.rescued = Some(reason.to_string());
        // The fallback has no watchdog: the switch in place ends it (ADR 0117, #309).
        if let Some(pulse) = self.tree.runtime().pulse() {
            pulse.off();
        }
        self.render.apply(ToRender::Rescued);
        // The fallback is the next generation, as a reload makes one: the render side starts it afresh (ADR 0034).
        self.reload.generation += 1;
        self.reload.reloaded = Some(make());
        true
    }

    fn release_memory(&mut self) {
        if let Some(release) = self.release_memory.as_mut() {
            release();
        }
    }

    /// One turn of both sides: the program commits what changed, the render side draws what is due, and its messages are
    /// handled. The caller has settled the tree.
    pub(crate) fn frame(&mut self) {
        if self.texture_limit.is_none() {
            if let Some(limit) = self.render.texture_limit() {
                self.apply_texture_limit(limit);
            }
        }
        self.tell_loaded();
        self.commit();
        self.render.frame();
        self.receive();
    }

    /// Calls the `on_load` handlers whose pictures are ready or failed (ADR 0091), before the frame that shows the pictures: what
    /// a handler changes is in the same frame. A handler may show another picture that is there already, so it is looked again,
    /// but not without end.
    fn tell_loaded(&mut self) {
        for _ in 0..LOAD_ROUNDS {
            let due = self.tree.loads_due();
            if due.is_empty() {
                return;
            }
            for (birth, handler, outcome) in due {
                if self.tree.lives(birth) {
                    let outcome = load_argument(&handler, outcome);
                    // A panic is reported by the transaction; the run goes on.
                    drop(self.run_closure(&handler, vec![outcome]));
                }
            }
            self.tree.settle();
        }
    }

    /// Settles the tree and commits what changed, as the handlers of an event need it (`deliver`). The inspector calls it after
    /// a Tab that waits for the program, so that the render side gets the answer (#251).
    pub(crate) fn settle_and_commit(&mut self) {
        self.tree.settle();
        self.commit();
    }

    /// Tells the render side what changed since the last commit: the time and the outputs, the bars, and the trees with
    /// damage.
    fn commit(&mut self) {
        // Nothing reaches the render side once the program is replaced or ended, and no error node is ever sent: a component
        // that panicked gives the lock program up before its tree is shown (ADR 0117, #309).
        if self.ends() {
            return;
        }
        if !self.tree.panics.is_empty() && self.content_failed() {
            return;
        }
        self.report_live();
        let runtime = self.tree.runtime();
        if runtime.is_fake() {
            let now = runtime.frame_time_ms();
            self.render.apply(ToRender::Tick(now));
        }
        if let Some(outputs) = self.tree.runtime().output_sizes_unlike(&self.outputs) {
            self.outputs.clone_from(&outputs);
            self.render.apply(ToRender::Outputs(outputs));
        }
        if self.frame_due.replace(false) {
            self.render.apply(ToRender::FrameDue);
        }
        let mut trees = Vec::new();
        for scope in self.tree.take_damage() {
            let Some(&(bar, _)) = self.bars.iter().find(|(_, of)| *of == scope) else {
                continue;
            };
            let (handed, facts) = self.tree.surface_changes(scope);
            self.facts.entry(bar).or_default().merge(facts, self.commits + 1);
            trees.push((bar, handed));
        }
        let bars = std::mem::take(&mut self.changes);
        let untaken = std::mem::take(&mut self.untaken);
        let asks = self.tree.runtime().take_unsent_tokens();
        if self.commits == 0
            || !bars.is_empty()
            || !trees.is_empty()
            || !untaken.is_empty()
            || self.handled != self.acknowledged
        {
            self.commits += 1;
            self.acknowledged = self.handled;
            let (generation, number, handled) = (self.generation, self.commits, self.handled);
            self.render.apply(ToRender::Commit(Commit { generation, number, handled, bars, trees, untaken }));
        }
        // The requests for a token go on after the commit, whether or not the turn changed a tree (ADR 0103, point 5
        // and its Details).
        for number in asks {
            self.render.apply(ToRender::Token { number });
        }
    }

    /// Handles the messages of the render side, in order.
    pub(crate) fn receive(&mut self) {
        let mut messages = std::mem::take(&mut self.later);
        messages.extend(self.render.take(self.generation));
        join_moves(&mut messages);
        for message in messages {
            self.handle(message);
        }
    }

    fn handle(&mut self, message: ToProgram) {
        match message {
            // A panic of a handler is reported by its transaction; the run goes on.
            ToProgram::Event(event) => drop(self.deliver(event)),
            ToProgram::Outputs(outputs) => {
                let any = !outputs.is_empty();
                self.tree.runtime().set_outputs(outputs);
                if let (true, Some(pulse)) = (any, self.tree.runtime().pulse()) {
                    pulse.output();
                }
            }
            ToProgram::TextureLimit(limit) => self.apply_texture_limit(limit),
            ToProgram::Pictures(wants) => self.tree.need_pictures(&wants),
            ToProgram::Opened => self.first_surface_opened(),
            ToProgram::Refused(bar) => {
                self.refused += 1;
                self.remove_bar(bar);
                self.tree.runtime().refuse_surface(bar);
            }
            ToProgram::Left { bar, nodes, commit } => {
                if let Some(facts) = self.facts.get_mut(&bar) {
                    facts.remove(&nodes, commit);
                }
            }
            ToProgram::AllShown => self.all_shown = true,
            ToProgram::Presented => {
                if let Some(pulse) = self.tree.runtime().pulse() {
                    pulse.shown();
                }
                self.release_memory();
                self.end_reload_time();
            }
            ToProgram::Failed(error) => self.render_error = Some(error),
            ToProgram::Rescue => {
                if !self.lock_granted() {
                    self.rescue("Ctrl+Alt+Escape was pressed");
                }
            }
            ToProgram::NextFrame => {
                let due = Rc::clone(&self.frame_due);
                self.tree.runtime().request_frame(FRAME_MS, Rc::new(move || due.set(true)));
            }
            ToProgram::Answer(_) => unreachable!("an answer is taken by the question that asked for it"),
            ToProgram::Token { number, token } => self.tree.runtime().token_answered(number, token),
        }
    }

    /// Asks the render side. What the user or the display did before the answer waits until the reply is written, so that it
    /// changes nothing in between; an input of the inspector comes after it, as the events are handled in order.
    pub(crate) fn ask(&mut self, question: Question) -> Answer {
        let (before, answer) = self.render.ask(self.generation, question);
        for message in before {
            match message {
                ToProgram::Event(_) | ToProgram::Outputs(_) => self.later.push(message),
                other => self.handle(other),
            }
        }
        if matches!(answer, Answer::Input(_)) {
            for message in std::mem::take(&mut self.later) {
                self.handle(message);
            }
        }
        answer
    }

    /// Asks a question that is answered with `Answer::Yes`.
    pub(crate) fn is(&mut self, question: Question) -> bool {
        matches!(self.ask(question), Answer::Yes(true))
    }

    /// The surfaces that have shown a frame, with their pictures when `frames` is set.
    pub(crate) fn shown(&mut self, frames: bool) -> Result<Vec<Shown>, RenderError> {
        match self.ask(Question::Surfaces { frames }) {
            Answer::Surfaces(surfaces) => surfaces,
            _ => unreachable!("the question asks for the surfaces"),
        }
    }

    /// Runs the handlers of `event`, each as a transaction (`run_closure`). The handler is the one that the node has now. The
    /// first panic ends the event and is returned.
    pub(crate) fn deliver(&mut self, event: Event) -> Result<Delivered, Panic> {
        // The handlers of an event see everything that happened before it, and a node that is gone by now gets no event.
        self.settle_and_commit();
        // An input handler (a click, a key, a drag, an edit or a submit) may ask for an activation token (ADR 0103,
        // point 2). The flag is cleared on every way out, a panic included. A wheel is no input: its handler gets no
        // activation token, since no press of it is the last one (ADR 0109).
        let input = matches!(
            event.action,
            Action::Click(_)
                | Action::OtherButton { .. }
                | Action::Key { .. }
                | Action::Drag { .. }
                | Action::Edit { .. }
                | Action::Submit { .. }
        );
        self.tree.runtime().set_input(input);
        let result = self.deliver_action(event);
        self.tree.runtime().set_input(false);
        result
    }

    /// The handlers of one event, as `deliver` runs them.
    fn deliver_action(&mut self, event: Event) -> Result<Delivered, Panic> {
        let Event { number, bar, action } = event;
        self.handled = number;
        let mut delivered = Delivered::default();
        match action {
            Action::Click(node) => drop(self.run_prop(bar, &node, "on_click", |_| Vec::new())?),
            Action::OtherButton { node, button } => {
                let prop = match button {
                    Button::Left => "on_click",
                    Button::Right => "on_right_click",
                    Button::Middle => "on_middle_click",
                };
                drop(self.run_prop(bar, &node, prop, |_| Vec::new())?);
            }
            Action::Wheel { node, way } => drop(self.run_prop(bar, &node, "on_wheel", |_| vec![wheel_argument(way)])?),
            Action::Hover { node, entered } => {
                self.run_prop(bar, &node, "on_hover", |_| vec![owned_bool(entered)])?;
            }
            Action::Drag { node, phase, way, at } => {
                self.run_prop(bar, &node, "on_drag", |handler| vec![drag_argument(handler, phase.variant(), way, at)])?;
            }
            Action::Dismiss(node) => drop(self.run_prop(bar, &node, "on_dismiss", |_| Vec::new())?),
            Action::Close(node) => drop(self.run_prop(bar, &node, "on_close", |_| Vec::new())?),
            Action::Edit { node, text } => {
                self.run_prop(bar, &node, "on_change", |_| vec![owned_str(&text)])?;
            }
            Action::Submit { node, text } => {
                self.run_prop(bar, &node, "on_submit", |_| vec![owned_str(&text)])?;
            }
            Action::Key { press, nodes, dismiss, click, waits } => {
                for node in nodes {
                    let taken = self.run_prop(bar, &node, "on_key", |_| vec![key_record(&press)])?;
                    if taken.is_some_and(|taken| taken.words()[0] != 0) {
                        delivered.taken_by = Some(node.path);
                        return Ok(delivered);
                    }
                }
                // Nobody took the key: a key that waits is untaken (the render side does its default: a Tab moves the
                // focus, an arrow scrolls), an Enter or a Space clicks.
                if waits {
                    self.untaken.push(number);
                }
                if let Some(node) = click {
                    if self.run_prop(bar, &node, "on_click", |_| Vec::new())?.is_some() {
                        delivered.clicked = Some(node.path);
                    }
                }
                if let Some(node) = dismiss {
                    delivered.escaped = self.run_prop(bar, &node, "on_dismiss", |_| Vec::new())?.is_some();
                }
            }
        }
        Ok(delivered)
    }

    /// Runs the handler prop `label` of `node`, if the node is still there and has one now, and returns its result. An event
    /// for a node that is gone is dropped, also when another node has its identity by now (ADR 0078).
    fn run_prop(
        &mut self,
        bar: BarId,
        node: &NodeRef,
        label: &str,
        args: impl FnOnce(&Owned) -> Vec<Owned>,
    ) -> Result<Option<Owned>, Panic> {
        if !self.tree.lives(node.birth) {
            return Ok(None);
        }
        match self.facts.get(&bar).and_then(|facts| facts.handler(&node.ident, label)) {
            Some(value) => {
                let args = args(&value);
                self.run_closure(&value, args).map(Some)
            }
            None => Ok(None),
        }
    }

    /// Runs a closure with `args` as a transaction (ADR 0009, ADR 0031) and returns its result: if it panics, its writes to
    /// state are undone, and the panic is reported and returned. Actions it has already made are not undone.
    fn run_closure(&mut self, value: &Owned, args: Vec<Owned>) -> Result<Owned, Panic> {
        // Where the handler is written, for the stack of a panic: found through the session's evaluator (a JIT closure is not
        // a function index of the program, ADR 0049).
        let session = self.tree.runtime().session();
        let span = session.body_span(value).expect("a handler is a closure or a function");
        session.begin_writes();
        let result = match session.call_closure(ROOT_OWNER, value, args, span) {
            Ok(result) => {
                session.commit_writes();
                Ok(result)
            }
            Err(panic) => {
                session.rollback_writes();
                self.report(&panic);
                Err(panic)
            }
        };
        // A handler may change state that the tree does not show, and the facts of the tree (what the inspector reads) are
        // refreshed by a commit of the tree only. Every bar gets one (#143).
        for (_, scope) in &self.bars {
            self.tree.damage(*scope);
        }
        result
    }

    /// Gives a panic to the reporter.
    pub(crate) fn report(&mut self, panic: &Panic) {
        if let Some(report) = self.reporter.as_mut() {
            report(panic);
        }
    }
}

/// The path without its `.` components, so that a path of the watch and a path of the program compare equal.
fn lexical(path: &Path) -> PathBuf {
    path.components().filter(|c| !matches!(c, Component::CurDir)).collect()
}
