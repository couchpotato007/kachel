use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use kachel_ir::{lower, parse_fake_niri, Clock, Fake, FakeNiri, Runtime};
use kachel_sema::{analyze, Arg};
use serde_json::json;

use super::*;
use crate::layout::{layout, Laid, Offsets};
use crate::render_tree::TextureUse;
use crate::render_tree::{mark, Pointer};
use crate::{paint, Bounds, Kind, LayoutPass};
use crate::{Headless, PointerAction, Shell};
use kachel_render::Command;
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
    let clock = Clock::Fake(Fake::new(0, 1_000, None));
    let fake = Some(FakeNiri { file: niri, log: None, recorded: Vec::new() });
    let mut runtime = Runtime::with_niri(&program, &mut out, clock, fake).expect("a runtime");
    let mut shell = Shell::new(&mut runtime, &program, backend);
    assert_eq!(shell.render.measure.misses(), 0, "a new shell starts with an empty measurement cache");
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
    let clock = Clock::Fake(Fake::new(0, 1_000, None));
    let fake = Some(FakeNiri { file: niri, log: None, recorded: Vec::new() });
    let mut runtime = Runtime::with_niri(&program, &mut out, clock, fake).expect("a runtime");
    let mut shell = Shell::new(&mut runtime, &program, Headless::default());
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let counter = std::rc::Rc::clone(&calls);
    shell.after_main_starts(move || counter.set(counter.get() + 1));
    let panics = shell.run(main).expect("main runs");
    assert!(panics.is_empty(), "no panic: {panics:?}");
    assert!(shell.render.open[0].frames >= 1, "the bar is presented at least once");
    assert_eq!(calls.get(), 2, "the release runs after main and after the first frame, and not again");
    let _ = fs::remove_dir_all(&dir);
}

/// The centre of the button `index` (0 or 1) of the last frame: the bar's root is its `Row`, whose children are the buttons.
fn button_centre(shell: &Shell<'_, '_, Headless>, index: usize) -> (f32, f32) {
    let root = shell.render.open[0].view.root().expect("a frame");
    let b = root.children[0].children[index].bounds;
    (b.x + b.w / 2.0, b.y + b.h / 2.0)
}

/// A pointer event of the backend, handled by both sides.
fn pointer_event<B: SurfaceBackend>(
    shell: &mut Shell<'_, '_, B>,
    id: SurfaceId,
    action: PointerAction,
    x: f32,
    y: f32,
) {
    shell.render.pointer_event(id, action, crate::backend::Button::Left, x, y);
    shell.receive();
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
    let open = &shell.render.open[0];
    let last = open.view.root().expect("a frame");
    let (mut full, _) = shell.tree.surface_snapshot(shell.scope_of(open.bar));
    mark(&mut full, "0", open.view.pointer(), open.view.focus().map(|focus| &**focus), open.view.focus_shown());
    let (width, height) = (open.desc.width, open.desc.height);
    let (pass, _) = layout(
        &mut full,
        (width, height, open.desc.scale),
        &mut font_system(),
        &mut Measure::default(),
        &Laid::default(),
        &Offsets::new(),
        None,
    );
    assert_eq!(pass, LayoutPass::Full);
    assert_eq!(bounds_of(last), bounds_of(&full), "the reused bounds are the bounds of a full layout");
}

fn pointer_to(shell: &mut Shell<'_, '_, Headless>, x: f32, y: f32) {
    let id = shell.render.open[0].id;
    pointer_event(shell, id, PointerAction::Move, x, y);
    shell.frame();
}

#[test]
fn a_hover_that_changes_only_the_colour_reuses_the_layout() {
    with_bar(|shell| {
        assert_eq!(shell.render.open[0].view.pass(), LayoutPass::Full, "the first frame runs taffy");
        let (x, y) = button_centre(shell, 0);
        let frames = shell.render.open[0].frames;
        pointer_to(shell, x, y);
        assert_eq!(shell.render.open[0].frames, frames + 1, "the hover is drawn");
        assert_eq!(shell.render.open[0].view.pass(), LayoutPass::Reused);
        assert_same_as_full_layout(shell);
    });
}

#[test]
fn a_hover_that_changes_the_padding_relayouts_and_the_cache_answers_its_texts() {
    with_bar(|shell| {
        let (x, y) = button_centre(shell, 1);
        let hits = shell.render.measure.hits();
        pointer_to(shell, x, y);
        assert_eq!(shell.render.open[0].view.pass(), LayoutPass::Full);
        assert!(shell.render.measure.hits() > hits, "the full layout measures the texts from the cache");
        assert_same_as_full_layout(shell);
    });
}

#[test]
fn leaving_the_padding_button_relayouts_back_to_the_base() {
    with_bar(|shell| {
        let (x, y) = button_centre(shell, 1);
        pointer_to(shell, x, y);
        let id = shell.render.open[0].id;
        pointer_event(shell, id, PointerAction::Leave, 0.0, 0.0);
        shell.frame();
        assert_eq!(shell.render.open[0].view.pass(), LayoutPass::Full);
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
        let b = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
        let before = shell.render.open[0].frames;
        pointer_to(shell, x, y);
        assert!(shell.render.open[0].view.is_running(), "the hover starts the transition");
        let mut at_256 = 0;
        for elapsed in (16..=10_000).step_by(16) {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
            if elapsed == 256 {
                at_256 = shell.render.open[0].frames;
            }
        }
        assert!(at_256 >= before + 8, "frames while the transition runs: {before} -> {at_256}");
        assert_eq!(shell.render.open[0].frames, at_256, "no frame after the transition has settled");
        assert!(!shell.render.open[0].view.is_running());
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
    let clock = Clock::Fake(Fake::new(0, 1_000, None));
    let fake = Some(FakeNiri { file: niri, log: None, recorded: Vec::new() });
    let mut runtime = Runtime::with_niri(&program, &mut out, clock, fake).expect("a runtime");
    let mut shell = Shell::new(&mut runtime, &program, Headless::default());
    shell.render.set_reduced_motion(true);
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
    let root = shell.render.open[0].view.root().expect("a frame");
    let b = first_button(root).expect("a button");
    let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    let id = shell.render.open[0].id;
    for action in [PointerAction::Move, PointerAction::Down, PointerAction::Up] {
        pointer_event(shell, id, action, x, y);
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
    let root = shell.render.open[0].view.root().expect("a frame");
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
        assert_eq!((opacity, exiting, translate), (0.0, false, [0.0, 0.0]), "the first frame of the fade, no movement");
        let mut last = 0.0;
        for _ in 0..9 {
            advance_and_draw(shell, 16);
            let (opacity, _, translate) = item_opacity(shell).expect("the item in its fade");
            assert_eq!(translate, [0.0, 0.0], "the item does not move");
            assert!(opacity > last && opacity < 1.0, "the fade goes up, mid-way: {last} -> {opacity}");
            last = opacity;
        }
        advance_and_draw(shell, 6);
        let item = toggled_item(shell.render.open[0].view.root().expect("a frame")).expect("the item at 150 ms");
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
        let b = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
        let id = shell.render.open[0].id;
        pointer_event(shell, id, PointerAction::Move, x, y);
        shell.frame();
        assert!(shell.render.open[0].view.is_running(), "the hover starts the transition");
        let start = shell.render.open[0].frames;
        // Three frames' time (48 ms of the 200 ms transition) without a callback.
        for _ in 0..3 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert_eq!(shell.render.open[0].frames, start, "no frame without a callback");
        let mut callbacks = 0;
        while shell.render.open[0].view.is_running() {
            assert!(callbacks < 1_000, "the transition settles");
            shell.tree.runtime().advance(16).expect("a fake clock");
            queued.borrow_mut().push(BackendEvent::Frame(id));
            shell.handle_input();
            callbacks += 1;
        }
        let settled = shell.render.open[0].frames;
        assert!(settled >= start + 8, "a frame per callback while it runs: {start} -> {settled}");
        queued.borrow_mut().push(BackendEvent::Frame(id));
        shell.handle_input();
        assert_eq!(shell.render.open[0].frames, settled, "a callback after the transition settled draws nothing");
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
        let id = shell.render.open[0].id;
        queued.borrow_mut().push(BackendEvent::Key {
            surface: id,
            name: "Down".to_string(),
            text: String::new(),
            ctrl: false,
            alt: false,
            shift: false,
            super_: false,
            repeat: false,
        });
        shell.handle_input();
        let root = shell.render.open[0].view.root().expect("a frame");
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
        let bar = shell.render.open[0].id;
        queued.borrow_mut().push(BackendEvent::Key {
            surface: bar,
            name: "Escape".to_string(),
            text: String::new(),
            ctrl: false,
            alt: false,
            shift: false,
            super_: false,
            repeat: false,
        });
        shell.handle_input();
        let root = shell.render.open[0].view.root().expect("a frame");
        assert_eq!(texts(root), vec!["1".to_string()], "the Escape reached the popup and dismissed it");
        assert_eq!(shell.render.open.len(), 1, "the popup is closed");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A repeat of Escape neither dismisses the open popup nor reaches its `on_dismiss` (#251): the repeat is dropped, and
/// the first Escape that is not a repeat dismisses it.
#[test]
fn a_repeat_of_escape_does_not_dismiss_a_popup() {
    let dir = std::env::temp_dir().join(format!("kachel-escape-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, POPUP_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = Rc::new(Cell::new(0));
    let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let bar = shell.render.open[0].id;
        let escape = |repeat| BackendEvent::Key {
            surface: bar,
            name: "Escape".to_string(),
            text: String::new(),
            ctrl: false,
            alt: false,
            shift: false,
            super_: false,
            repeat,
        };
        queued.borrow_mut().push(escape(true));
        shell.handle_input();
        let root = shell.render.open[0].view.root().expect("a frame");
        assert_eq!(texts(root), vec!["0".to_string()], "a repeat of Escape runs no on_dismiss");
        assert_eq!(shell.render.open.len(), 2, "the popup stays open");
        queued.borrow_mut().push(escape(false));
        shell.handle_input();
        let root = shell.render.open[0].view.root().expect("a frame");
        assert_eq!(texts(root), vec!["1".to_string()], "the Escape that is not a repeat dismisses the popup");
        assert_eq!(shell.render.open.len(), 1, "the popup is closed");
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
        assert_eq!(shell.render.open.len(), 2, "the bar and its popup are open");
        let popup = shell.render.open[1].id;
        let opens = opened.get();
        queued.borrow_mut().push(BackendEvent::PopupPlaced { surface: popup, x: 5.0, y: -44.0 });
        shell.handle_input();
        assert_eq!(opened.get(), opens, "the popup is not opened again");
        assert_eq!(shell.render.open.len(), 2, "the popup stays open");
        assert_eq!(
            shell.render.open[1].kind.position(),
            Some((5.0, -44.0)),
            "the reported position is the compositor's"
        );
        assert_eq!(shell.render.open[1].origin, (5.0, -44.0), "the origin is the bar's origin plus the position");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A bar with a popup, and a popup in that popup (#119): the compositor places both, the inner one in the coordinates
/// of the outer one.
const NESTED_POPUP_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state open = true
  Box {
    if open then
      Popup { placement = Below, offset = 4px, width = 120px, height = 80px,
        Popup { placement = Below, width = 80px, height = 40px, Text { text = "inner" } },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// The origin of a popup in a popup is the origin of the popup it is in plus the position the compositor gave it
/// (#119): with the outer popup at (30, 20), the inner one at (5, -44) has the origin (35, -24).
#[test]
fn a_popup_in_a_popup_has_its_origin_in_the_origin_of_its_parent() {
    let dir = std::env::temp_dir().join(format!("kachel-nested-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, NESTED_POPUP_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = Rc::new(Cell::new(0));
    let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        assert_eq!(shell.render.open.len(), 3, "the bar, the popup and the popup in it are open");
        let outer = shell.render.open[1].id;
        let inner = shell.render.open[2].id;
        queued.borrow_mut().push(BackendEvent::PopupPlaced { surface: outer, x: 30.0, y: 20.0 });
        shell.handle_input();
        queued.borrow_mut().push(BackendEvent::PopupPlaced { surface: inner, x: 5.0, y: -44.0 });
        shell.handle_input();
        let origin_of = |id| shell.render.open.iter().find(|open| open.id == id).map(|open| open.origin);
        assert_eq!(origin_of(outer), Some((30.0, 20.0)), "the outer popup is at the place the compositor gave it");
        assert_eq!(origin_of(inner), Some((35.0, -24.0)), "the inner origin is the outer origin plus its position");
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
        let popup = shell.render.open[1].id;
        queued.borrow_mut().push(BackendEvent::PopupDone(popup));
        shell.handle_input();
        let root = shell.render.open[0].view.root().expect("a frame");
        assert_eq!(texts(root), vec!["1".to_string()], "on_dismiss ran once");
        assert_eq!(shell.render.open.len(), 1, "the popup is closed: its node is gone");
        queued.borrow_mut().push(BackendEvent::PopupDone(popup));
        shell.handle_input();
        let root = shell.render.open[0].view.root().expect("a frame");
        assert_eq!(texts(root), vec!["1".to_string()], "a closed popup runs nothing");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A popup that the compositor dismissed and whose node is still there after the program handled that is closed and
/// opened again (#119, ADR 0072 point 9): its `on_dismiss` keeps it, so it is opened a second time.
#[test]
fn a_popup_the_compositor_dismissed_and_the_program_kept_is_opened_again() {
    const KEEPING: &str = r#"import "kachel/shell"

component Bar({output})
  state dismissed = 0
  Box {
    Text { text = "{dismissed}" },
    Popup { placement = Below, offset = 4px,
      on_dismiss = fn() dismissed = dismissed + 1 end,
      width = 80px, height = 40px },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;
    let dir = std::env::temp_dir().join(format!("kachel-reopen-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, KEEPING).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = Rc::new(Cell::new(0));
    let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let popup = shell.render.open[1].id;
        let opens = opened.get();
        queued.borrow_mut().push(BackendEvent::PopupDone(popup));
        shell.handle_input();
        turn(shell);
        let root = shell.render.open[0].view.root().expect("a frame");
        assert_eq!(texts(root), vec!["1".to_string()], "on_dismiss ran once");
        assert_eq!(opened.get(), opens + 1, "the popup that the program kept is opened again");
        assert_eq!(shell.render.open.len(), 2, "the popup is open again");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A popup that the compositor dismissed while it leaves (its node has an `exiting` style) is not opened again: the
/// ghost finishes its exit, and no second grab is asked for (#182, `reopens` looks at `request.exit`).
#[test]
fn a_dismissed_popup_that_is_leaving_is_not_opened_again() {
    const LEAVING: &str = r#"import "kachel/shell"

component Bar({output})
  state open = true
  Box {
    if open then
      Popup { placement = Below, offset = 4px,
        on_dismiss = fn() open = false end,
        exiting = { translate_y = 8px },
        width = 80px, height = 40px },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;
    let dir = std::env::temp_dir().join(format!("kachel-leaving-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, LEAVING).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = Rc::new(Cell::new(0));
    let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let popup = shell.render.open[1].id;
        let opens = opened.get();
        queued.borrow_mut().push(BackendEvent::PopupDone(popup));
        for _ in 0..3 {
            shell.handle_input();
        }
        assert_eq!(opened.get(), opens, "the leaving popup is not opened again, so it asks for no grab");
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
    let root = shell.render.open[0].view.root().expect("a frame");
    let texts = texts(root);
    (texts[0].clone(), texts[2].clone())
}

/// A focus that leaves a panel with an `on_dismiss` dismisses it once (#125). A focus that moves to the panel's own popup
/// dismisses nothing, and a focus that stays on no surface does nothing.
#[test]
fn a_focus_that_leaves_a_panel_dismisses_it_once() {
    with_panel_program("focus-leaves", |shell, queued| {
        let panel = shell.render.open[1].id;
        let popup = shell.render.open[2].id;
        queued.borrow_mut().push(BackendEvent::Focus(Some(panel)));
        shell.handle_input();
        assert_eq!(counts(shell).0, "0", "a focus that arrives dismisses nothing");
        queued.borrow_mut().push(BackendEvent::Focus(Some(popup)));
        shell.handle_input();
        assert_eq!(counts(shell).0, "0", "the panel's own popup keeps the panel");
        queued.borrow_mut().push(BackendEvent::Focus(None));
        shell.handle_input();
        assert_eq!(counts(shell).0, "1", "the focus left the panel: it is dismissed");
        assert_eq!(shell.render.open.len(), 1, "the panel is closed");
        queued.borrow_mut().push(BackendEvent::Focus(None));
        shell.handle_input();
        assert_eq!(counts(shell).0, "1", "no focus again dismisses nothing");
    });
}

/// A batch of a focus loss, a press on the clock button and its release dismisses the panel once, and the press is
/// consumed: the button's `on_click` does not run (#125). The focus is looked at after the press.
#[test]
fn a_press_outside_in_the_batch_of_a_focus_loss_dismisses_once() {
    with_panel_program("batch", |shell, queued| {
        let bar = shell.render.open[0].id;
        let panel = shell.render.open[1].id;
        queued.borrow_mut().push(BackendEvent::Focus(Some(panel)));
        shell.handle_input();
        queued.borrow_mut().extend([
            BackendEvent::Focus(None),
            BackendEvent::Pointer {
                button: crate::backend::Button::Left,
                surface: bar,
                action: PointerAction::Down,
                x: 2.0,
                y: 2.0,
            },
            BackendEvent::Pointer {
                button: crate::backend::Button::Left,
                surface: bar,
                action: PointerAction::Up,
                x: 2.0,
                y: 2.0,
            },
        ]);
        shell.handle_input();
        assert_eq!(counts(shell), ("1".to_string(), "0".to_string()), "dismissed once, and the press did not click");
        assert_eq!(shell.render.open.len(), 1, "the panel is closed");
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
    /// It takes no frame, as a surface whose last frame was not answered yet (#169).
    busy: bool,
    /// How often the shell asked to free the layer textures (M7-05).
    freed: usize,
    queued: Rc<std::cell::RefCell<Vec<BackendEvent>>>,
}

impl SurfaceBackend for Movable {
    fn free_layers(&mut self) {
        self.freed += 1;
    }

    fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        self.inner.open(desc)
    }

    fn close(&mut self, id: SurfaceId) {
        self.inner.close(id);
    }

    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
        self.inner.ready(id).filter(|_| !self.busy)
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
    let backend = Movable { inner: Headless::default(), busy: false, freed: 0, queued: Rc::clone(&queued) };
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
        BackendEvent::Pointer { button: crate::backend::Button::Left, surface, action: PointerAction::Down, x, y },
        BackendEvent::Pointer { button: crate::backend::Button::Left, surface, action: PointerAction::Up, x, y },
    ]);
    shell.handle_input();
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
/// No literal is duplicated, so `check` is silent (as in `inspect/find`).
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
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        for cycle in 1..=3 {
            click_centre(shell, &queued, bar, at);
            assert_eq!(shell.render.open.len(), 2, "cycle {cycle}: the panel is open");
            assert!(!shell.render.skipped_popups.is_empty(), "cycle {cycle}: the refused popup is recorded while open");
            let panel = format!("panel-{cycle}");
            assert!(
                shell.render.warned_ids.iter().any(|(surface, _)| *surface == panel),
                "cycle {cycle}: the duplicate id of the panel is recorded while it is open: {:?}",
                shell.render.warned_ids
            );
            click_centre(shell, &queued, bar, at);
            assert_eq!(shell.render.open.len(), 1, "cycle {cycle}: the panel is closed");
        }
        assert!(shell.render.skipped_popups.is_empty(), "no refused popup is left: {:?}", shell.render.skipped_popups);
        // The bar stays open and its own tree holds the panel's content, so its W0015 entry stays (once per surface).
        assert!(
            shell.render.warned_ids.iter().all(|(surface, _)| !surface.starts_with("panel-")),
            "no duplicate id of a closed panel is left: {:?}",
            shell.render.warned_ids
        );
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A panel that slides in beside a still bar: every frame of the slide presents the panel, and the bar at most once
/// (#128). The bar's draw list does not change while the panel slides.
#[test]
fn a_panel_sliding_beside_a_still_bar_presents_the_bar_once_and_the_panel_every_frame() {
    with_movable("slide-beside", SLIDE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        assert_eq!(shell.render.open.len(), 2, "the panel opened");
        let panel = shell.render.open[1].id;
        let bar_start = presented(shell, bar);
        let mut steps = 0;
        while shell.render.open[1].view.is_running() {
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
        let b = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
        let id = shell.render.open[0].id;
        pointer_event(shell, id, PointerAction::Move, x, y);
        shell.frame();
        assert!(shell.render.open[0].view.is_running(), "the hover starts the transition");
        let mut elapsed = 0;
        let mut during_delay = 0;
        let mut steps = 0;
        while shell.render.open[0].view.is_running() {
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
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        let panel = shell.render.open[1].id;
        let before = presented(shell, panel);
        click_centre(shell, queued, bar, at);
        assert_eq!(shell.render.open[1].id, panel, "the panel is moved in place, not opened again");
        assert!(
            matches!(shell.render.open[1].kind.position(), Some((x, _)) if x > 0.0),
            "the panel moved to the right"
        );
        assert_eq!(presented(shell, panel), before + 1, "the moved panel is presented once");
    });
}

/// A state change that paints the same draw list presents nothing (#128): the frame is drawn, and not presented.
#[test]
fn a_state_change_that_paints_the_same_presents_nothing() {
    with_movable("same-paint", MOVE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let at = buttons(shell.render.open[0].view.root().expect("a frame"))[1];
        let before = (presented(shell, bar), shell.render.open[0].frames);
        click_centre(shell, queued, bar, at);
        assert_eq!(
            (presented(shell, bar), shell.render.open[0].frames),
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
        let bar = shell.render.open[0].id;
        assert_eq!(shell.render.open.len(), 3, "the bar, the panel and its popup are open");
        let at = buttons(shell.render.open[0].view.root().expect("a frame"))[0];
        click_centre(shell, queued, bar, at);
        assert!(shell.render.open.len() >= 2, "the panel is still open while it leaves");
        let panel =
            shell.render.open.iter().find(|open| matches!(open.kind, SurfaceKind::Panel { .. })).expect("the panel");
        assert!(
            texts(panel.view.root().expect("a frame")).contains(&"content".to_string()),
            "the panel shows its content"
        );
        let mut steps = 0;
        while shell.render.open.len() > 1 {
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
    let open = &shell.render.open[0];
    let (width, height, scale) = (open.desc.width, open.desc.height, open.desc.scale);
    let start = Instant::now();
    let (mut node, _) = shell.tree.surface_snapshot(shell.scope_of(open.bar));
    mark(&mut node, "0", pointer, None, false);
    let (pass, _) = layout(&mut node, (width, height, scale), fs, measure, laid, &Offsets::new(), None);
    let mut painter = Painter::new(fs, width as u32, height as u32, scale, BACKGROUND).expect("a non-empty surface");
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
    while shell.render.open.iter().any(|open| open.view.motion().is_animating()) {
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
        let frames = shell.render.open[0].frames;
        let (x, y) = button_centre(shell, 0);
        pointer_to(shell, x, y);
        assert_eq!(shell.tree.walks.get(), walks, "the hover runs no program code");
        assert_eq!(shell.render.open[0].frames, frames + 1, "the hover is drawn");
        let button = &shell.render.open[0].view.root().expect("a frame").children[0].children[0];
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
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        assert_eq!(shell.render.open.len(), 2, "the panel opened");
        let panel = shell.render.open[1].id;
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
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        for _ in 0..6 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert!(shell.render.open[1].view.is_running(), "the slide is still going");
        let before = translate_y(&shell.render.open[1]);
        click_centre(shell, queued, bar, at);
        let after = translate_y(&shell.render.open[1]);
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
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        assert_eq!(shell.render.open.len(), 2, "the panel opened");
        run_motion(shell);
        let (bar_frames, bar_list) = (shell.render.open[0].frames, shell.render.open[0].view.list().cloned());
        let (panel, panel_frames) = (shell.render.open[1].id, shell.render.open[1].frames);
        let text = shell.render.open[1].view.root().expect("a frame").children[0].bounds;
        let (x, y) = (text.x + text.w / 2.0, text.y + text.h / 2.0);
        pointer_event(shell, panel, PointerAction::Move, x, y);
        shell.frame();
        assert_eq!(shell.render.open[0].frames, bar_frames, "the bar is not drawn again");
        assert_eq!(shell.render.open[0].view.list().cloned(), bar_list, "the bar's list is the same");
        assert!(shell.render.open[1].frames > panel_frames, "the panel is drawn");
        assert!(
            shell.render.open[1].view.root().expect("a frame").children[0].hovered,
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
        let idle = shell.render.open[0].view.root().expect("a frame").clone();
        let button = first_button(&idle).expect("a button");
        let (x, y) = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        let id = shell.render.open[0].id;
        pointer_event(shell, id, PointerAction::Move, x, y);
        let hovered = shell.render.open[0].view.pointer().clone();
        let mut fs = font_system();
        let mut measure = Measure::default();
        let (mut reused, mut full) = (Vec::new(), Vec::new());
        let open = &shell.render.open[0];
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

/// A button that hides the item, one that shows it, and the item, whose clicks are counted. `label` follows `shown`.
const HIDE_PROGRAM: &str = r#"import "kachel/shell"

component Bar()
  state shown = true
  state count = 0
  Row { gap = 6px,
    Text { text = "hide", on_click = fn() shown = false end },
    Text { text = "show", on_click = fn() shown = true end },
    Text { text = if shown then "on" else "off" end, id = "label" },
    if shown then
      Text { text = "item {count}", on_click = fn() count = count + 1 end }
    end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// The events of a click at the centre of `at` on `surface`.
fn click_events(surface: SurfaceId, at: Bounds) -> [BackendEvent; 2] {
    let (x, y) = (at.x + at.w / 2.0, at.y + at.h / 2.0);
    [PointerAction::Down, PointerAction::Up].map(|action| BackendEvent::Pointer {
        button: crate::backend::Button::Left,
        surface,
        action,
        x,
        y,
    })
}

/// Clicks that wait together (#169): the item is hidden by the first one, so the second one finds no node; an item that came
/// back meanwhile is another one, which the user has not seen, and gets none of them either.
#[test]
fn a_queued_click_on_a_node_that_is_gone_runs_no_handler() {
    with_movable("gone", HIDE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let [hide, show, item] = buttons(shell.render.open[0].view.root().expect("a frame"))[..] else {
            panic!("three buttons");
        };
        let click = |shell: &mut Shell<'_, '_, Movable>, at: &[Bounds]| {
            queued.borrow_mut().extend(at.iter().flat_map(|at| click_events(bar, *at)));
            shell.handle_input();
            shell.frame();
            texts(shell.render.open[0].view.root().expect("a frame"))
        };
        assert_eq!(click(shell, &[hide, item]), ["hide", "show", "off"], "the item is gone");
        assert_eq!(click(shell, &[show]).last().map(String::as_str), Some("item 0"), "its click ran no handler");
        assert_eq!(click(shell, &[hide, show, item]).last().map(String::as_str), Some("item 0"), "it is another item");
        assert_eq!(click(shell, &[item]).last().map(String::as_str), Some("item 1"), "a click on the new item counts");
    });
}

/// `tree` while the backend takes no frame (#169, ADR 0078): the nodes, their texts and the state are those of the last commit, not
/// the nodes shown with the values of the program. The frame is presented once, when the backend is ready again.
#[test]
fn a_tree_asked_for_while_a_surface_waits_shows_one_state() {
    with_movable("waits", HIDE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let hide = buttons(shell.render.open[0].view.root().expect("a frame"))[0];
        let before = presented(shell, bar);
        shell.render.backend_mut().busy = true;
        queued.borrow_mut().extend(click_events(bar, hide));
        shell.handle_input();
        shell.frame();
        let tree = shell.call("tree", &json!({})).unwrap_or_else(|_| panic!("`tree` answers"));
        let component = &tree["surfaces"]["bar-HEADLESS-1"]["root"];
        assert_eq!(component["state"]["shown"], json!(false), "the state of the program: {component}");
        let children = component["children"][0]["children"].as_array().expect("the children of the row");
        assert_eq!(children.len(), 3, "the item is gone from the nodes too: {children:?}");
        assert_eq!(children[2]["props"]["text"], json!("off"), "the text: {}", children[2]);
        assert_eq!(texts(shell.render.open[0].view.root().expect("a frame")), ["hide", "show", "off"]);
        assert_eq!(presented(shell, bar), before, "a backend that is not ready gets no frame");

        shell.render.backend_mut().busy = false;
        shell.frame();
        assert_eq!(presented(shell, bar), before + 1, "the frame is presented when the backend is ready");
        shell.frame();
        assert_eq!(presented(shell, bar), before + 1, "and only once");
    });
}

/// A panel with a button whose label changes with a state, and a slide that runs translate and opacity (M7-05).
const TEXTURE_PROGRAM: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  state open = false
  state count = 0
  Row { padding = 4px,
    Text { id = "toggle", text = "panel", on_click = fn() open = not open end },
    if open then
      Panel { position = TopRight, margin = 4px,
        padding = 16px, translate_y = 0px ~ Ease(200ms), opacity = 1.0 ~ Ease(200ms), paint = [Fill(p.slate_700)],
        starting = { opacity = 0.0, translate_y = -8px },
        exiting = { opacity = 0.0, translate_y = -8px },
        Box { padding = 8px, paint = [Fill(p.slate_600)], on_click = fn() count = count + 1 end,
          Text { text = if count == 0 then "zero" else "one" end } } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// The same slide with a scale motion on the panel: it takes the old path (M7-05).
const SCALE_PROGRAM: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  state open = false
  Row { padding = 4px,
    Text { id = "toggle", text = "panel", on_click = fn() open = not open end },
    if open then
      Panel { position = TopRight, margin = 4px,
        padding = 16px, scale = 0.5 ~ Ease(200ms), opacity = 1.0 ~ Ease(200ms), paint = [Fill(p.slate_700)],
        starting = { opacity = 0.0, scale = 0.5 },
        exiting = { opacity = 0.0, scale = 0.5 },
        Text { text = "scaled" } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// The same slide with a text in the panel that fades in on its own (M7-05): the panel's child takes the old path.
const CHILD_PROGRAM: &str = r#"import "kachel/shell"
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
        Text { text = "fading", opacity = 1.0 ~ Ease(200ms), starting = { opacity = 0.0 } } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// The texture of the surface `id` (`None` once it is gone) after each frame until no surface runs a motion, and one
/// frame after that. The first entry is the texture before the first frame of the run (M7-05).
fn textures_until_settled<B: SurfaceBackend>(shell: &mut Shell<'_, '_, B>, id: SurfaceId) -> Vec<TextureUse> {
    let texture = |shell: &Shell<'_, '_, B>| {
        shell.render.open.iter().find(|open| open.id == id).map_or(TextureUse::None, |open| open.view.texture())
    };
    let mut seen = vec![texture(shell)];
    let mut steps = 0;
    while shell.render.open.iter().any(|open| open.view.motion().is_animating()) {
        assert!(steps < 200, "the motion settles");
        shell.tree.runtime().advance(16).expect("a fake clock");
        shell.frame();
        seen.push(texture(shell));
        steps += 1;
    }
    shell.tree.runtime().advance(16).expect("a fake clock");
    shell.frame();
    seen.push(texture(shell));
    seen
}

/// A run of frames that draws a panel once as a texture and then moves it: drawn, moved until the motion ends, and no
/// texture from the first frame after the motion on (M7-05).
fn assert_drawn_then_moved(seen: &[TextureUse]) {
    let first = seen.iter().position(|t| *t != TextureUse::None).expect("the panel is drawn");
    assert_eq!(seen[first], TextureUse::Drawn, "the first frame draws the texture: {seen:?}");
    let last_moved = seen.iter().rposition(|t| *t == TextureUse::Moved).expect("the panel moves");
    assert!(seen[first + 1..=last_moved].iter().all(|t| *t == TextureUse::Moved), "then it moves: {seen:?}");
    assert!(seen[last_moved + 1..].iter().all(|t| *t == TextureUse::None), "no texture after the motion: {seen:?}");
    assert_eq!(seen.last(), Some(&TextureUse::None), "gone after the motion: {seen:?}");
}

/// The frames after a change of content: the texture moves until the motion ends, and then there is none (M7-05).
fn assert_drawn_then_moved_from_now(seen: &[TextureUse]) {
    assert_eq!(seen.last(), Some(&TextureUse::None), "gone after the motion: {seen:?}");
    let last_moved = seen.iter().rposition(|t| *t == TextureUse::Moved).expect("the panel moves");
    assert!(seen[..=last_moved].iter().all(|t| *t == TextureUse::Moved), "moved until the end: {seen:?}");
    assert!(seen[last_moved + 1..].iter().all(|t| *t == TextureUse::None), "no texture after: {seen:?}");
}

/// The frames of a slide draw the panel once as a texture and then move it, and the first frame after the motion has no
/// texture and no layer (M7-05).
#[test]
fn a_sliding_panel_is_drawn_once_as_a_texture_and_then_moved() {
    with_movable("texture-slide", SLIDE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        let panel = shell.render.open.get(1).map(|open| open.id);
        click_centre(shell, queued, bar, at);
        let panel = panel.unwrap_or_else(|| shell.render.open[1].id);
        let seen = textures_until_settled(shell, panel);
        assert_drawn_then_moved(&seen);
        let open = shell.render.open.iter().find(|open| open.id == panel).expect("the panel is open");
        let layered = open.view.list().expect("a frame").commands.iter().any(|c| matches!(c, Command::Layer { .. }));
        assert!(!layered, "the first frame after the motion draws no layer");
    });
}

/// The layer textures are not freed while the panel is drawn with one, and they are freed once the first frame without
/// one was shown (M7-05).
#[test]
fn the_texture_of_a_slide_is_freed_after_the_motion_and_not_before() {
    with_movable("texture-free", SLIDE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        let panel = shell.render.open[1].id;
        let mut moved = 0;
        let freed = shell.backend().freed;
        for _ in 0..200 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
            let open = shell.render.open.iter().find(|open| open.id == panel).expect("the panel is open");
            if open.view.texture() == TextureUse::None {
                break;
            }
            moved += 1;
            assert_eq!(shell.backend().freed, freed, "nothing is freed while the texture is in use");
        }
        assert!(moved > 1, "the panel moved as a texture");
        assert!(shell.backend().freed > freed, "the texture is freed after the motion");
    });
}

/// The layer of the panel `open`, as its last frame shows it (M7-05).
fn layer_of(open: &Open) -> std::sync::Arc<kachel_render::paint::Layer> {
    open.view
        .list()
        .expect("a frame")
        .commands
        .iter()
        .find_map(|c| match c {
            Command::Layer { layer, .. } => Some(layer.clone()),
            _ => None,
        })
        .expect("the panel is a layer")
}

/// The text of the first line of a layer, as drawn.
fn layer_texts(layer: &kachel_render::paint::Layer) -> Vec<String> {
    layer
        .list
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Content that changes during the slide is drawn again: the layer of the new content is new and shows the new text,
/// and the slide moves that texture until it settles (M7-05).
#[test]
fn a_change_of_content_during_the_slide_draws_the_texture_again() {
    with_movable("texture-content", TEXTURE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        let panel = shell.render.open[1].id;
        shell.tree.runtime().advance(16).expect("a fake clock");
        shell.frame();
        let before = layer_of(&shell.render.open[1]);
        assert_eq!(layer_texts(&before), ["zero"], "the layer shows the content before the change");
        assert_eq!(shell.render.open[1].view.texture(), TextureUse::Moved, "the slide moves the texture");
        let button = first_button(shell.render.open[1].view.root().expect("a frame")).expect("the panel's button");
        click_centre(shell, queued, panel, button);
        shell.tree.runtime().advance(16).expect("a fake clock");
        shell.frame();
        let after = layer_of(&shell.render.open[1]);
        assert!(!std::sync::Arc::ptr_eq(&before, &after), "the changed content is drawn into a new layer");
        assert_eq!(layer_texts(&after), ["one"], "the layer shows the new text");
        let seen = textures_until_settled(shell, panel);
        assert_drawn_then_moved_from_now(&seen);
    });
}

/// A panel that leaves is drawn as a texture until it has left, and the texture is gone after that (M7-05).
#[test]
fn a_leaving_panel_is_drawn_as_a_texture_until_it_has_left() {
    with_movable("texture-leave", SLIDE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        let panel = shell.render.open[1].id;
        textures_until_settled(shell, panel);
        click_centre(shell, queued, bar, at);
        let seen = textures_until_settled(shell, panel);
        assert_drawn_then_moved(&seen);
    });
}

/// A scale motion of the panel takes the old path: no texture at any frame (M7-05).
#[test]
fn a_scale_motion_of_the_panel_takes_the_old_path() {
    with_movable("texture-scale", SCALE_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        let panel = shell.render.open[1].id;
        let seen = textures_until_settled(shell, panel);
        assert!(seen.len() > 3, "the slide runs frames: {seen:?}");
        assert!(seen.iter().all(|t| *t == TextureUse::None), "no frame is a texture: {seen:?}");
    });
}

/// A child of the panel that moves during the slide takes the old path: no texture at any frame (M7-05).
#[test]
fn a_child_that_moves_during_the_slide_takes_the_old_path() {
    with_movable("texture-child", CHILD_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a button");
        click_centre(shell, queued, bar, at);
        let panel = shell.render.open[1].id;
        let seen = textures_until_settled(shell, panel);
        assert!(seen.len() > 3, "the slide runs frames: {seen:?}");
        assert!(seen.iter().all(|t| *t == TextureUse::None), "no frame is a texture: {seen:?}");
    });
}

/// A bar with one box that paints with the shader `shader.wgsl` (M7-07, ADR 0079).
const SHADER_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Box { width = 40px, height = 20px, paint = [Shader("shader.wgsl")] }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {output = "HEADLESS-1"})
end
"#;

/// A shader that reads `in.time` and paints its red channel with it.
const TIME_SHADER: &str = "fn paint(in: Input) -> vec4f { return vec4f(in.time, 0.0, 0.0, 1.0); }\n";

/// A shader that does not read the time.
const PLAIN_SHADER: &str = "fn paint(in: Input) -> vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }\n";

/// `check` on the bar of `SHADER_PROGRAM`, whose shader file is `wgsl`, under Reduce Motion when `reduced`.
fn with_shader_bar(name: &str, wgsl: &str, reduced: bool, check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
    with_bar_program(name, SHADER_PROGRAM, &[("shader.wgsl", wgsl)], reduced, check);
}

/// `check` on a bar that runs `program`, with `files` written beside it, under Reduce Motion when `reduced`.
fn with_bar_program(
    name: &str,
    program: &str,
    files: &[(&str, &str)],
    reduced: bool,
    check: impl FnOnce(&mut Shell<'_, '_, Headless>),
) {
    let dir = std::env::temp_dir().join(format!("kachel-shader-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, program).expect("the program is written");
    for (path, text) in files {
        fs::write(dir.join(path), text).expect("the file is written");
    }
    let mut analysis = analyze(&[Arg { display: "main.kl".into(), path: file.clone() }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    // The shared step of the commands: the Kachel shader functions are generated and checked (ADR 0083).
    let refused = kachel_ir::attach_shader_functions(&mut analysis);
    assert!(refused.is_empty(), "no shader is refused: {refused:?}");
    let program = lower(&analysis);
    let main = program.main.expect("a main");
    let niri = parse_fake_niri(FAKE).expect("the fake file parses");
    let mut out: Vec<u8> = Vec::new();
    let clock = Clock::Fake(Fake::new(0, 1_000, None));
    let fake = Some(FakeNiri { file: niri, log: None, recorded: Vec::new() });
    let mut runtime = Runtime::with_niri(&program, &mut out, clock, fake).expect("a runtime");
    let mut shell = Shell::new(&mut runtime, &program, Headless::default());
    shell.render.set_reduced_motion(reduced);
    let panics = shell.run(main).expect("main runs");
    assert!(panics.is_empty(), "no panic: {panics:?}");
    check(&mut shell);
    let _ = fs::remove_dir_all(&dir);
}

/// A bar that paints its box with the Kachel function `function` (ADR 0083, #193); `function` is the whole function,
/// named `look`. Its helpers are in `function` too.
fn kachel_bar_program(function: &str) -> String {
    format!(
        "import \"kachel/shell\"\n\n{function}\ncomponent Bar({{output}})\n  \
         Box {{ width = 40px, height = 20px, paint = [Shader(look)] }}\nend\n\n\
         pub fn main()\n  shell.bar({{output = \"HEADLESS-1\", anchor = Top, height = 60px}}, \
         Bar {{output = \"HEADLESS-1\"}})\nend\n"
    )
}

/// The time `in.time` of the first shader of the bar's shown list, in seconds (M7-07).
fn shader_time(shell: &Shell<'_, '_, Headless>) -> f32 {
    let list = shell.render.open[0].view.list().expect("a shown frame");
    list.commands
        .iter()
        .find_map(|command| match command {
            kachel_render::paint::Command::Shader { time, .. } => Some(*time),
            _ => None,
        })
        .expect("the shader is shown")
}

/// A shader that reads `in.time` keeps its surface drawing while it is visible: a frame after every step of 16 ms,
/// and its time counts the seconds of the render side's clock (ADR 0079).
#[test]
fn a_shader_that_reads_the_time_keeps_its_surface_drawing_and_counts_seconds() {
    with_shader_bar("time", TIME_SHADER, false, |shell| {
        let start = shader_time(shell);
        let mut last = shell.render.open[0].frames;
        for _ in 0..10 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
            let frames = shell.render.open[0].frames;
            assert!(frames > last, "a frame while the shader runs");
            last = frames;
        }
        shell.tree.runtime().advance(1_000).expect("a fake clock");
        shell.frame();
        let later = shader_time(shell);
        assert!(later > start, "the time goes on: {start} -> {later}");
    });
}

/// A shader that does not read `in.time` leaves the surface at rest (ADR 0079).
#[test]
fn a_shader_that_does_not_read_the_time_leaves_the_surface_at_rest() {
    with_shader_bar("plain", PLAIN_SHADER, false, |shell| {
        let at_rest = shell.render.open[0].frames;
        for _ in 0..60 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert_eq!(shell.render.open[0].frames, at_rest, "no frame after the first one");
    });
}

/// Under Reduce Motion the time of a shader is 0 and the surface rests (ADR 0079, #124).
#[test]
fn under_reduced_motion_a_time_shader_gets_zero_and_rests() {
    with_shader_bar("reduced", TIME_SHADER, true, |shell| {
        assert_eq!(shader_time(shell), 0.0);
        let at_rest = shell.render.open[0].frames;
        for _ in 0..60 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert_eq!(shell.render.open[0].frames, at_rest, "no frame under Reduce Motion");
        assert_eq!(shader_time(shell), 0.0);
    });
}

/// A Kachel function that reads `input.time` keeps its surface drawing while it is visible, as the WGSL one does (ADR
/// 0083).
#[test]
fn a_kachel_shader_that_reads_the_time_keeps_its_surface_drawing() {
    let program = kachel_bar_program("fn look(input)\n  vec4(input.time, 0.0, 0.0, 1.0)\nend\n");
    with_bar_program("kachel-time", &program, &[], false, |shell| {
        let start = shader_time(shell);
        let mut last = shell.render.open[0].frames;
        for _ in 0..10 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
            let frames = shell.render.open[0].frames;
            assert!(frames > last, "a frame while the shader runs");
            last = frames;
        }
        shell.tree.runtime().advance(1_000).expect("a fake clock");
        shell.frame();
        let later = shader_time(shell);
        assert!(later > start, "the time goes on: {start} -> {later}");
    });
}

/// A Kachel function that does not read the time leaves the surface at rest (ADR 0083).
#[test]
fn a_kachel_shader_that_does_not_read_the_time_leaves_the_surface_at_rest() {
    let program = kachel_bar_program("fn look(input)\n  vec4(1.0, 0.0, 0.0, 1.0)\nend\n");
    with_bar_program("kachel-plain", &program, &[], false, |shell| {
        let at_rest = shell.render.open[0].frames;
        for _ in 0..60 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert_eq!(shell.render.open[0].frames, at_rest, "no frame after the first one");
    });
}

/// The whole input handed to a helper that reads only `pos` does not keep the surface drawing: the helper's reads are
/// the function's reads (ADR 0079, #193).
#[test]
fn a_helper_that_reads_only_the_position_of_the_input_leaves_the_surface_at_rest() {
    let function =
        "fn spot(i: ShaderInput)\n  i.pos\nend\n\nfn look(input)\n  vec4(spot(input).x, 0.0, 0.0, 1.0)\nend\n";
    with_bar_program("kachel-spot", &kachel_bar_program(function), &[], false, |shell| {
        let at_rest = shell.render.open[0].frames;
        for _ in 0..60 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert_eq!(shell.render.open[0].frames, at_rest, "no frame after the first one");
    });
}

/// A helper that reads the time keeps the surface drawing, as a read in the function does (ADR 0079, #193).
#[test]
fn a_helper_that_reads_the_time_keeps_the_surface_drawing() {
    let function =
        "fn clock_red(i: ShaderInput)\n  i.time\nend\n\nfn look(input)\n  vec4(clock_red(input), 0.0, 0.0, 1.0)\nend\n";
    with_bar_program("kachel-clock-helper", &kachel_bar_program(function), &[], false, |shell| {
        let start = shader_time(shell);
        let at_rest = shell.render.open[0].frames;
        for _ in 0..10 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert!(shell.render.open[0].frames > at_rest, "a frame while the helper's shader runs");
        assert!(shader_time(shell) > start, "the time goes on");
    });
}

/// A bar whose only shader is the Kachel function `look` as the effect of its box (ADR 0083, #194).
fn kachel_effect_program(function: &str) -> String {
    kachel_bar_program(function).replace("paint = [Shader(look)]", "paint = [Fill(#ffffffff)], effect = Shader(look)")
}

/// An effect that reads the time through a helper keeps its surface drawing, as a paint does (ADR 0083, #194).
#[test]
fn a_kachel_effect_that_reads_the_time_keeps_its_surface_drawing() {
    let function = "fn beat(i: EffectInput)\n  i.time\nend\n\n\
                    fn look(input: EffectInput)\n  input.content(input.pos) * beat(input)\nend\n";
    with_bar_program("kachel-effect-time", &kachel_effect_program(function), &[], false, |shell| {
        let mut last = shell.render.open[0].frames;
        for _ in 0..10 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
            let frames = shell.render.open[0].frames;
            assert!(frames > last, "a frame while the effect runs");
            last = frames;
        }
    });
}

/// An effect that reads only `content` and `pos` leaves its surface at rest (ADR 0083, #194).
#[test]
fn a_kachel_effect_that_does_not_read_the_time_leaves_the_surface_at_rest() {
    let function = "fn look(input: EffectInput)\n  input.content(input.pos) * 0.5\nend\n";
    with_bar_program("kachel-effect-plain", &kachel_effect_program(function), &[], false, |shell| {
        let at_rest = shell.render.open[0].frames;
        for _ in 0..60 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert_eq!(shell.render.open[0].frames, at_rest, "no frame after the first one");
    });
}

/// Under Reduce Motion the time of a Kachel shader is 0 and its surface rests (ADR 0079, #124).
#[test]
fn under_reduced_motion_a_kachel_time_shader_gets_zero_and_rests() {
    let program = kachel_bar_program("fn look(input)\n  vec4(input.time, 0.0, 0.0, 1.0)\nend\n");
    with_bar_program("kachel-reduced", &program, &[], true, |shell| {
        assert_eq!(shader_time(shell), 0.0);
        let at_rest = shell.render.open[0].frames;
        for _ in 0..60 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert_eq!(shell.render.open[0].frames, at_rest, "no frame under Reduce Motion");
        assert_eq!(shader_time(shell), 0.0);
    });
}

/// `PANEL_PROGRAM` with a box in the popup of the panel that paints with the shader `time.wgsl` (M7-07, ADR 0079).
fn panel_shader_program() -> String {
    PANEL_PROGRAM.replace(
        r#"Popup { placement = Below, Text { text = "p" } },"#,
        r#"Popup { placement = Below, Box { width = 30px, height = 20px, paint = [Shader("time.wgsl")] } },"#,
    )
}

/// A panel with a shader that reads the time draws while it is open and no longer once it is closed (ADR 0079): its
/// surface keeps drawing only while it is visible.
#[test]
fn a_time_shader_in_a_panel_draws_while_it_is_open_and_not_after_it_closed() {
    let dir = std::env::temp_dir().join(format!("kachel-panel-time-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    fs::write(dir.join("time.wgsl"), TIME_SHADER).expect("the shader is written");
    let file = dir.join("main.kl");
    fs::write(&file, panel_shader_program()).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = Rc::new(Cell::new(0));
    let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        assert!(shell.render.ticking(), "the open panel shows a shader that reads the time");
        for _ in 0..5 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert!(shell.render.ticking(), "it keeps drawing while the panel is open");
        let panel = shell.render.open[1].id;
        queued.borrow_mut().push(BackendEvent::Focus(Some(panel)));
        shell.handle_input();
        queued.borrow_mut().push(BackendEvent::Focus(None));
        shell.handle_input();
        assert_eq!(shell.render.open.len(), 1, "the panel is closed");
        assert!(!shell.render.ticking(), "no surface draws the time once the panel is closed");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A panel declared inside a background surface: its time shader keeps the panel drawing while it is open (ADR 0079,
/// #414).
#[test]
fn a_time_shader_in_a_panel_of_a_background_keeps_drawing_while_open() {
    let dir = std::env::temp_dir().join(format!("kachel-panel-bg-time-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    fs::write(dir.join("time.wgsl"), TIME_SHADER).expect("the shader is written");
    let file = dir.join("main.kl");
    fs::write(&file, BACKGROUND_PANEL_PROGRAM).expect("the program is written");
    let backend = Scripted { inner: Headless::default(), queued: Rc::default(), opened: Rc::new(Cell::new(0)) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        assert!(shell.render.ticking(), "the open panel of the background shows a shader that reads the time");
        let panel = shell.render.open.iter().position(|open| open.view.ticking()).expect("the panel draws the time");
        let at_open = shell.render.open[panel].frames;
        for _ in 0..5 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        assert!(shell.render.open[panel].frames > at_open, "the panel keeps drawing while it is open");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A background whose box holds a panel with a box that paints with the shader `time.wgsl` (#414).
const BACKGROUND_PANEL_PROGRAM: &str = r#"import "kachel/shell"

component Card()
  Box { width = 200px, height = 200px, paint = [Fill(#202020ff), Shader("time.wgsl")] }
end

component Bg()
  Box {
    width = 10px, height = 10px,
    Panel { position = Middle, Card {} },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.background({output = o.name}, Bg {}) end)
end
"#;

/// A shader that reads `in.pointer` and paints its coordinates (M7-07, ADR 0079).
const POINTER_SHADER: &str = "fn paint(in: Input) -> vec4f { return vec4f(in.pointer.x, in.pointer.y, 0.0, 1.0); }\n";

/// The pointer of the first shader of the bar's shown list, and the box it paints (M7-07).
fn shader_pointer(shell: &Shell<'_, '_, Headless>) -> ([f32; 2], [f32; 4]) {
    let list = shell.render.open[0].view.list().expect("a shown frame");
    list.commands
        .iter()
        .find_map(|command| match command {
            kachel_render::paint::Command::Shader { rect, pointer, .. } => Some((*pointer, *rect)),
            _ => None,
        })
        .expect("the shader is shown")
}

/// A pointer move over a surface whose shown list has a shader that reads the pointer draws it again, with the
/// pointer relative to the box of the shader (ADR 0079). The pointer is in no program handler: the bar has none.
#[test]
fn a_pointer_move_draws_a_shader_that_reads_the_pointer_relative_to_its_box() {
    with_shader_bar("pointer", POINTER_SHADER, false, |shell| {
        let before = shell.render.open[0].frames;
        pointer_to(shell, 10.0, 12.0);
        shell.frame();
        assert!(shell.render.open[0].frames > before, "the move draws the surface again");
        let (pointer, rect) = shader_pointer(shell);
        assert_eq!(pointer, [10.0 - rect[0], 12.0 - rect[1]], "the pointer relative to the box");
    });
}

/// A pointer move over a surface without a shader that reads the pointer does not draw it (ADR 0079).
#[test]
fn a_pointer_move_does_not_draw_a_shader_that_does_not_read_the_pointer() {
    with_shader_bar("pointer-plain", PLAIN_SHADER, false, |shell| {
        let before = shell.render.open[0].frames;
        pointer_to(shell, 10.0, 12.0);
        shell.frame();
        assert_eq!(shell.render.open[0].frames, before, "no frame for a move");
        let (pointer, _) = shader_pointer(shell);
        assert_eq!(pointer, [0.0, 0.0], "a shader that does not read the pointer gets 0");
    });
}

/// A bar with a toggle that opens a panel which slides in (`starting` and `translate_y`), with a box that paints with
/// `pointer.wgsl` (M7-07, ADR 0079).
const MOVING_PANEL_PROGRAM: &str = r#"import "kachel/shell"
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
        Box { width = 60px, height = 30px, paint = [Shader("pointer.wgsl")] } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// The pointer and the rectangle of the first shader of a list, looking into its layers (M7-07).
fn deep_shader(list: &DrawList) -> Option<([f32; 2], [f32; 4])> {
    list.commands.iter().find_map(|command| match command {
        kachel_render::paint::Command::Shader { rect, pointer, .. } => Some((*pointer, *rect)),
        kachel_render::paint::Command::Layer { layer, .. } => deep_shader(&layer.list),
        _ => None,
    })
}

/// The shader of a panel that moves gets the pointer less the slide of the panel: its content is painted at rest and
/// then moved as a texture, so the pointer is in the coordinates of the content (ADR 0078, M7-05, M7-07).
#[test]
fn a_moving_panel_gives_its_shader_the_pointer_less_the_slide() {
    let dir = std::env::temp_dir().join(format!("kachel-moving-panel-pointer-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    fs::write(dir.join("pointer.wgsl"), POINTER_SHADER).expect("the shader is written");
    let file = dir.join("main.kl");
    fs::write(&file, MOVING_PANEL_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let backend = Movable { inner: Headless::default(), busy: false, freed: 0, queued: Rc::clone(&queued) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a toggle");
        click_centre(shell, &queued, bar, at);
        assert_eq!(shell.render.open.len(), 2, "the panel opened");
        shell.tree.runtime().advance(100).expect("a fake clock");
        shell.frame();
        let panel = shell.render.open[1].id;
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: panel,
            action: PointerAction::Move,
            x: 20.0,
            y: 10.0,
        });
        shell.handle_input();
        shell.frame();
        let view = &shell.render.open[1].view;
        let slide = view.root().and_then(|root| root.folded.as_ref()).map(|folded| folded.computed.translate);
        let slide = slide.expect("the panel is laid out");
        assert!(slide[1].abs() > 0.5, "the panel is still sliding: {slide:?}");
        assert!(matches!(view.texture(), TextureUse::Drawn | TextureUse::Moved), "the panel moves as a texture");
        let (pointer, rect) = deep_shader(view.list().expect("a shown frame")).expect("the shader is shown");
        // The content is painted at rest, so the box is at its own rectangle and the pointer is less the slide.
        assert_eq!(pointer, [20.0 - slide[0] - rect[0], 10.0 - slide[1] - rect[1]]);
    });
    let _ = fs::remove_dir_all(&dir);
}

/// Before any pointer move a shader that reads the pointer gets (-10000, -10000), the value for a pointer off the
/// surface (M7-07, ADR 0079).
#[test]
fn a_shader_that_reads_the_pointer_is_far_away_before_the_pointer_moves() {
    with_shader_bar("pointer-off", POINTER_SHADER, false, |shell| {
        let (pointer, _) = shader_pointer(shell);
        assert_eq!(pointer, [-10000.0, -10000.0]);
    });
}

/// The `fx.wgsl` of the effect tests: an effect that scales its content by `amount` (#174).
const EFFECT_FILE: &str = "struct Params {\n    amount: f32,\n}\n\nfn effect(in: Input, p: Params) -> vec4f {\n    return content(in.pos) * p.amount;\n}\n";

/// A bar whose box has an effect that glides its amount on hover, and whose hover also changes its colour (#174).
const GLOW_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Box { id = "glow", width = 60px, height = 30px, paint = [Fill(#ffffffff)],
    effect = Shader("fx.wgsl", {amount = 0.0}, {margin = 4px}),
    hover = { paint = [Fill(#ff0000ff)], effect = Shader("fx.wgsl", {amount = 1.0}, {margin = 4px}) ~ Linear(200ms) } }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {output = "HEADLESS-1"})
end
"#;

/// A bar with a popup, open from the start, whose box has an effect with a margin of 4 px (#174).
const EFFECT_POPUP_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state open = true
  Box {
    if open then
      Popup { placement = Below, offset = 4px, width = 80px, height = 40px,
        Box { width = 80px, height = 40px, paint = [Fill(#334155ff)],
          effect = Shader("fx.wgsl", {amount = 0.5}, {margin = 4px}) } },
    end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {output = "HEADLESS-1"})
end
"#;

/// A bar with a button that opens a panel whose child glows: the panel slides in and then rests (#174).
const EFFECT_PANEL_PROGRAM: &str = r#"import "kachel/shell"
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
        Box { id = "glow", width = 60px, height = 30px, paint = [Fill(p.slate_600)],
          effect = Shader("fx.wgsl", {amount = 0.5}, {margin = 4px}) } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// Runs `check` on the headless shell of `program`, with `fx.wgsl` next to it (#174).
fn with_effect_bar(name: &str, program: &str, check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
    let dir = std::env::temp_dir().join(format!("kachel-effect-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, program).expect("the program is written");
    fs::write(dir.join("fx.wgsl"), EFFECT_FILE).expect("the shader is written");
    with_program_on(std::slice::from_ref(&file), FAKE, Headless::default(), check);
    let _ = fs::remove_dir_all(&dir);
}

/// A bar with a picture of an SVG whose width glides on hover, from 40 px to 120 px in 200 ms (M7-11).
const SVG_GLIDE_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Box { id = "pic", width = 40px, height = 30px, paint = [Image("pic.svg")],
    hover = { width = 120px ~ Linear(200ms) } }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {output = "HEADLESS-1"})
end
"#;

/// `with_effect_bar` for a program that shows `pic.svg` next to `main.kl`.
fn with_svg_bar(name: &str, program: &str, check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
    let dir = std::env::temp_dir().join(format!("kachel-svg-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, program).expect("the program is written");
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><circle cx="5" cy="5" r="4" fill="#ff0000"/></svg>"##;
    fs::write(dir.join("pic.svg"), svg).expect("the picture is written");
    with_program_on(std::slice::from_ref(&file), FAKE, Headless::default(), check);
    let _ = fs::remove_dir_all(&dir);
}

/// The width of the picture the surface draws, if it draws one.
fn drawn_picture_width(list: &DrawList) -> Option<u32> {
    list.commands.iter().find_map(|command| match command {
        kachel_render::paint::Command::Image { picture, .. } => Some(picture.width),
        _ => None,
    })
}

/// A picture of an SVG that glides its width makes a raster at the start and few while it glides (at most one per time
/// its shown side doubles), and one at the size it rests at (M7-11, ADR 0079). The rasters follow the shown size.
#[test]
fn an_svg_picture_that_glides_its_width_makes_few_rasters() {
    with_svg_bar("glide", SVG_GLIDE_PROGRAM, |shell| {
        let pic = shell.render.open[0].view.root().expect("a frame").children[0].bounds;
        assert_eq!(shell.render.open[0].view.rasters_made(), 1, "the first frame makes the raster");
        assert_eq!(drawn_picture_width(shell.render.open[0].view.list().expect("a frame")), Some(40));
        pointer_to(shell, pic.x + pic.w / 2.0, pic.y + pic.h / 2.0);
        let before = shell.render.open[0].view.rasters_made();
        // 25 frames of 10 ms: the glide takes 200 ms of them, the rest is at rest at 120 px.
        for _ in 0..25 {
            advance_and_draw(shell, 10);
        }
        let during = shell.render.open[0].view.rasters_made() - before;
        assert!(during <= 3, "a glide of 25 frames makes {during} rasters");
        assert!(during >= 1, "the size at rest is rastered");
        assert_eq!(drawn_picture_width(shell.render.open[0].view.list().expect("a frame")), Some(120));
    });
}

/// The effect of the first command of `list` and its content layer, if the list starts with an effect (#174).
fn first_effect(list: &DrawList) -> Option<(std::sync::Arc<kachel_render::paint::Layer>, Vec<u8>)> {
    list.commands.iter().find_map(|command| match command {
        Command::Effect { layer, params, .. } => Some((layer.clone(), params.clone())),
        _ => None,
    })
}

/// The effect of the first command of `list`, looking into the layers of the list (a moving panel is a layer, #174).
fn deep_effect(list: &DrawList) -> Option<std::sync::Arc<kachel_render::paint::Layer>> {
    list.commands.iter().find_map(|command| match command {
        Command::Effect { layer, .. } => Some(layer.clone()),
        Command::Layer { layer, .. } => deep_effect(&layer.list),
        _ => None,
    })
}

/// A popup whose box has an effect draws the effect on its own surface, with the box as its content (#174).
#[test]
fn an_effect_of_a_popup_is_drawn_on_the_popup_surface() {
    let dir = std::env::temp_dir().join(format!("kachel-effect-popup-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, EFFECT_POPUP_PROGRAM).expect("the program is written");
    fs::write(dir.join("fx.wgsl"), EFFECT_FILE).expect("the shader is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = Rc::new(Cell::new(0));
    let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        assert_eq!(shell.render.open.len(), 2, "the bar and its popup are open");
        let list = shell.render.open[1].view.list().expect("the popup has a frame");
        assert_eq!(list.commands.len(), 1, "the popup draws its effect and nothing else: {:?}", list.commands);
        let Command::Effect { layer, margin, opacity, .. } = &list.commands[0] else {
            panic!("the popup's effect is recorded: {:?}", list.commands);
        };
        assert_eq!((*margin, *opacity), (4.0, 1.0));
        assert!(
            layer
                .list
                .commands
                .iter()
                .any(|c| matches!(c, Command::Rect { color, .. } if *color == [0x33, 0x41, 0x55, 0xff])),
            "the content is the popup's paint"
        );
    });
    let _ = fs::remove_dir_all(&dir);
}

/// The program of a popup with a margin whose effect reads the pointer (ADR 0083, point 3, #195).
const POINTER_POPUP_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Box {
    Popup { placement = Below, offset = 4px, width = 80px, height = 40px,
      effect = Shader("pointer.wgsl", {amount = 1.0}, {margin = 4px}),
      Box { width = 80px, height = 40px, paint = [Fill(#334155ff)] } },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {output = "HEADLESS-1"})
end
"#;

/// A shader that reads `in.pointer`, so that the UI gives it the pointer.
const POINTER_FILE: &str = "struct Params {\n    amount: f32,\n}\n\nfn effect(in: Input, p: Params) -> vec4f {\n    \
    return content(in.pos) * p.amount * (1.0 + in.pointer.x * 0.0);\n}\n";

/// The pointer an effect of a popup with a margin reads is in the content's coordinates, as the nodes' bounds are: the
/// point (5, 5) of the content is (5, 5) for the shader, and not (9, 9) of the surface (ADR 0083, point 3, #195).
#[test]
fn the_pointer_a_popup_effect_reads_is_in_the_content() {
    let dir = std::env::temp_dir().join(format!("kachel-effect-pointer-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, POINTER_POPUP_PROGRAM).expect("the program is written");
    fs::write(dir.join("pointer.wgsl"), POINTER_FILE).expect("the shader is written");
    with_program_on(std::slice::from_ref(&file), FAKE, Headless::default(), |shell| {
        let popup = shell.render.open[1].id;
        pointer_event(shell, popup, PointerAction::Move, 5.0, 5.0);
        shell.frame();
        let list = shell.render.open[1].view.list().expect("the popup has a frame");
        let pointer = list.commands.iter().find_map(|command| match command {
            Command::Effect { pointer, .. } => Some(*pointer),
            _ => None,
        });
        assert_eq!(pointer, Some([5.0, 5.0]), "the effect reads the content's point: {:?}", list.commands);
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A panel at rest draws the effect of its child on its own surface (#174).
#[test]
fn an_effect_in_a_resting_panel_is_drawn_on_the_panel_surface() {
    let dir = std::env::temp_dir().join(format!("kachel-effect-panel-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    fs::write(dir.join("fx.wgsl"), EFFECT_FILE).expect("the shader is written");
    let file = dir.join("main.kl");
    fs::write(&file, EFFECT_PANEL_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let backend = Movable { inner: Headless::default(), busy: false, freed: 0, queued: Rc::clone(&queued) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a toggle");
        click_centre(shell, &queued, bar, at);
        for _ in 0..40 {
            shell.tree.runtime().advance(16).expect("a fake clock");
            shell.frame();
        }
        let panel = &shell.render.open[1].view;
        assert_eq!(panel.texture(), TextureUse::None, "the panel rests and is not a texture");
        assert!(deep_effect(panel.list().expect("a frame")).is_some(), "the child's effect is on the panel surface");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A panel that slides with an effect inside draws its content once as a texture, and that texture holds the effect
/// (M7-05, #174).
#[test]
fn an_effect_in_a_moving_panel_is_in_its_texture() {
    let dir = std::env::temp_dir().join(format!("kachel-effect-moving-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    fs::write(dir.join("fx.wgsl"), EFFECT_FILE).expect("the shader is written");
    let file = dir.join("main.kl");
    fs::write(&file, EFFECT_PANEL_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let backend = Movable { inner: Headless::default(), busy: false, freed: 0, queued: Rc::clone(&queued) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let bar = shell.render.open[0].id;
        let at = first_button(shell.render.open[0].view.root().expect("a frame")).expect("a toggle");
        click_centre(shell, &queued, bar, at);
        shell.tree.runtime().advance(100).expect("a fake clock");
        shell.frame();
        let view = &shell.render.open[1].view;
        assert!(matches!(view.texture(), TextureUse::Drawn | TextureUse::Moved), "the panel moves as a texture");
        assert!(deep_effect(view.list().expect("a shown frame")).is_some(), "the texture holds the effect");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// While only the amount of an effect glides, the content layer is the same `Arc` from frame to frame, and the
/// parameters change (#174, ADR 0078).
#[test]
fn a_parameter_that_glides_keeps_the_content_layer() {
    with_effect_bar("glide", GLOW_PROGRAM, |shell| {
        let glow = shell.render.open[0].view.root().expect("a frame").children[0].bounds;
        pointer_to(shell, glow.x + glow.w / 2.0, glow.y + glow.h / 2.0);
        advance_and_draw(shell, 50);
        let (first, first_params) =
            first_effect(shell.render.open[0].view.list().expect("a frame")).expect("an effect");
        advance_and_draw(shell, 50);
        let (second, second_params) =
            first_effect(shell.render.open[0].view.list().expect("a frame")).expect("an effect");
        assert!(std::sync::Arc::ptr_eq(&first, &second), "the content layer is kept while the amount glides");
        assert_ne!(first_params, second_params, "the amount glides");
    });
}

/// The content layer of an effect is freed once its content changes: nothing keeps the old layer alive (#174, M7-05).
#[test]
fn the_layer_of_an_effect_is_freed_when_its_content_changes() {
    with_effect_bar("freed", GLOW_PROGRAM, |shell| {
        let glow = shell.render.open[0].view.root().expect("a frame").children[0].bounds;
        let (white, _) = first_effect(shell.render.open[0].view.list().expect("a frame")).expect("an effect");
        let weak = std::sync::Arc::downgrade(&white);
        drop(white);
        pointer_to(shell, glow.x + glow.w / 2.0, glow.y + glow.h / 2.0);
        advance_and_draw(shell, 50);
        assert!(weak.upgrade().is_none(), "the old content's layer is gone");
        let (red, _) = first_effect(shell.render.open[0].view.list().expect("a frame")).expect("an effect");
        assert!(red
            .list
            .commands
            .iter()
            .any(|c| matches!(c, Command::Rect { color, .. } if *color == [255, 0, 0, 255])));
    });
}

/// A background on each output (ADR 0091), and a bar on each output below it: its root is a column of one fill.
const BACKGROUND_PROGRAM: &str = r#"import "kachel/shell"

component Back({output})
  Column { paint = [Fill(#203040ff)] }
end

component Bar({output})
  Row { padding = 4px, Text { text = "bar" } }
end

pub fn main()
  shell.each_output(fn(o)
    shell.background({output = o.name}, Back {output = o.name})
    shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name})
  end)
end
"#;

/// The same, with a bar at the bottom of the output.
const BOTTOM_BAR_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Row { padding = 4px, Text { text = "bar" } }
end

pub fn main()
  shell.each_output(fn(o)
    shell.bar({output = o.name, anchor = Bottom, height = 30px}, Bar {output = o.name})
  end)
end
"#;

/// A background is opened first, so it is below the bar of its output, and it covers the whole output (ADR 0091).
#[test]
fn a_background_is_opened_below_the_bar_of_its_output_and_covers_the_output() {
    with_source(BACKGROUND_PROGRAM, |shell| {
        let open = &shell.render.open;
        assert_eq!(open.len(), 2, "one background and one bar");
        assert_eq!(open[0].name, "background-HEADLESS-1");
        assert_eq!(open[0].desc.anchor, Anchor::All);
        assert_eq!((open[0].desc.width, open[0].desc.height), (1920.0, 1080.0));
        assert_eq!(open[0].origin, (0.0, 0.0));
        assert_eq!(open[1].name, "bar-HEADLESS-1");
        assert_eq!((open[1].desc.width, open[1].desc.height), (1920.0, 30.0));
    });
}

/// A change of the size and scale of the output gives the background its new size and scale: its nodes are kept, and
/// one more frame is drawn (ADR 0091).
#[test]
fn a_fit_gives_a_background_the_new_size_and_scale_and_keeps_its_nodes() {
    with_source(BACKGROUND_PROGRAM, |shell| {
        let bar = shell.render.open[0].bar;
        let frames = shell.render.open[0].frames;
        let commit = Commit {
            generation: shell.render.generation,
            number: shell.render.committed + 1,
            bars: vec![BarChange::Fit { bar, width: 800.0, height: 500.0, scale: 2.0 }],
            ..Default::default()
        };
        shell.render.commit(commit);
        let open = &shell.render.open[0];
        assert_eq!((open.desc.width, open.desc.height, open.desc.scale), (800.0, 500.0, 2.0));
        assert_eq!(open.origin, (0.0, 0.0));
        assert!(open.view.root().is_some(), "the nodes of the background are kept");
        shell.frame();
        assert_eq!(shell.render.open[0].frames, frames + 1, "one more frame after the change");
    });
}

/// A bar at the bottom of an output that grows keeps its height and sits at the new bottom edge (ADR 0091).
#[test]
fn a_fit_puts_a_bottom_bar_at_the_bottom_edge_of_its_new_size() {
    with_source(BOTTOM_BAR_PROGRAM, |shell| {
        let bar = shell.render.open[0].bar;
        assert_eq!(shell.render.open[0].origin, (0.0, 1080.0 - 30.0));
        shell
            .render
            .apply(ToRender::Outputs(std::collections::BTreeMap::from([("HEADLESS-1".to_string(), (1920.0, 600.0))])));
        let commit = Commit {
            generation: shell.render.generation,
            number: shell.render.committed + 1,
            bars: vec![BarChange::Fit { bar, width: 1920.0, height: 30.0, scale: 1.0 }],
            ..Default::default()
        };
        shell.render.commit(commit);
        assert_eq!(shell.render.open[0].origin, (0.0, 600.0 - 30.0));
    });
}

const TOP_BAR_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Row { padding = 4px, Text { text = "bar" } }
end

pub fn main()
  shell.each_output(fn(o)
    shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name})
  end)
end
"#;

/// A move of a bar changes its edge in place (ADR 0120): it keeps its surface, its name and its tree, its description has
/// the new anchor, and it sits at the new edge. Moving it back puts it at the top again.
#[test]
fn a_move_puts_a_bar_at_its_new_edge_in_place() {
    with_source(TOP_BAR_PROGRAM, |shell| {
        let (bar, id, name) = (shell.render.open[0].bar, shell.render.open[0].id, shell.render.open[0].name.clone());
        assert_eq!(shell.render.open[0].origin, (0.0, 0.0));
        let commit = Commit {
            generation: shell.render.generation,
            number: shell.render.committed + 1,
            bars: vec![BarChange::Move { bar, anchor: Anchor::Bottom }],
            ..Default::default()
        };
        shell.render.commit(commit);
        let open = &shell.render.open[0];
        assert_eq!(open.id, id, "the bar keeps its surface");
        assert_eq!(open.name, name, "the bar keeps its name");
        assert_eq!(open.desc.anchor, Anchor::Bottom, "the description has the new anchor");
        assert_eq!((open.desc.width, open.desc.height), (1920.0, 30.0), "the size stays");
        assert_eq!(open.origin, (0.0, 1080.0 - 30.0), "the bar sits at the bottom edge");
        assert!(open.view.root().is_some(), "the nodes of the bar are kept");
        shell.frame();
        let commit = Commit {
            generation: shell.render.generation,
            number: shell.render.committed + 1,
            bars: vec![BarChange::Move { bar, anchor: Anchor::Top }],
            ..Default::default()
        };
        shell.render.commit(commit);
        assert_eq!(shell.render.open[0].origin, (0.0, 0.0), "moved back, the bar is at the top again");
        assert_eq!(shell.render.open[0].desc.anchor, Anchor::Top);
    });
}

const POPUP_BAR_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Box { padding = 4px, Text { text = "bar" }, Popup { placement = Below, Text { text = "menu", padding = 8px } } }
end

pub fn main()
  shell.each_output(fn(o)
    shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name})
  end)
end
"#;

/// A popup of a bar that moves to the bottom edge is placed again in the moved bar's free area: below the box it no longer
/// fits on the output, so it flips above it (ADR 0120).
#[test]
fn a_move_places_the_popup_of_the_bar_again() {
    with_source(POPUP_BAR_PROGRAM, |shell| {
        let bar = shell.render.open[0].bar;
        let popup_y = |shell: &Shell<'_, '_, Headless>| {
            shell
                .render
                .open
                .iter()
                .find_map(|open| match open.kind {
                    SurfaceKind::Popup { position: (_, y), .. } => Some(y),
                    _ => None,
                })
                .expect("the popup is open")
        };
        let below = popup_y(shell);
        assert!(below > 0.0, "below the box at the top: {below}");
        let commit = Commit {
            generation: shell.render.generation,
            number: shell.render.committed + 1,
            bars: vec![BarChange::Move { bar, anchor: Anchor::Bottom }],
            ..Default::default()
        };
        shell.render.commit(commit);
        shell.frame();
        let above = popup_y(shell);
        assert!(above < 0.0, "above the box at the bottom edge: {above}");
    });
}

/// A hot reload reuses the background of its output for the new background, and the bar for the new bar, and never the
/// bar for the background (ADR 0034, ADR 0091).
#[test]
fn a_hot_reload_reuses_the_background_and_not_the_bar_of_its_output() {
    with_source(BACKGROUND_PROGRAM, |shell| {
        let (background_id, bar_id) = (shell.render.open[0].id, shell.render.open[1].id);
        let (background, bar) = (shell.render.open[0].bar, shell.render.open[1].bar);
        let generation = shell.render.generation + 1;
        // The new generation opens the bar first, so a reuse by output alone would give the bar the background's
        // surface.
        let commit = Commit {
            generation,
            number: 1,
            bars: vec![
                BarChange::Open {
                    bar,
                    output: "HEADLESS-1".into(),
                    anchor: Anchor::Top,
                    width: 1920.0,
                    height: 30.0,
                    scale: 1.0,
                },
                BarChange::Open {
                    bar: background,
                    output: "HEADLESS-1".into(),
                    anchor: Anchor::All,
                    width: 1920.0,
                    height: 1080.0,
                    scale: 1.0,
                },
            ],
            ..Default::default()
        };
        shell.render.commit(commit);
        // The background is opened below the bar whatever the order of the commit.
        let open = &shell.render.open;
        assert_eq!(open[0].name, "background-HEADLESS-1");
        assert_eq!(open[0].id, background_id, "the background keeps its surface");
        assert_eq!(open[1].name, "bar-HEADLESS-1");
        assert_eq!(open[1].id, bar_id, "the bar keeps its surface");
    });
}

/// A bar with a box that has an `on_drag`, and a popup that opens with the bar and has a box with an `on_drag` too.
/// Each handler writes its phase into `log`, which the bar shows (ADR 0096).
const DRAG_POPUP_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state log = ""
  state open = true
  Box { width = 200px, height = 60px,
    on_drag = fn(d) log = log .. " bar:{d.phase}" end,
    Text { text = log },
    if open then
      Popup { placement = Below, offset = 4px, width = 80px, height = 40px,
        Box { width = 80px, height = 40px,
          on_drag = fn(d) log = log .. " pop:{d.phase}" end,
        },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The text of the bar's log, the first text of the bar at `index` (the first surface).
fn drag_log(shell: &Shell<'_, '_, Paced>) -> String {
    let root = shell.render.open[0].view.root().expect("a frame");
    texts(root).into_iter().next().unwrap_or_default()
}

/// Closing a popup during a started drag cancels it: the popup's `on_drag` gets `DragCancel` once, and nothing more
/// (ADR 0096, `lose_drag`).
#[test]
fn closing_a_popup_during_a_started_drag_sends_cancel() {
    let dir = std::env::temp_dir().join(format!("kachel-drag-close-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, DRAG_POPUP_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let backend = Paced { inner: Headless::default(), queued: Rc::clone(&queued) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        assert_eq!(shell.render.open.len(), 2, "the bar and its popup are open");
        let popup = shell.render.open[1].id;
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: popup,
            action: PointerAction::Down,
            x: 10.0,
            y: 10.0,
        });
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: popup,
            action: PointerAction::Move,
            x: 30.0,
            y: 10.0,
        });
        shell.handle_input();
        assert_eq!(drag_log(shell), " pop:DragStart", "the drag of the popup has started");
        // Closing is not an input of the backend, so the program's answer is shown by a frame that is run here.
        shell.render.close_popup(popup);
        shell.receive();
        shell.tree.settle();
        shell.frame();
        assert_eq!(drag_log(shell), " pop:DragStart pop:DragCancel", "closing the popup cancels its drag, once");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A second `Down` without an `Up` cancels the drag that is started: the bar's `on_drag` gets `DragCancel` and no
/// `DragEnd` (ADR 0096: a release that never came).
#[test]
fn a_second_down_without_up_cancels_the_started_drag() {
    let dir = std::env::temp_dir().join(format!("kachel-drag-down-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, DRAG_POPUP_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let backend = Paced { inner: Headless::default(), queued: Rc::clone(&queued) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let bar = shell.render.open[0].id;
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: bar,
            action: PointerAction::Down,
            x: 50.0,
            y: 30.0,
        });
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: bar,
            action: PointerAction::Move,
            x: 70.0,
            y: 30.0,
        });
        shell.handle_input();
        assert_eq!(drag_log(shell), " bar:DragStart", "the drag has started");
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: bar,
            action: PointerAction::Down,
            x: 50.0,
            y: 30.0,
        });
        shell.handle_input();
        assert_eq!(
            drag_log(shell),
            " bar:DragStart bar:DragCancel",
            "the second press cancels the drag, without an end"
        );
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A bar and a window that is open from the start. The window's `on_close` counts the requests in the state, and the window
/// shows the count, so a test sees every run (ADR 0099). The count changes and the window is still rendered, so it stays open.
const WINDOW_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state closes = 0
  Column {
    Text { text = "bar" },
    Window { width = 200px, height = 100px, on_close = fn() closes = closes + 1 end,
      Text { text = "{closes}" },
    },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {output = "HEADLESS-1"})
end
"#;

/// A backend that gives a window the size `size` once `ready` is asked for it, as a compositor does (ADR 0099). The other
/// surfaces are `Headless`'s, and the events the test queues are given.
struct Sized {
    inner: Headless,
    queued: Rc<std::cell::RefCell<Vec<BackendEvent>>>,
    windows: Vec<SurfaceId>,
    size: Rc<Cell<(f32, f32)>>,
}

impl SurfaceBackend for Sized {
    fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        let id = self.inner.open(desc)?;
        if desc.window.is_some() {
            self.windows.push(id);
        }
        Ok(id)
    }

    fn close(&mut self, id: SurfaceId) {
        self.inner.close(id);
    }

    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
        if self.windows.contains(&id) {
            Some(self.size.get())
        } else {
            self.inner.ready(id)
        }
    }

    fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
        self.inner.present(id, list, fonts)
    }

    fn take_events(&mut self) -> Vec<BackendEvent> {
        std::mem::take(&mut self.queued.borrow_mut())
    }
}

/// A `CloseRequested` runs the window's `on_close` once, and only as often as the compositor asks: the window stays open,
/// since the program still renders it (ADR 0099).
#[test]
fn a_close_request_of_a_window_runs_its_on_close_once() {
    let dir = std::env::temp_dir().join(format!("kachel-close-req-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, WINDOW_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = Rc::new(Cell::new(0));
    let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        assert_eq!(shell.render.open.len(), 2, "the bar and its window are open");
        let window = shell.render.open[1].id;
        queued.borrow_mut().push(BackendEvent::CloseRequested(window));
        shell.handle_input();
        let root = shell.render.open[1].view.root().expect("a frame");
        assert_eq!(texts(root), vec!["1".to_string()], "on_close ran once");
        assert_eq!(shell.render.open.len(), 2, "the window is still rendered, so it stays open");
        shell.handle_input();
        let root = shell.render.open[1].view.root().expect("a frame");
        assert_eq!(texts(root), vec!["1".to_string()], "without a new request on_close does not run again");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// The `window` resize of the inspector (E0042 on a display) is refused by a backend that does not resize windows: the
/// answer is not done, and the window keeps its size. The backend is `Scripted`, which keeps the trait's default.
#[test]
fn a_resize_that_the_backend_refuses_changes_no_window() {
    let dir = std::env::temp_dir().join(format!("kachel-resize-refused-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, WINDOW_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = Rc::new(Cell::new(0));
    let backend = Scripted { inner: Headless::default(), queued: Rc::clone(&queued), opened: Rc::clone(&opened) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let done =
            shell.render.input("window-1", crate::message::Input::Resize((50.0, 40.0))).expect("the window is open");
        assert!(!done.done, "the backend gives no size: the answer is not done, and the inspector says E0042");
        let root = shell.render.open[1].view.root().expect("a frame");
        assert_eq!((root.bounds.w, root.bounds.h), (200.0, 100.0), "the window keeps its size");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A `Resized` lays the window out in the size `ready` gives it, and draws it (ADR 0099).
#[test]
fn a_window_the_compositor_resized_is_laid_out_in_its_new_size() {
    let dir = std::env::temp_dir().join(format!("kachel-resized-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, WINDOW_PROGRAM).expect("the program is written");
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let size = Rc::new(Cell::new((200.0_f32, 100.0_f32)));
    let backend =
        Sized { inner: Headless::default(), queued: Rc::clone(&queued), windows: Vec::new(), size: Rc::clone(&size) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        let window = shell.render.open[1].id;
        size.set((400.0, 300.0));
        queued.borrow_mut().push(BackendEvent::Resized(window));
        shell.handle_input();
        let root = shell.render.open[1].view.root().expect("a frame");
        assert_eq!((root.bounds.w, root.bounds.h), (400.0, 300.0), "the window is laid out in the size ready gives");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// Two stops, `one` and `two`, that take an `a` in their `on_key` and record it in `seen`, which a Text shows. `one` takes Tab
/// too when `takes_tab` (#251).
fn tab_program(takes_tab: bool) -> String {
    let one_tab = if takes_tab {
        r#"if k.name == "Tab" then
            seen = "one-tab"
            true
          else
            false
          end"#
    } else {
        "false"
    };
    format!(
        r#"import "kachel/shell"

component Bar({{output}})
  state seen = "none"
  Column {{
    Text {{ text = "one", on_click = fn() end,
      on_key = fn(k)
        if k.name == "a" then
          seen = "one-a"
          true
        else
          {one_tab}
        end
      end }},
    Text {{ text = "two", on_click = fn() end,
      on_key = fn(k)
        if k.name == "a" then
          seen = "two-a"
          true
        else
          false
        end
      end }},
    Text {{ text = seen }},
  }}
end

pub fn main()
  shell.each_output(fn(o) shell.bar({{output = o.name, anchor = Top, height = 60px}}, Bar {{output = o.name}}) end)
end
"#
    )
}

/// Runs `program` on a headless shell, then calls `check`.
fn with_tab_program(program: &str, check: impl FnOnce(&mut Shell<'_, '_, Headless>)) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kachel-tab-queue-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, program).expect("the program is written");
    with_program_on(std::slice::from_ref(&file), FAKE, Headless::default(), check);
    let _ = fs::remove_dir_all(&dir);
}

/// One turn of the loop, as `run` takes it: the trees are settled and committed, then the frame and the messages.
fn turn<B: SurfaceBackend>(shell: &mut Shell<'_, '_, B>) {
    shell.settle_and_commit();
    shell.frame();
}

/// A key press of the keyboard focus of the first surface of the shell, through the render side (`key_event`).
fn press_key(shell: &mut Shell<'_, '_, Headless>, name: &str) {
    press_key_on(shell, 0, name);
}

/// A key press of the keyboard focus of the surface `at` of the shell, through the render side (`key_event`).
fn press_key_on(shell: &mut Shell<'_, '_, Headless>, at: usize, name: &str) {
    let id = shell.render.open[at].id;
    shell.render.key_event(id, KeyPress { name: name.to_string(), ..KeyPress::default() });
}

/// The text of the focused node of the first surface, if it is a Text.
fn focused_text(shell: &Shell<'_, '_, Headless>) -> Option<String> {
    fn find<'n>(node: &'n Node, ident: &str) -> Option<&'n Node> {
        if &*node.ident == ident {
            return Some(node);
        }
        node.children.iter().find_map(|child| find(child, ident))
    }
    let view = &shell.render.open[0].view;
    let node = find(view.root()?, view.focus()?)?;
    match &node.data.kind {
        Kind::Text { text } => Some(text.clone()),
        _ => None,
    }
}

/// A Tab that no `on_key` takes is answered by the program in its next commit, and the key behind it waits until then: the
/// `a` goes to the node that the Tab focused, not to the one that had the focus when it was pressed (#251).
#[test]
fn a_key_behind_a_pending_tab_waits_and_goes_to_the_new_focus() {
    with_tab_program(&tab_program(false), |shell| {
        press_key(shell, "Tab");
        turn(shell);
        assert_eq!(focused_text(shell).as_deref(), Some("one"), "the first Tab moves at once, nothing takes it");
        press_key(shell, "Tab");
        press_key(shell, "a");
        assert_eq!(
            focused_text(shell).as_deref(),
            Some("one"),
            "the Tab waits for the program: the focus has not moved"
        );
        for _ in 0..4 {
            turn(shell);
        }
        assert_eq!(focused_text(shell).as_deref(), Some("two"), "the program did not take the Tab: the focus moved on");
        let texts = texts(shell.render.open[0].view.root().expect("a frame"));
        assert!(texts.iter().any(|t| t == "two-a"), "the `a` went to `two`, the new focus: {texts:?}");
    });
}

/// A Tab that an `on_key` takes keeps the focus, and the key behind it goes to that node (#251).
#[test]
fn a_key_behind_a_tab_that_an_on_key_takes_goes_to_the_old_focus() {
    with_tab_program(&tab_program(true), |shell| {
        press_key(shell, "Tab");
        turn(shell);
        press_key(shell, "Tab");
        press_key(shell, "a");
        for _ in 0..4 {
            turn(shell);
        }
        assert_eq!(focused_text(shell).as_deref(), Some("one"), "`one` took the Tab: the focus stays");
        let texts = texts(shell.render.open[0].view.root().expect("a frame"));
        assert!(texts.iter().any(|t| t == "one-a"), "the `a` went to `one`: {texts:?}");
    });
}

/// Keys behind a pending Tab keep their order: a second Tab that is pressed while the first waits is answered in turn, and the
/// letter after it goes to the node that the second Tab focused (#251).
#[test]
fn keys_behind_a_pending_tab_keep_their_order() {
    with_tab_program(&tab_program(false), |shell| {
        press_key(shell, "Tab");
        turn(shell);
        press_key(shell, "Tab");
        press_key(shell, "Tab");
        press_key(shell, "a");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(focused_text(shell).as_deref(), Some("one"), "two untaken Tabs wrap from `one` over `two` to `one`");
        let texts = texts(shell.render.open[0].view.root().expect("a frame"));
        assert!(texts.iter().any(|t| t == "one-a"), "the `a` went to the node after both Tabs: {texts:?}");
    });
}

/// A key press of the keyboard focus of the first surface, as a repeat of the keyboard (#251).
fn press_repeat(shell: &mut Shell<'_, '_, Headless>, name: &str) {
    let id = shell.render.open[0].id;
    shell.render.key_event(id, KeyPress { name: name.to_string(), repeat: true, ..KeyPress::default() });
}

/// The keys the render side sent to the program since the last clear: the name and whether each is a repeat (#251).
fn sent_keys(shell: &Shell<'_, '_, Headless>) -> Vec<(String, bool)> {
    shell
        .render
        .out
        .iter()
        .filter_map(|message| match message {
            ToProgram::Event(crate::message::Event { action: crate::message::Action::Key { press, .. }, .. }) => {
                Some((press.name.clone(), press.repeat))
            }
            _ => None,
        })
        .collect()
}

/// A repeat is dropped while the program has not answered an earlier repeat; a press is never dropped, and a repeat goes on
/// once the program has answered (#251).
#[test]
fn a_repeat_is_dropped_until_the_program_answers_one() {
    with_tab_program(&tab_program(false), |shell| {
        press_key(shell, "Tab");
        turn(shell);
        turn(shell);
        shell.render.out.clear();
        press_repeat(shell, "a");
        press_repeat(shell, "a");
        press_key(shell, "a");
        assert_eq!(sent_keys(shell), vec![("a".to_string(), true), ("a".to_string(), false)]);
        turn(shell);
        shell.render.out.clear();
        press_repeat(shell, "a");
        assert_eq!(sent_keys(shell), vec![("a".to_string(), true)], "answered: the next repeat goes on");
    });
}

/// A popup in a scrolled child is anchored to the moved place (ADR 0100, point 5): its anchor is the painted box of its
/// parent, which the offset of the scroll moved up.
#[test]
fn a_popup_in_a_scrolled_child_is_anchored_to_the_moved_place() {
    use crate::style::{Computed, Folded, Inherit};
    use crate::{Handlers, Node, NodeData};
    fn boxed(kind: Kind, c: Computed, ident: &str) -> Node {
        let data =
            Arc::new(NodeData { kind, look: crate::look::Look::default(), id: None, handlers: Handlers::default() });
        let mut node = Node::new(Arc::from(ident), data, Vec::new());
        node.folded = Some(Folded { computed: c, inherited: Vec::new(), inherit: Inherit::default() });
        node
    }
    let size = Computed { width: Some(100.0), height: Some(50.0), ..crate::style::NONE };
    let block =
        |ident: &str| boxed(Kind::Box, Computed { width: Some(20.0), height: Some(30.0), ..crate::style::NONE }, ident);
    let mut anchored = block("s/0");
    anchored.children.push(boxed(
        Kind::Popup { placement: crate::Placement::Below, align: crate::Align::Center, offset: 0.0 },
        crate::style::NONE,
        "s/0/p",
    ));
    let mut root = boxed(Kind::Scroll { horizontal: false }, size, "s");
    root.children = vec![anchored, block("s/1"), block("s/2")];
    let offsets = Offsets::from([(Arc::from("s"), 10.0)]);
    crate::layout::lay_out(
        &mut root,
        (200.0, 100.0, 1.0),
        &mut font_system(),
        &mut Measure::default(),
        &Laid::default(),
        &offsets,
    );
    let painted = root.children[0].painted;
    assert_eq!(painted.y, -10.0, "the first box is moved up by the offset of 10 px");
    let popups = popups_of(&root, &crate::motion::Motion::new(false), 100.0, 50.0, false, false);
    assert_eq!(popups.len(), 1);
    assert_eq!(popups[0].anchor, painted, "the popup is anchored to the moved box");
}

/// A bar whose `Column` holds a `Scroll` of four 30 px boxes in 40 px, so `a` and `b` are at the top and `c` and `d` below it.
/// The boxes write their names into `hovered` when the pointer enters them; `a` and `b` write their drag phases into `log`.
/// The bar shows the name and the log (ADR 0100, points 6 and 7).
const SCROLL_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state hovered = "none"
  state log = ""
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px,
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        on_hover = fn(inside) if inside then hovered = "a" end end,
        on_drag = fn(d) log = log .. " a:{d.phase}" end,
      },
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        on_hover = fn(inside) if inside then hovered = "b" end end,
        on_drag = fn(d) log = log .. " b:{d.phase}" end,
      },
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        on_hover = fn(inside) if inside then hovered = "c" end end,
      },
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        on_hover = fn(inside) if inside then hovered = "d" end end,
      },
    },
    Text { text = hovered .. log },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The first text of the bar: the hovered name and the log of `SCROLL_PROGRAM`.
fn scroll_text<B: SurfaceBackend>(shell: &Shell<'_, '_, B>) -> String {
    let root = shell.render.open[0].view.root().expect("a frame");
    texts(root).into_iter().next().unwrap_or_default()
}

/// The offset of the `Scroll` of the shown tree of the bar.
fn scroll_offset(shell: &Shell<'_, '_, Movable>) -> f32 {
    fn find(node: &Node) -> Option<&Node> {
        if matches!(node.data.kind, Kind::Scroll { .. }) {
            return Some(node);
        }
        node.children.iter().find_map(find)
    }
    let root = shell.render.open[0].view.root().expect("a frame");
    find(root).and_then(|node| node.scroll).expect("a scroll with an extent").offset
}

/// A wheel scroll draws a new frame without the program: the program does not answer, and the surface is drawn with the
/// offset (ADR 0100, point 7).
#[test]
fn a_scroll_draws_a_frame_without_the_program() {
    with_movable("scroll-frame", SCROLL_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let frames = shell.render.open[0].frames;
        queued.borrow_mut().push(BackendEvent::Scroll { surface: bar, x: 10.0, y: 5.0, dx: 0.0, dy: 20.0 });
        shell.handle_input();
        shell.frame();
        assert_eq!(scroll_offset(shell), 20.0, "the scroll moved by the wheel");
        assert_eq!(shell.render.open[0].frames, frames + 1, "the scroll is drawn as a frame of its own");
    });
}

/// After a scroll the hover is found again at the pointer's place: the box that comes under the pointer gets its
/// `on_hover`, and the one that left gets none (ADR 0100, point 6).
#[test]
fn a_scroll_moves_the_hover_to_the_box_that_comes_under_the_pointer() {
    with_movable("scroll-hover", SCROLL_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: bar,
            action: PointerAction::Move,
            x: 10.0,
            y: 35.0,
        });
        shell.handle_input();
        shell.frame();
        assert_eq!(scroll_text(shell), "b", "the pointer is over `b`");
        queued.borrow_mut().push(BackendEvent::Scroll { surface: bar, x: 10.0, y: 35.0, dx: 0.0, dy: 30.0 });
        shell.handle_input();
        shell.frame();
        assert_eq!(scroll_offset(shell), 30.0);
        assert_eq!(
            scroll_text(shell),
            "c",
            "the box under the pointer after the scroll is `c`, and its `on_hover` ran"
        );
    });
}

/// A drag goes on while its area scrolls: the drag of `a` takes a move after the scroll, too (ADR 0096, ADR 0100).
#[test]
fn a_drag_keeps_going_while_its_area_scrolls() {
    with_movable("scroll-drag", SCROLL_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: bar,
            action: PointerAction::Down,
            x: 10.0,
            y: 5.0,
        });
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: bar,
            action: PointerAction::Move,
            x: 10.0,
            y: 15.0,
        });
        shell.handle_input();
        assert!(scroll_text(shell).ends_with("a:DragStart"), "the drag has started: {}", scroll_text(shell));
        shell.render.scroll_event(bar, (10.0, 15.0), (0.0, 10.0));
        queued.borrow_mut().push(BackendEvent::Pointer {
            button: crate::backend::Button::Left,
            surface: bar,
            action: PointerAction::Move,
            x: 10.0,
            y: 20.0,
        });
        shell.handle_input();
        assert_eq!(scroll_offset(shell), 10.0, "the scroll moved while the drag went on");
        assert!(scroll_text(shell).ends_with("a:DragMove"), "the drag moves after the scroll: {}", scroll_text(shell));
    });
}

/// A bar whose `Scroll` holds two 30 px boxes in 40 px, and a popup below the second one (ADR 0100, point 5).
const SCROLL_POPUP_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px,
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        Popup { placement = Below, offset = 0px, width = 80px, height = 20px,
          Box { width = 80px, height = 20px, paint = [Fill(#f59e0bff)] },
        },
      },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// A scroll moves a popup whose anchor it moves: the popup sits below its box, and the box moves up with the offset, so
/// the popup moves up by the same way (ADR 0100, point 5).
#[test]
fn a_scroll_moves_the_popup_of_a_scrolled_box() {
    with_movable("scroll-popup", SCROLL_POPUP_PROGRAM, |shell, queued| {
        assert_eq!(shell.render.open.len(), 2, "the bar and its popup are open");
        let before = shell.render.open[1].origin;
        let bar = shell.render.open[0].id;
        // The content is 60 px and the view 40 px: the offset is limited to 20 px.
        queued.borrow_mut().push(BackendEvent::Scroll { surface: bar, x: 10.0, y: 35.0, dx: 0.0, dy: 20.0 });
        shell.handle_input();
        shell.frame();
        assert_eq!(scroll_offset(shell), 20.0);
        assert_eq!(shell.render.open[1].origin.1, before.1 - 20.0, "the popup moved up with its box");
    });
}

/// A bar whose `Scroll` of 40 px holds a box of 60 px that counts its clicks in the text of the bar (ADR 0100, point 5).
const CLICK_CUT_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state clicks = 0
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px,
      Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)],
        on_click = fn() clicks = clicks + 1 end,
      },
    },
    Text { text = "{clicks}" },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// A click counts only where its node can be seen: a press in the box, and a release at a point of the box that the scroll
/// cuts off, is no click; the same press and a release in the visible part is one (ADR 0100, point 5).
#[test]
fn a_release_in_the_part_a_scroll_cuts_off_is_no_click() {
    with_movable("scroll-click", CLICK_CUT_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let events = |y: f32| {
            [PointerAction::Down, PointerAction::Up].map(|action| BackendEvent::Pointer {
                button: crate::backend::Button::Left,
                surface: bar,
                action,
                x: 10.0,
                y: if action == PointerAction::Down { 10.0 } else { y },
            })
        };
        queued.borrow_mut().extend(events(50.0));
        shell.handle_input();
        shell.frame();
        assert_eq!(scroll_text(shell), "0", "the release below the scroll's box is no click");
        queued.borrow_mut().extend(events(20.0));
        shell.handle_input();
        shell.frame();
        assert_eq!(scroll_text(shell), "1", "the release in the visible part is a click");
    });
}

/// A bar whose `Scroll` of 40 px holds a box of 60 px that counts its clicks and drags in the text of the bar (ADR
/// 0100, point 5, ADR 0096). The thumb of the `Scroll` is the bar's own (#253).
const THUMB_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state log = ""
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px,
      Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)],
        on_click = fn() log = log .. " click" end,
        on_drag = fn(d) log = log .. " drag" end,
      },
    },
    Text { text = log },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The offset and the thumb (in the coordinates of the surface) of each `Scroll` of the shown tree of the bar,
/// outermost first, as the bar paints them (#253).
fn scrolls_of(shell: &Shell<'_, '_, Movable>) -> Vec<(f32, Option<Bounds>)> {
    fn walk(node: &Node, out: &mut Vec<(f32, Option<Bounds>)>) {
        if let (Kind::Scroll { .. }, Some(scroll)) = (&node.data.kind, node.scroll) {
            out.push((scroll.offset, crate::paint_nodes::bar_of(node, &crate::layout::computed(node))));
        }
        for child in &node.children {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(shell.render.open[0].view.root().expect("a frame"), &mut out);
    out
}

/// The identity of the first child of the first `Scroll` of the shown tree of the bar (#253).
fn scroll_child_ident(shell: &Shell<'_, '_, Movable>) -> Arc<str> {
    fn find(node: &Node) -> Option<Arc<str>> {
        if matches!(node.data.kind, Kind::Scroll { .. }) {
            return node.children.first().map(|child| Arc::clone(&child.ident));
        }
        node.children.iter().find_map(find)
    }
    find(shell.render.open[0].view.root().expect("a frame")).expect("a scroll with a child")
}

/// Queues `events` for the backend, handles them and draws the frame (#253).
fn deliver(
    shell: &mut Shell<'_, '_, Movable>,
    queued: &Rc<std::cell::RefCell<Vec<BackendEvent>>>,
    events: Vec<BackendEvent>,
) {
    queued.borrow_mut().extend(events);
    shell.handle_input();
    shell.frame();
}

/// A click of the inspector at (x, y) on the bar, which the program answers; the bar is drawn again (#253). A drag of
/// the bar holds the pointer, not the program, so the program is asked this way while a thumb is dragged.
fn click_at(shell: &mut Shell<'_, '_, Movable>, x: f32, y: f32) {
    let name = shell.render.open[0].name.clone();
    let done = shell
        .render
        .input(&name, crate::message::Input::Click(crate::message::Point::At(x, y), crate::backend::Button::Left))
        .expect("the click");
    // The inspector hands the events of its reply to its caller; here they go to the program, as the shell sends them.
    for event in done.events {
        shell.render.out.push(crate::message::ToProgram::Event(event));
    }
    shell.handle_input();
    shell.settle_and_commit();
    shell.frame();
}

/// A pointer event of the bar `bar` at (x, y).
fn pointer_at(bar: SurfaceId, action: PointerAction, x: f32, y: f32) -> BackendEvent {
    BackendEvent::Pointer { button: crate::backend::Button::Left, surface: bar, action, x, y }
}

/// A press on the thumb of a `Scroll` drags the bar: the thumb follows the pointer to both ends and beyond the surface,
/// and the offset follows the thumb (ADR 0100, point 5, #253). The thumb is 24 px of the 36 px track, so 12 px of thumb
/// way are 20 px of offset.
#[test]
fn a_press_on_the_thumb_moves_the_offset_to_both_ends_and_beyond_the_surface() {
    with_movable("scroll-thumb-ends", THUMB_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        assert_eq!(scrolls_of(shell)[0].1.map(|thumb| thumb.y), Some(2.0), "the thumb starts at the top of its track");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Down, 192.0, 10.0)]);
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 192.0, 16.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 10.0, "6 px of way are 10 px of offset");
        assert_eq!(scrolls_of(shell)[0].1.map(|thumb| thumb.y), Some(8.0), "the thumb moved 6 px down its track");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 192.0, 200.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 20.0, "outside the surface, below it, the offset is at its end");
        assert_eq!(scrolls_of(shell)[0].1.map(|thumb| thumb.y), Some(14.0), "the thumb is at the end of its track");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 192.0, -50.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 0.0, "above the surface, the offset is at its start");
        assert_eq!(scrolls_of(shell)[0].1.map(|thumb| thumb.y), Some(2.0), "the thumb is at the start of its track");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Up, 192.0, -50.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 0.0, "the release ends the drag");
    });
}

/// The way of the pointer along a bar is divided by the scale its box is painted with; a box that is laid out or painted
/// empty has the scale 1, so the offset stays a number (#257).
#[test]
fn an_empty_box_has_the_scale_one_for_a_drag_of_its_bar() {
    for (laid, painted, scale) in [(40.0, 20.0, 0.5), (40.0, 0.0, 1.0), (0.0, 0.0, 1.0), (0.0, 40.0, 1.0)] {
        assert_eq!(super::input::painted_scale(laid, painted), scale, "{laid} laid out, {painted} painted");
    }
}

/// A press on the thumb clicks nothing, calls no `on_drag` and keeps the focus (ADR 0100, point 5, #253): the drag of
/// the bar takes the whole press, so the box under the thumb gets neither a click nor a drag.
#[test]
fn a_press_on_the_thumb_clicks_nothing_calls_no_on_drag_and_keeps_the_focus() {
    with_movable("scroll-thumb-quiet", THUMB_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let focused = scroll_child_ident(shell);
        shell.render.open[0].view.set_focus(Some(Arc::clone(&focused)));
        deliver(
            shell,
            queued,
            vec![
                pointer_at(bar, PointerAction::Down, 192.0, 10.0),
                pointer_at(bar, PointerAction::Move, 192.0, 20.0),
                pointer_at(bar, PointerAction::Up, 192.0, 20.0),
            ],
        );
        assert!(scrolls_of(shell)[0].0 > 0.0, "the drag moved the content");
        assert_eq!(scroll_text(shell), "", "no click and no drag reached the program");
        assert_eq!(shell.render.open[0].view.focus(), Some(&focused), "the focus stays where it was");
    });
}

/// A press beside the thumb is a press on the content: it clicks the box, and the bar does not move (ADR 0100, point
/// 5).
#[test]
fn a_press_beside_the_thumb_clicks_the_content() {
    with_movable("scroll-thumb-beside", THUMB_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        deliver(
            shell,
            queued,
            vec![pointer_at(bar, PointerAction::Down, 100.0, 10.0), pointer_at(bar, PointerAction::Up, 100.0, 10.0)],
        );
        assert_eq!(scroll_text(shell), " click", "the press beside the thumb is the content's");
        assert_eq!(scrolls_of(shell)[0].0, 0.0, "and the bar does not move");
    });
}

/// A bar whose outer `Scroll` holds a box of 60 px and an inner `Scroll` of 40 px with a box of 60 px (ADR 0100, point
/// 5).
const NESTED_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px,
      Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)] },
      Scroll { width = 200px, height = 40px,
        Box { width = 200px, height = 60px, paint = [Fill(#22c55eff)] },
      },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// Where two thumbs lie one over the other, the innermost `Scroll` takes the press: its offset moves, the outer one
/// keeps its offset (ADR 0100, point 5, #253).
#[test]
fn the_innermost_thumb_under_the_press_takes_it() {
    with_movable("scroll-thumb-nested", NESTED_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        queued.borrow_mut().push(BackendEvent::Scroll { surface: bar, x: 100.0, y: 5.0, dx: 0.0, dy: 40.0 });
        shell.handle_input();
        shell.frame();
        let scrolls = scrolls_of(shell);
        assert_eq!(scrolls.iter().map(|scroll| scroll.0).collect::<Vec<_>>(), vec![40.0, 0.0]);
        let outer = scrolls[0].1.expect("the outer bar");
        assert!(outer.y <= 28.0 && 28.0 < outer.y + outer.h, "the outer thumb lies under the press");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Down, 192.0, 28.0)]);
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 192.0, 34.0)]);
        let scrolls = scrolls_of(shell);
        assert_eq!(scrolls[1].0, 10.0, "the inner scroll moved by 6 px of way");
        assert_eq!(scrolls[0].0, 40.0, "the outer scroll kept its offset");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Up, 192.0, 34.0)]);
    });
}

/// A bar whose `Scroll` goes away when the pointer enters the box above it, while its thumb is dragged (ADR 0100, point
/// 5).
const VANISH_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state shown = true
  Column { width = 200px, height = 60px,
    Box { width = 200px, height = 20px, paint = [Fill(#1e293bff)],
      on_click = fn() shown = false end,
    },
    if shown then
      Scroll { width = 200px, height = 40px,
        Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)] },
      }
    end
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// An area that goes away while its thumb is dragged ends the drag: nothing is moved or clicked, and the release is no
/// error (ADR 0100, point 5, #253).
#[test]
fn an_area_that_goes_away_while_its_thumb_is_dragged_ends_the_drag() {
    with_movable("scroll-thumb-gone", VANISH_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        assert_eq!(scrolls_of(shell).len(), 1, "the scroll is shown");
        deliver(
            shell,
            queued,
            vec![pointer_at(bar, PointerAction::Down, 192.0, 30.0), pointer_at(bar, PointerAction::Move, 192.0, 36.0)],
        );
        assert_eq!(scrolls_of(shell)[0].0, 10.0, "the drag moved the offset");
        click_at(shell, 192.0, 10.0);
        assert!(scrolls_of(shell).is_empty(), "the click of the box above takes the scroll away");
        deliver(
            shell,
            queued,
            vec![pointer_at(bar, PointerAction::Move, 192.0, 40.0), pointer_at(bar, PointerAction::Up, 192.0, 40.0)],
        );
        assert!(scrolls_of(shell).is_empty(), "the drag does not bring it back");
    });
}

/// A bar whose horizontal `Scroll` of 200 px holds a box of 300 px (ADR 0100, point 5).
const HORIZONTAL_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px, horizontal = true,
      Box { width = 300px, height = 40px, paint = [Fill(#38bdf8ff)] },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// A horizontal bar lies along the bottom edge: a press on its thumb drags it along the width, and the offset follows
/// (ADR 0100, point 5, #253). The thumb is 130.67 px of the 196 px track, so its travel is 65.33 px for 100 px of
/// offset.
#[test]
fn a_horizontal_thumb_is_dragged_along_the_width() {
    with_movable("scroll-thumb-horizontal", HORIZONTAL_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Down, 60.0, 36.0)]);
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 92.6667, 36.0)]);
        let half = scrolls_of(shell)[0].0;
        assert!((half - 50.0).abs() < 0.01, "half the travel is half the offset: {half}");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 300.0, 36.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 100.0, "the end of the content");
        let thumb = scrolls_of(shell)[0].1.expect("the bar");
        assert!((thumb.x - 67.3333).abs() < 0.01, "the thumb is at the end of its track: {}", thumb.x);
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, -100.0, 36.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 0.0, "the start of the content");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Up, -100.0, 36.0)]);
    });
}

/// A `Scroll` with `scale = 0.5`: its way on the screen is divided by the scale, so 3 px on the screen are 6 px of the
/// program, and 6 px of way are 10 px of offset (ADR 0100, point 5, #253).
#[test]
fn the_way_of_a_scaled_thumb_is_divided_by_the_scale() {
    const SCALED: &str = r#"import "kachel/shell"

component Bar({output})
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px, scale = 0.5,
      Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)] },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_movable("scroll-thumb-scaled", SCALED, |shell, queued| {
        let bar = shell.render.open[0].id;
        let thumb = scrolls_of(shell)[0].1.expect("the bar");
        let (x, y) = (thumb.x + thumb.w / 2.0, thumb.y + thumb.h / 2.0);
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Down, x, y)]);
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, x, y + 3.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 10.0, "3 px on the screen are 6 px of the program: 10 px of offset");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Up, x, y + 3.0)]);
    });
}

/// The bar of `NESTED_PROGRAM` one 60 px taller, so that the inner `Scroll` lies inside the surface, below the outer
/// box.
const NESTED_TALL_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  Column { width = 200px, height = 120px,
    Scroll { width = 200px, height = 40px,
      Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)] },
      Scroll { width = 200px, height = 40px,
        Box { width = 200px, height = 60px, paint = [Fill(#22c55eff)] },
      },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 120px}, Bar {output = o.name}) end)
end
"#;

/// A thumb that an outer `Scroll` cuts off takes no press (ADR 0100, point 5, #253): the inner `Scroll` lies below the
/// box of the outer one, so its thumb, inside the surface, is out of reach of the press and nothing moves.
#[test]
fn a_thumb_an_outer_scroll_cuts_off_takes_no_press() {
    with_movable("scroll-thumb-cut", NESTED_TALL_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        let inner = scrolls_of(shell)[1].1.expect("the inner bar");
        assert!(inner.y > 40.0, "the inner thumb lies below the outer box: {}", inner.y);
        let (x, y) = (inner.x + inner.w / 2.0, inner.y + inner.h / 2.0);
        deliver(
            shell,
            queued,
            vec![
                pointer_at(bar, PointerAction::Down, x, y),
                pointer_at(bar, PointerAction::Move, x, y + 10.0),
                pointer_at(bar, PointerAction::Up, x, y + 10.0),
            ],
        );
        assert_eq!(
            scrolls_of(shell).iter().map(|scroll| scroll.0).collect::<Vec<_>>(),
            vec![0.0, 0.0],
            "nothing moved"
        );
    });
}

/// A bar whose `Scroll` has a box of 60 px and a clickable box placed over the thumb (ADR 0100, point 5, #253): the box
/// is the topmost node there, so it gets the press and the click.
const BOX_OVER_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state log = ""
  Column { width = 200px, height = 60px,
    Box { width = 200px, height = 40px,
      Scroll { width = 200px, height = 40px,
        Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)] },
      },
      Box { place = TopLeft, x = 0px, y = 0px, width = 200px, height = 40px,
        on_click = fn() log = log .. " click" end,
      },
    },
    Text { text = log },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// A press on the thumb that a box placed over it covers is the box's press: it clicks the box, and the bar does not
/// move (ADR 0100, point 5, #253).
#[test]
fn a_box_over_the_thumb_takes_the_press() {
    with_movable("scroll-thumb-covered", BOX_OVER_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        deliver(
            shell,
            queued,
            vec![pointer_at(bar, PointerAction::Down, 192.0, 10.0), pointer_at(bar, PointerAction::Up, 192.0, 10.0)],
        );
        assert_eq!(scroll_text(shell), " click", "the box over the thumb is clicked");
        assert_eq!(scrolls_of(shell)[0].0, 0.0, "and the bar does not move");
    });
}

/// A leave ends the bar drag, as it ends the drag of a node: the display sends no more moves once the pointer is lost,
/// so the offset stays where it was and a later move does not move it (ADR 0096, ADR 0100, #253).
#[test]
fn a_leave_ends_the_bar_drag_and_the_offset_stays() {
    with_movable("scroll-thumb-leave", THUMB_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        deliver(
            shell,
            queued,
            vec![pointer_at(bar, PointerAction::Down, 192.0, 10.0), pointer_at(bar, PointerAction::Move, 192.0, 16.0)],
        );
        assert_eq!(scrolls_of(shell)[0].0, 10.0, "the drag moved the offset");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Leave, 192.0, 16.0)]);
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 192.0, 30.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 10.0, "after the leave the pointer moves nothing");
    });
}

/// Rows of which each writes its name into `hovered` when the pointer enters it, in a `Scroll` of 40 px (ADR 0100,
/// point 6).
const HOVER_ROWS_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state hovered = "none"
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px,
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        on_hover = fn(inside) if inside then hovered = "a" end end,
      },
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        on_hover = fn(inside) if inside then hovered = "b" end end,
      },
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        on_hover = fn(inside) if inside then hovered = "c" end end,
      },
      Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)],
        on_hover = fn(inside) if inside then hovered = "d" end end,
      },
    },
    Text { text = hovered },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The hover rests while the bar is dragged: the rows that the drag moves under the pointer get no `on_hover` until the
/// release, and the release finds the row under the pointer (ADR 0100, point 6, #253).
#[test]
fn the_hover_rests_while_the_bar_is_dragged() {
    with_movable("scroll-thumb-hover", HOVER_ROWS_PROGRAM, |shell, queued| {
        let bar = shell.render.open[0].id;
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 100.0, 10.0)]);
        assert_eq!(scroll_text(shell), "a", "the pointer is over `a`");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Down, 192.0, 10.0)]);
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 192.0, 16.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 40.0, "the drag moved the rows: `b` is under the pointer now");
        assert_eq!(scroll_text(shell), "a", "during the drag no other row gets its hover");
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Up, 192.0, 16.0)]);
        assert_eq!(scroll_text(shell), "b", "the release finds the row under the pointer");
    });
}

/// A `Scroll` that starts to leave, with an `exiting` look so that it is still drawn, ends the bar drag: a move
/// afterwards moves nothing (ADR 0100, point 5, #253).
#[test]
fn a_scroll_that_starts_to_leave_ends_the_drag() {
    const LEAVING: &str = r#"import "kachel/shell"

component Bar({output})
  state shown = true
  Column { width = 200px, height = 60px,
    if shown then
      Scroll { width = 200px, height = 40px, exiting = { translate_y = 32px },
        Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)] },
      }
    end,
    Box { width = 200px, height = 20px, paint = [Fill(#1e293bff)],
      on_click = fn() shown = false end,
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_movable("scroll-thumb-leaving", LEAVING, |shell, queued| {
        let bar = shell.render.open[0].id;
        deliver(
            shell,
            queued,
            vec![pointer_at(bar, PointerAction::Down, 192.0, 10.0), pointer_at(bar, PointerAction::Move, 192.0, 16.0)],
        );
        assert_eq!(scrolls_of(shell)[0].0, 10.0, "the drag moved the offset");
        click_at(shell, 100.0, 50.0);
        assert!(
            shell.render.open[0].view.root().is_some_and(|root| {
                fn leaving(node: &Node) -> bool {
                    node.exiting || node.children.iter().any(leaving)
                }
                leaving(root)
            }),
            "the scroll is leaving and still drawn"
        );
        deliver(shell, queued, vec![pointer_at(bar, PointerAction::Move, 192.0, 30.0)]);
        assert_eq!(scrolls_of(shell)[0].0, 10.0, "the leaving scroll takes no more of the drag");
    });
}

/// A press on the thumb that dismisses a grabbing popup only dismisses it: no bar drag starts (ADR 0073, ADR 0100,
/// #253).
#[test]
fn a_press_on_the_thumb_that_dismisses_a_popup_starts_no_drag() {
    const DISMISS: &str = r#"import "kachel/shell"

component Bar({output})
  state shown = true
  Column { width = 200px, height = 60px,
    Scroll { width = 200px, height = 40px,
      Box { width = 200px, height = 60px, paint = [Fill(#38bdf8ff)] },
    },
    Box { width = 200px, height = 20px,
      if shown then
        Popup { placement = Below, offset = 0px, on_dismiss = fn() shown = false end,
          Box { width = 80px, height = 20px, paint = [Fill(#f59e0bff)] },
        }
      end
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_movable("scroll-thumb-dismiss", DISMISS, |shell, queued| {
        let bar = shell.render.open[0].id;
        assert_eq!(shell.render.open.len(), 2, "the bar and its popup are open");
        deliver(
            shell,
            queued,
            vec![pointer_at(bar, PointerAction::Down, 192.0, 10.0), pointer_at(bar, PointerAction::Move, 192.0, 16.0)],
        );
        assert_eq!(shell.render.open.len(), 1, "the press dismissed the popup");
        assert_eq!(scrolls_of(shell)[0].0, 0.0, "and started no drag of the bar");
    });
}

/// A bar with a vertical `Scroll` of four 30 px boxes in 40 px: the content is 120 px, so its offset goes from 0 to 80.
/// The root Column gets `first` as its props (an `on_key`, or nothing): without a focus, a key starts at the root, so
/// the keys of the tests below reach it there (#253).
fn key_scroll_program(first: &str) -> String {
    format!(
        r#"import "kachel/shell"

component Bar({{output}})
  Column {{ width = 200px, height = 60px, {first}
    Scroll {{ width = 200px, height = 40px,
      Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] }},
      Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] }},
      Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] }},
      Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] }},
    }},
  }}
end

pub fn main()
  shell.each_output(fn(o) shell.bar({{output = o.name, anchor = Top, height = 60px}}, Bar {{output = o.name}}) end)
end
"#
    )
}

/// A bar with a `Scroll` of 40 px whose first child is a 30 px box, then an inner `Scroll` of 40 px with two 30 px
/// boxes (its content is 60 px, its offset goes from 0 to 20), then two more 30 px boxes. The outer one goes from 0 to
/// 90. The first box of the inner one has `first` as its props and an `on_click`, so Tab focuses it (#253).
fn nested_scroll_program(first: &str) -> String {
    format!(
        r#"import "kachel/shell"

component Bar({{output}})
  Column {{ width = 200px, height = 60px,
    Scroll {{ width = 200px, height = 40px,
      Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] }},
      Scroll {{ width = 200px, height = 40px,
        Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)], on_click = fn() end, {first} }},
        Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] }},
      }},
      Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] }},
      Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] }},
    }},
  }}
end

pub fn main()
  shell.each_output(fn(o) shell.bar({{output = o.name, anchor = Top, height = 60px}}, Bar {{output = o.name}}) end)
end
"#
    )
}

/// The offsets of the `Scroll`s of the shown tree of the first bar, in tree order (#253).
fn offsets_in_order<B: SurfaceBackend>(shell: &Shell<'_, '_, B>) -> Vec<f32> {
    fn walk(node: &Node, out: &mut Vec<f32>) {
        if let (Kind::Scroll { .. }, Some(scroll)) = (&node.data.kind, node.scroll) {
            out.push(scroll.offset);
        }
        for child in &node.children {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(shell.render.open[0].view.root().expect("a frame"), &mut out);
    out
}

/// A key press of the keyboard focus of the first surface, with the modifiers that are set (#253).
fn press_with(shell: &mut Shell<'_, '_, Headless>, name: &str, modifiers: (bool, bool, bool)) {
    let id = shell.render.open[0].id;
    let (ctrl, shift, logo) = modifiers;
    shell.render.key_event(id, KeyPress { name: name.to_string(), ctrl, shift, logo, ..KeyPress::default() });
}

/// Without an `on_key` nothing waits: each arrow key scrolls the `Scroll` at once, by 48 px, and stops at its ends. The
/// render side sends the program nothing (#253, ADR 0100, points 6 and 10).
#[test]
fn the_arrow_keys_scroll_a_line_at_once_and_stop_at_the_ends() {
    with_tab_program(&key_scroll_program(""), |shell| {
        turn(shell);
        shell.render.out.clear();
        press_key(shell, "Down");
        assert_eq!(offsets_in_order(shell), vec![48.0], "Down scrolls 48 px at once");
        press_key(shell, "Down");
        assert_eq!(offsets_in_order(shell), vec![80.0], "the second Down stops at the end, 80 px");
        press_key(shell, "Up");
        assert_eq!(offsets_in_order(shell), vec![32.0], "Up scrolls back by 48 px");
        press_key(shell, "Up");
        press_key(shell, "Up");
        assert_eq!(offsets_in_order(shell), vec![0.0], "Up stops at the start");
        assert!(sent_keys(shell).is_empty(), "no program is asked: nothing waits");
    });
}

/// Page Down and Page Up move by 90 % of the visible part, Home and End go to the ends (#253, ADR 0100, point 6).
#[test]
fn the_page_and_end_keys_scroll_by_the_visible_part_or_to_the_ends() {
    with_tab_program(&key_scroll_program(""), |shell| {
        turn(shell);
        press_key(shell, "Next");
        assert_eq!(offsets_in_order(shell), vec![36.0], "Next scrolls 90 % of the 40 px visible part");
        press_key(shell, "Next");
        press_key(shell, "Next");
        assert_eq!(offsets_in_order(shell), vec![80.0], "Next stops at the end");
        press_key(shell, "Home");
        assert_eq!(offsets_in_order(shell), vec![0.0], "Home goes to the start");
        press_key(shell, "End");
        assert_eq!(offsets_in_order(shell), vec![80.0], "End goes to the end");
        press_key(shell, "Prior");
        assert_eq!(offsets_in_order(shell), vec![44.0], "Prior scrolls back by 36 px");
    });
}

/// The keypad names of the keys scroll like the keys (#253, ADR 0100, point 6).
#[test]
fn the_keypad_names_scroll_like_the_keys() {
    with_tab_program(&key_scroll_program(""), |shell| {
        turn(shell);
        press_key(shell, "KP_Down");
        assert_eq!(offsets_in_order(shell), vec![48.0], "KP_Down scrolls like Down");
        press_key(shell, "KP_Home");
        assert_eq!(offsets_in_order(shell), vec![0.0], "KP_Home goes to the start");
        press_key(shell, "KP_Next");
        assert_eq!(offsets_in_order(shell), vec![36.0], "KP_Next scrolls like Next");
    });
}

/// A key with Ctrl, Alt, Super or Shift scrolls nothing (#253, ADR 0100, point 6).
#[test]
fn a_key_with_a_modifier_scrolls_nothing() {
    with_tab_program(&key_scroll_program(""), |shell| {
        turn(shell);
        press_with(shell, "Down", (true, false, false));
        press_with(shell, "Down", (false, true, false));
        press_with(shell, "Down", (false, false, true));
        assert_eq!(offsets_in_order(shell), vec![0.0], "Ctrl, Shift and Super with Down scroll nothing");
        press_with(shell, "Next", (true, false, false));
        assert_eq!(offsets_in_order(shell), vec![0.0], "Ctrl with Next scrolls nothing");
    });
}

/// Without a focus, the first `Scroll` in tree order that can move that way takes the key: the outer one, as the inner
/// one comes after it (#253, ADR 0100, point 6).
#[test]
fn without_a_focus_the_first_scroll_in_tree_order_takes_the_key() {
    with_tab_program(&nested_scroll_program(""), |shell| {
        turn(shell);
        press_key(shell, "Down");
        assert_eq!(offsets_in_order(shell), vec![48.0, 0.0], "the outer Scroll moves; the inner one stays");
    });
}

/// From a focused node up, the innermost `Scroll` that can still move takes the key; at its end the outer one takes it
/// (#253, ADR 0100, point 6).
#[test]
fn a_focused_node_scrolls_its_innermost_scroll_then_the_outer_one() {
    with_tab_program(&nested_scroll_program(""), |shell| {
        turn(shell);
        press_key(shell, "Tab");
        turn(shell);
        assert!(shell.render.open[0].view.focus().is_some(), "Tab focused the first box of the inner Scroll");
        // The Tab brought the box into view in the outer Scroll (ADR 0100, point 8): the box is 30 px down and
        // ends at 60 px.
        assert_eq!(offsets_in_order(shell), vec![20.0, 0.0], "the Tab scrolled the outer Scroll by 20 px");
        press_key(shell, "Down");
        assert_eq!(offsets_in_order(shell), vec![20.0, 20.0], "the inner Scroll of the focus moves to its end first");
        press_key(shell, "Down");
        // The outer Scroll's limit is its content less its visible part: 130 - 40 = 90 px, so 68 px is not a limit.
        assert_eq!(
            offsets_in_order(shell),
            vec![68.0, 20.0],
            "the inner one is at its end: the outer one moves by 48 px"
        );
    });
}

/// An `on_key` that takes the arrow keeps the scroll still (#253, ADR 0100, point 7).
#[test]
fn an_on_key_that_takes_the_arrow_scrolls_nothing() {
    let first = "on_key = fn(k) if k.name == \"Down\" then true else false end end,";
    with_tab_program(&key_scroll_program(first), |shell| {
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![0.0], "the program took the Down: the Scroll stays");
    });
}

/// An `on_key` that does not take the arrow: the key waits for the answer, and the scroll happens once it is answered,
/// not before (#253, ADR 0100, point 7).
#[test]
fn an_on_key_that_does_not_take_the_arrow_lets_the_scroll_happen_after_its_answer() {
    with_tab_program(&key_scroll_program("on_key = fn(k) false end,"), |shell| {
        turn(shell);
        press_key(shell, "Down");
        assert_eq!(offsets_in_order(shell), vec![0.0], "the Down waits for the program's answer");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![48.0], "the program did not take it: the Scroll moved");
    });
}

/// An `on_key` that panics keeps the scroll where it is (#253, ADR 0100, point 7).
#[test]
fn an_on_key_that_panics_keeps_the_scroll() {
    with_tab_program(&key_scroll_program("on_key = fn(k) panic(\"boom\") end,"), |shell| {
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![0.0], "a handler that panics does not scroll");
    });
}

/// Keys behind a pending key wait in order, as behind a Tab: three keys that an `on_key` does not take scroll in turn
/// (#253, ADR 0100, point 7).
#[test]
fn keys_behind_a_pending_scroll_key_keep_their_order() {
    with_tab_program(&key_scroll_program("on_key = fn(k) false end,"), |shell| {
        turn(shell);
        press_key(shell, "Down");
        press_key(shell, "Down");
        press_key(shell, "Up");
        assert_eq!(offsets_in_order(shell), vec![0.0], "all three wait");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(offsets_in_order(shell), vec![32.0], "48, then 80 at the end, then 32 back");
    });
}

/// A repeat of an arrow key scrolls too; behind an `on_key` that does not take it, a repeat is dropped until the
/// program has answered the one before (#253, ADR 0100, point 6).
#[test]
fn a_repeat_scrolls_and_waits_behind_an_on_key_like_the_first_press() {
    with_tab_program(&key_scroll_program(""), |shell| {
        turn(shell);
        press_repeat(shell, "Down");
        assert_eq!(offsets_in_order(shell), vec![48.0], "a repeat scrolls at once without an on_key");
    });
    with_tab_program(&key_scroll_program("on_key = fn(k) false end,"), |shell| {
        turn(shell);
        press_repeat(shell, "Down");
        press_repeat(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![48.0], "the second repeat was dropped while the first waited");
        press_repeat(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![80.0], "answered: the next repeat goes on");
    });
}

/// The taker is looked up again when the program answers: the inner `Scroll` of the focus is at its end by then, so the
/// outer one takes the key that waited (#253, ADR 0100, point 7).
#[test]
fn the_taker_is_looked_up_again_when_the_answer_comes() {
    with_tab_program(&nested_scroll_program("on_key = fn(k) false end,"), |shell| {
        turn(shell);
        press_key(shell, "Tab");
        turn(shell);
        turn(shell);
        press_key(shell, "Down");
        // The outer Scroll is at 20 px after the Tab: the point (100, 35) is still over the inner one, whose box is
        // at 10 to 40 px.
        let id = shell.render.open[0].id;
        shell.render.scroll_event(id, (100.0, 35.0), (0.0, 100.0));
        assert_eq!(offsets_in_order(shell), vec![20.0, 20.0], "the wheel moved the inner Scroll to its end");
        turn(shell);
        turn(shell);
        assert_eq!(
            offsets_in_order(shell),
            vec![68.0, 20.0],
            "the inner one is at its end when answered: the outer one moves by 48 px, from 20 px to 68 px"
        );
    });
}

/// After a key scrolls, the hover is found again at the pointer's last place (#253, ADR 0100, point 10).
#[test]
fn the_hover_is_found_again_after_a_key_scrolls() {
    with_tab_program(&key_scroll_program(""), |shell| {
        turn(shell);
        let id = shell.render.open[0].id;
        shell.render.pointer_event(id, PointerAction::Move, crate::backend::Button::Left, 100.0, 10.0);
        let before = shell.render.open[0].view.pointer().hovered.clone();
        press_key(shell, "Down");
        let after = shell.render.open[0].view.pointer().hovered.clone();
        assert!(!before.is_empty(), "the pointer is over a box");
        assert_ne!(before, after, "the box under the pointer changed with the scroll");
    });
}

/// A bar whose column takes the keys: Down moves `sel` on, Up back, Right sets `grow` (a spacer of 10 px above the
/// content). Its `Scroll`s are the `content` (#286).
fn in_view_program(content: &str) -> String {
    format!(
        r#"import "kachel/shell"

component Bar({{output}})
  state sel = 0
  state grow = false
  Column {{ width = 200px, height = 60px,
    on_key = fn(k) if k.name == "Down" then sel = sel + 1 end if k.name == "Up" then sel = sel - 1 end if k.name == "Right" then grow = true end true end,
{content}  }}
end

pub fn main()
  shell.each_output(fn(o) shell.bar({{output = o.name, anchor = Top, height = 60px}}, Bar {{output = o.name}}) end)
end
"#
    )
}

/// A box of 200 x 30 px, `in_view` when `cond` holds (#286).
fn view_box_when(cond: &str) -> String {
    format!("Box {{ width = 200px, height = 30px, paint = [Fill(#38bdf8ff)], in_view = {cond} }},\n")
}

/// The identity of the first `Scroll` of the shown tree of the first bar (#286).
fn first_scroll_ident(shell: &Shell<'_, '_, Headless>) -> std::sync::Arc<str> {
    fn find(node: &Node) -> Option<std::sync::Arc<str>> {
        if matches!(node.data.kind, Kind::Scroll { .. }) {
            return Some(std::sync::Arc::clone(&node.ident));
        }
        node.children.iter().find_map(find)
    }
    find(shell.render.open[0].view.root().expect("a frame")).expect("a Scroll")
}

/// An element that becomes `in_view` is scrolled into view by the least way, going down and back up (#286, ADR 0100).
#[test]
fn an_element_that_becomes_in_view_is_scrolled_into_view_going_down_and_back_up() {
    let content = scroll_of(&(0..4).map(|i| view_box_when(&format!("sel == {i}"))).collect::<String>());
    with_tab_program(&in_view_program(&content), |shell| {
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![0.0], "the first box is in view at the start");
        for expected in [20.0, 50.0, 80.0] {
            press_key(shell, "Down");
            turn(shell);
            turn(shell);
            assert_eq!(offsets_in_order(shell), vec![expected], "the box that became in view is shown");
        }
        press_key(shell, "Up");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![60.0], "the box starts at 60 px, above the window at 80 px: 20 px up");
    });
}

/// A `Scroll` moved by hand is not pulled back by a frame in which the `in_view` element is still the same (#286).
#[test]
fn a_scroll_moved_by_hand_is_not_pulled_back_by_an_unrelated_frame() {
    let content = scroll_of(&(0..4).map(|i| view_box_when(&format!("sel == {i}"))).collect::<String>());
    with_tab_program(&in_view_program(&content), |shell| {
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![20.0], "the box became in view");
        let ident = first_scroll_ident(shell);
        shell.render.open[0].view.set_offset(&ident, 0.0);
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![0.0], "the box is still in view: nothing moves it back");
    });
}

/// A `Scroll` moved by hand is not pulled back by the frames of a run elsewhere in the surface, whose nodes are the shown
/// ones moved in place (#286, ADR 0078).
#[test]
fn a_scroll_moved_by_hand_is_not_pulled_back_while_a_run_goes_on() {
    let fading = "Box { width = 10px, height = 10px, opacity = (if grow then 0.5 else 1.0 end) ~ Linear(200ms) },\n";
    let boxes = (0..4).map(|i| view_box_when(&format!("sel == {i}"))).collect::<String>();
    with_tab_program(&in_view_program(&format!("{fading}{}", scroll_of(&boxes))), |shell| {
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![20.0], "the box became in view");
        press_key(shell, "Right");
        turn(shell);
        turn(shell);
        assert!(shell.render.open[0].view.is_running(), "the box fades");
        let ident = first_scroll_ident(shell);
        shell.render.open[0].view.set_offset(&ident, 0.0);
        for _ in 0..3 {
            advance_and_draw(shell, 20);
            assert!(shell.render.open[0].view.is_running(), "the box still fades");
            assert_eq!(offsets_in_order(shell), vec![0.0], "the box is still in view: nothing moves it back");
        }
    });
}

/// An `in_view` element that moves inside its `Scroll` without becoming another is shown again (#286, ADR 0100).
#[test]
fn an_in_view_element_that_moves_in_the_list_is_scrolled_into_view_again() {
    let spacer = "Box { width = 200px, height = if grow then 10px else 0px end },\n";
    let content = scroll_of(&format!(
        "{spacer}{}{}{}{}",
        view_box_when("sel == 0"),
        view_box_when("sel == 1"),
        plain_box(200, 30),
        plain_box(200, 30)
    ));
    with_tab_program(&in_view_program(&content), |shell| {
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![20.0], "the second box is shown");
        press_key(shell, "Right");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![30.0], "the spacer moved the box to 40 px: 10 px more");
    });
}

/// `in_view` scrolls in a panel too, whose surface is drawn as a child of the bar; a `Scroll` moved by hand there stays, also
/// while the panel has a run (#286).
#[test]
fn an_in_view_element_in_a_panel_is_scrolled_into_view() {
    let boxes = scroll_of(&(0..4).map(|i| view_box_when(&format!("sel == {i}"))).collect::<String>());
    let content = format!(
        "Panel {{ position = TopRight, width = 200px, height = 60px, \
         opacity = (if grow then 0.5 else 1.0 end) ~ Linear(200ms),\n{boxes} }},\n"
    );
    with_tab_program(&in_view_program(&content), |shell| {
        let offset = |shell: &Shell<'_, '_, Headless>| {
            *shell.render.open[1].view.offsets().values().next().expect("the Scroll of the panel")
        };
        for _ in 0..3 {
            turn(shell);
        }
        assert_eq!(shell.render.open.len(), 2, "the bar and its panel");
        for expected in [20.0, 50.0] {
            press_key(shell, "Down");
            for _ in 0..3 {
                turn(shell);
            }
            assert_eq!(offset(shell), expected, "the box that became in view is shown");
        }
        press_key(shell, "Right");
        for _ in 0..2 {
            turn(shell);
        }
        let ident = shell.render.open[1].view.offsets().keys().next().expect("the Scroll").clone();
        shell.render.open[1].view.set_offset(&ident, 0.0);
        for _ in 0..3 {
            advance_and_draw(shell, 20);
            assert_eq!(offset(shell), 0.0, "nothing moves it back");
        }
    });
}

/// Two `in_view` elements that become new in one frame: the first in tree order is shown, the other is not (#286).
#[test]
fn of_two_new_in_view_elements_the_first_in_tree_order_is_shown() {
    let content = scroll_of(&format!(
        "{}{}{}{}",
        plain_box(200, 30),
        plain_box(200, 30),
        view_box_when("sel == 2"),
        view_box_when("sel == 2")
    ));
    with_tab_program(&in_view_program(&content), |shell| {
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![50.0], "the box at 60 px is shown; the one at 90 px waits its turn");
    });
}

/// An `in_view` element inside a nested `Scroll` moves both `Scroll`s, innermost first (#286, ADR 0100, point 8).
#[test]
fn an_in_view_element_in_a_nested_scroll_scrolls_both_scrolls() {
    let inner = format!(
        "Scroll {{ width = 200px, height = 40px,\n{}{}{}}},\n",
        plain_box(200, 30),
        view_box_when("sel == 1"),
        plain_box(200, 30)
    );
    let outer = scroll_of(&format!("{}{}{}", plain_box(200, 30), inner, plain_box(200, 30)));
    with_tab_program(&in_view_program(&outer), |shell| {
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![30.0, 20.0], "the inner Scroll moves 20 px, then the outer one 30 px");
    });
}

/// An `in_view` element with no `Scroll` above it scrolls nothing (#286).
#[test]
fn an_in_view_element_without_a_scroll_above_scrolls_nothing() {
    let outside = view_box_when("sel == 1");
    let content = format!("{outside}{}", scroll_of(&plain_box(200, 30).repeat(4)));
    with_tab_program(&in_view_program(&content), |shell| {
        turn(shell);
        press_key(shell, "Down");
        turn(shell);
        turn(shell);
        assert_eq!(offsets_in_order(shell), vec![0.0], "the element is in no Scroll: the Scroll stays");
    });
}

/// A `Scroll` whose content shrinks in the same frame as an `in_view` element moves keeps its offset within the new
/// content (#286, ADR 0100, point 2).
#[test]
fn a_shrinking_content_limits_the_offset_of_an_in_view_move() {
    let spacer = "Box { width = 200px, height = if grow then 0px else 30px end },\n";
    let content =
        scroll_of(&format!("{spacer}{}", (0..4).map(|i| view_box_when(&format!("sel == {i}"))).collect::<String>()));
    with_tab_program(&in_view_program(&content), |shell| {
        turn(shell);
        for _ in 0..3 {
            press_key(shell, "Down");
            turn(shell);
            turn(shell);
        }
        assert_eq!(offsets_in_order(shell), vec![110.0], "the last box ends at 150 px with the spacer");
        press_key(shell, "Right");
        turn(shell);
        turn(shell);
        assert_eq!(
            offsets_in_order(shell),
            vec![80.0],
            "the spacer is gone: the content is 120 px, the offset is at most 80"
        );
    });
}

/// A box of `width` by `height` px with a focus stop (an `on_click`), in a `Scroll`'s children (#253, ADR 0100,
/// point 8).
fn stop_box(width: u32, height: u32) -> String {
    format!("Box {{ width = {width}px, height = {height}px, paint = [Fill(#38bdf8ff)], on_click = fn() end }},\n")
}

/// A box of `width` by `height` px that is no focus stop.
fn plain_box(width: u32, height: u32) -> String {
    format!("Box {{ width = {width}px, height = {height}px, paint = [Fill(#38bdf8ff)] }},\n")
}

/// A vertical `Scroll` of 200 x 40 px with `children`, in a bar (#253).
fn scroll_of(children: &str) -> String {
    format!("Scroll {{ width = 200px, height = 40px,\n{children}}},\n")
}

/// A horizontal `Scroll` of 200 x 40 px with `children`, in a bar (#253).
fn hscroll_of(children: &str) -> String {
    format!("Scroll {{ width = 200px, height = 40px, horizontal = true,\n{children}}},\n")
}

/// A bar whose column holds `content`, and nothing else (#253).
fn focus_program(content: &str) -> String {
    format!(
        r#"import "kachel/shell"

component Bar({{output}})
  Column {{ width = 200px, height = 60px,
{content}  }}
end

pub fn main()
  shell.each_output(fn(o) shell.bar({{output = o.name, anchor = Top, height = 60px}}, Bar {{output = o.name}}) end)
end
"#
    )
}

/// Four stops of 200 x 30 px in a `Scroll`: the content is 120 px, the offset goes to 80 px.
fn four_stops() -> String {
    focus_program(&scroll_of(&stop_box(200, 30).repeat(4)))
}

/// Tab moves the focus into view, forwards and back, and wraps at both ends: each box is shown from the least way
/// (#253, ADR 0100, point 8).
#[test]
fn a_tab_moves_the_focus_into_view_forwards_and_backwards_and_wraps() {
    with_tab_program(&four_stops(), |shell| {
        turn(shell);
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![0.0], "the first box is in view");
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![20.0], "the second box ends at 60 px: the way is 20 px");
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![50.0], "the third box ends at 90 px: the way is 30 px more");
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![80.0], "the last box is shown at the end of the content");
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![0.0], "Tab from the last stop wraps to the first, which is shown");
        press_with(shell, "Tab", (false, true, false));
        assert_eq!(offsets_in_order(shell), vec![80.0], "Shift+Tab from the first stop wraps to the last one");
    });
}

/// A Tab into a nested area scrolls both `Scroll`s, the innermost first, and the outer one counts with the place the
/// node has after the inner one moved (#253, ADR 0100, point 8).
#[test]
fn a_tab_scrolls_every_scroll_above_the_focus_innermost_first() {
    let inner = scroll_of(&format!("{}{}{}", plain_box(200, 30), plain_box(200, 30), stop_box(200, 30)));
    let outer = scroll_of(&format!("{}{}{}", plain_box(200, 30), inner, plain_box(200, 30)));
    with_tab_program(&focus_program(&outer), |shell| {
        turn(shell);
        press_key(shell, "Tab");
        assert_eq!(
            offsets_in_order(shell),
            vec![30.0, 50.0],
            "the inner Scroll moves its last box to its end (50 px), then the outer one shows the box (30 px)"
        );
    });
}

/// A Tab into a horizontal `Scroll` moves it along its width (#253, ADR 0100, point 8).
#[test]
fn a_tab_moves_a_horizontal_scroll_along_its_width() {
    let boxes = (0..4).map(|_| stop_box(60, 30)).collect::<String>();
    with_tab_program(&focus_program(&hscroll_of(&boxes)), |shell| {
        turn(shell);
        for _ in 0..3 {
            press_key(shell, "Tab");
        }
        assert_eq!(offsets_in_order(shell), vec![0.0], "the first three boxes are in view");
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![40.0], "the fourth box ends at 240 px: the way is 40 px");
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![0.0], "the wrap shows the first box again");
    });
}

/// A box longer than the visible part is shown from its start (#253, ADR 0100, point 8).
#[test]
fn a_box_longer_than_the_visible_part_is_shown_from_its_start() {
    let children = format!("{}{}{}", plain_box(200, 30), stop_box(200, 60), plain_box(200, 30));
    with_tab_program(&focus_program(&scroll_of(&children)), |shell| {
        turn(shell);
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![30.0], "the box of 60 px starts at the top of the 40 px part");
    });
}

/// A box that is already whole in view moves nothing, and the reply names no scroll (#253, ADR 0100, point 8).
#[test]
fn a_box_already_in_view_moves_nothing() {
    let children = format!("{}{}{}", plain_box(200, 30), stop_box(200, 30), stop_box(200, 30));
    with_tab_program(&focus_program(&scroll_of(&children)), |shell| {
        turn(shell);
        let id = shell.render.open[0].id;
        shell.render.scroll_event(id, (100.0, 20.0), (0.0, 20.0));
        assert_eq!(offsets_in_order(shell), vec![20.0]);
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![20.0], "the second box is whole at 10 to 40 px: nothing moves");
        // The inspector's `key` reports the Scroll that the Tab moved: the third box ends at 90 px, so the offset
        // is 50 px.
        let name = shell.render.open[0].name.clone();
        let done = shell
            .render
            .input(&name, crate::message::Input::Key(KeyPress { name: "Tab".into(), ..KeyPress::default() }));
        assert_eq!(
            done.expect("the key").scrolled.map(|(_, offset)| offset),
            Some(50.0),
            "the reply names the moved Scroll"
        );
    });
}

/// A click that sets the focus scrolls nothing (#253, ADR 0100, point 8).
#[test]
fn a_click_that_sets_the_focus_scrolls_nothing() {
    with_tab_program(&four_stops(), |shell| {
        turn(shell);
        let id = shell.render.open[0].id;
        shell.render.scroll_event(id, (100.0, 20.0), (0.0, 20.0));
        let name = shell.render.open[0].name.clone();
        let click = crate::message::Input::Click(crate::message::Point::At(100.0, 5.0), crate::backend::Button::Left);
        shell.render.input(&name, click).expect("the click");
        assert!(shell.render.open[0].view.focus().is_some(), "the click focused the box under the pointer");
        assert_eq!(offsets_in_order(shell), vec![20.0], "the box is cut off, and the click does not scroll it");
    });
}

/// A Tab that waits for an `on_key` scrolls once the program has answered it and did not take it (#253, ADR 0100,
/// point 8).
#[test]
fn a_tab_that_waits_for_an_on_key_scrolls_after_the_answer() {
    // The first box has an `on_key` that takes no key: a Tab from it waits, and the second box is the next
    // stop.
    let first = stop_box(200, 30).replace("on_click", "on_key = fn(k) false end, on_click");
    let children = format!("{first}{}{}", stop_box(200, 30), plain_box(200, 30));
    with_tab_program(&focus_program(&scroll_of(&children)), |shell| {
        turn(shell);
        press_key(shell, "Tab");
        press_key(shell, "Tab");
        assert_eq!(offsets_in_order(shell), vec![0.0], "the Tab from the first box waits for the program");
        for _ in 0..4 {
            turn(shell);
        }
        assert_eq!(offsets_in_order(shell), vec![20.0], "the program did not take the Tab: the box is shown");
    });
}

/// After a Tab scrolls, the hover is found again at the pointer's last place (#253, ADR 0100, point 10).
#[test]
fn the_hover_is_found_again_after_a_tab_scrolls() {
    with_tab_program(&four_stops(), |shell| {
        turn(shell);
        let id = shell.render.open[0].id;
        shell.render.pointer_event(id, PointerAction::Move, crate::backend::Button::Left, 100.0, 10.0);
        press_key(shell, "Tab");
        let before = shell.render.open[0].view.pointer().hovered.clone();
        press_key(shell, "Tab");
        let after = shell.render.open[0].view.pointer().hovered.clone();
        assert!(!before.is_empty(), "the pointer is over a box");
        assert_ne!(before, after, "the box under the pointer changed with the scroll");
    });
}

/// With an `on_key` in the way and no `Scroll` that can take an arrow, nothing waits (#253, ADR 0100, point 7).
#[test]
fn an_on_key_without_a_scroll_that_can_move_makes_nothing_wait() {
    with_tab_program(&tab_program(false), |shell| {
        turn(shell);
        press_key(shell, "Down");
        assert!(shell.render.open[0].pending.is_none(), "no Scroll takes the arrow: nothing waits for the program");
    });
}

/// Alt with an arrow scrolls nothing (#253, ADR 0100, point 6).
#[test]
fn alt_with_an_arrow_scrolls_nothing() {
    with_tab_program(&four_stops(), |shell| {
        turn(shell);
        let id = shell.render.open[0].id;
        shell.render.key_event(id, KeyPress { name: "Down".into(), alt: true, ..KeyPress::default() });
        assert_eq!(offsets_in_order(shell), vec![0.0], "Alt is not a scroll key");
    });
}

/// Left and Right scroll a horizontal `Scroll` without a focus (#253, ADR 0100, point 6).
#[test]
fn left_and_right_scroll_a_horizontal_scroll_without_a_focus() {
    let boxes = (0..4).map(|_| plain_box(60, 30)).collect::<String>();
    with_tab_program(&focus_program(&hscroll_of(&boxes)), |shell| {
        turn(shell);
        press_key(shell, "Right");
        assert_eq!(offsets_in_order(shell), vec![40.0], "Right goes to the end of the 40 px");
        press_key(shell, "Left");
        assert_eq!(offsets_in_order(shell), vec![0.0], "Left goes back by a line of 48 px, to the start");
    });
}

/// The hover rests while a key scrolls during a drag of a node (#253, ADR 0100, point 10).
#[test]
fn the_hover_rests_when_a_key_scrolls_during_a_drag() {
    let dragged = "Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)], on_drag = fn(d) end },\n";
    let children = format!("{dragged}{}{}{}", plain_box(200, 30), plain_box(200, 30), plain_box(200, 30));
    with_tab_program(&focus_program(&scroll_of(&children)), |shell| {
        turn(shell);
        let id = shell.render.open[0].id;
        shell.render.pointer_event(id, PointerAction::Move, crate::backend::Button::Left, 100.0, 10.0);
        shell.render.pointer_event(id, PointerAction::Down, crate::backend::Button::Left, 100.0, 10.0);
        shell.render.pointer_event(id, PointerAction::Move, crate::backend::Button::Left, 100.0, 20.0);
        let before = shell.render.open[0].view.pointer().hovered.clone();
        press_key(shell, "Down");
        assert_eq!(offsets_in_order(shell), vec![48.0], "the key scrolls during the drag");
        let after = shell.render.open[0].view.pointer().hovered.clone();
        assert_eq!(before, after, "the hover rests while the node is dragged");
    });
}

/// A bar with a box of 30 px that is a stop with an `on_key`, which is the focus after a click on it, and a `Scroll`
/// of four boxes around it. The first box's `on_key` sets `gone` on `Down` and takes nothing, so the `Scroll` leaves
/// the tree when the program answers. The `Column` takes `a` and sets `seen` (#253, ADR 0100, point 7).
fn gone_taker_program() -> String {
    r#"import "kachel/shell"

component Bar({output})
  state gone = false
  state seen = "none"
  Column { width = 200px, height = 60px,
    on_key = fn(k)
      if k.name == "a" then
        seen = "a-ran"
        true
      else
        false
      end
    end,
    if not gone then
      Scroll { width = 200px, height = 40px,
        Box { id = "first", width = 200px, height = 30px, paint = [Fill(#38bdf8ff)], on_click = fn() end,
          on_key = fn(k)
            if k.name == "Down" then
              gone = true
            end
            false
          end },
        Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
        Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
        Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
      },
    end,
    Text { text = seen },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#
    .to_string()
}

/// The taker is gone when the program answers a key: the `Scroll` left the tree, so nothing moves and nothing
/// panics. The `a` that waited behind the `Down` still runs, on the tree that is shown then (#253, ADR 0100,
/// points 6 and 7).
#[test]
fn the_taker_gone_when_the_answer_comes_moves_nothing_and_the_waiting_key_runs() {
    with_tab_program(&gone_taker_program(), |shell| {
        turn(shell);
        let name = shell.render.open[0].name.clone();
        let click = crate::message::Input::Click(
            crate::message::Point::Node("#first".to_string()),
            crate::backend::Button::Left,
        );
        shell.render.input(&name, click).expect("the click focuses the first box");
        press_key(shell, "Down");
        press_key(shell, "a");
        assert_eq!(offsets_in_order(shell), vec![0.0], "the Down waits for the program: nothing has moved yet");
        for _ in 0..4 {
            turn(shell);
        }
        assert!(offsets_in_order(shell).is_empty(), "the Scroll is gone when the program answers");
        let texts = texts(shell.render.open[0].view.root().expect("a frame"));
        assert!(texts.iter().any(|t| t == "a-ran"), "the `a` that waited behind the Down ran: {texts:?}");
    });
}

/// A `Scroll` that is leaving takes no key: its ghost keeps its offset, and nothing is asked of the program (#253,
/// ADR 0100, point 6). The ghost is shown in the tree with `exiting` set while it fades.
#[test]
fn a_leaving_scroll_takes_no_key() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state open = true
  Column { width = 200px, height = 60px,
    Text { text = "toggle", on_click = fn() open = not open end },
    if open then
      Scroll { id = "leaving", width = 200px, height = 40px, opacity = 1.0 ~ Ease(200ms), exiting = { opacity = 0.0 },
        Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
        Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
        Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
        Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_tab_program(program, |shell| {
        turn(shell);
        let id = shell.render.open[0].id;
        let at = {
            let root = shell.render.open[0].view.root().expect("a frame");
            let scroll = node_with_ident(root, "leaving").expect("the Scroll");
            (scroll.painted.x + 10.0, scroll.painted.y + 10.0)
        };
        shell.render.scroll_event(id, at, (0.0, 20.0));
        assert_eq!(offsets_in_order(shell), vec![20.0], "the wheel moves the Scroll to 20 px");
        click_toggle(shell);
        let root = shell.render.open[0].view.root().expect("a frame");
        let ghost = node_with_ident(root, "leaving").expect("the Scroll is still there while it fades");
        assert!(ghost.exiting, "the Scroll is leaving: it is a ghost");
        assert_eq!(offsets_in_order(shell), vec![20.0], "the ghost keeps its offset");
        press_key(shell, "Down");
        assert_eq!(offsets_in_order(shell), vec![20.0], "the leaving Scroll takes no key: its offset is unchanged");
        assert!(sent_keys(shell).is_empty(), "no program is asked: the key is not taken by any node");
    });
}

/// The node with the `id` `id` in `node`, leaving ones included.
fn node_with_ident<'n>(node: &'n Node, id: &str) -> Option<&'n Node> {
    if crate::node_id(node).as_deref() == Some(id) {
        return Some(node);
    }
    node.children.iter().find_map(|child| node_with_ident(child, id))
}

/// The `TextField` of the test programs (ADR 0101, #254) and its two Texts, `seen` and `log`, for the children of a
/// container. `on_change` appends the text it gets to `log` and runs `change`; `on_submit` appends the submitted text
/// to `log` and empties `seen`.
fn field_nodes(change: &str) -> String {
    r#"TextField { id = "field", text = seen,
      on_change = fn(t)
        log = "{log}{t}|"
        @CHANGE@
      end,
      on_submit = fn(t)
        log = "{log}submit:{t}|"
        seen = ""
      end },
    Text { text = seen },
    Text { text = log },"#
        .replace("@CHANGE@", change)
}

/// A bar with the field of `field_nodes` in a Column. `seen` and `log` are the two Texts of the bar, in that order.
fn field_program(change: &str) -> String {
    r#"import "kachel/shell"
import "std/str"

component Bar({output})
  state seen = ""
  state log = ""
  Column {
    @NODES@
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#
    .replace("@NODES@", &field_nodes(change))
}

/// The field of `field_nodes` in a window that the shell opens (#260). The state is in the component of the window.
const WINDOW_FIELD: &str = r#"import "kachel/shell"
import "std/str"

component Bar({output})
  Row { Text { text = "bar" } }
end

component Editor()
  state seen = ""
  state log = ""
  Window { title = "Editor", width = 300px, height = 200px, on_close = fn() end,
    @NODES@
  }
end

pub fn main()
  shell.window(Editor {})
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The field of `field_nodes` in a panel of the bar, which takes the keys on demand (#260).
const PANEL_FIELD: &str = r#"import "kachel/shell"
import "std/str"

component Bar({output})
  state seen = ""
  state log = ""
  Row {
    Panel { position = TopRight, keyboard = OnDemand, width = 300px, height = 200px,
      @NODES@
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The field of `field_nodes` in a popup of the bar, which is open from the start (#260).
const POPUP_FIELD: &str = r#"import "kachel/shell"
import "std/str"

component Bar({output})
  state seen = ""
  state log = ""
  Row {
    Popup { placement = Below, width = 300px, height = 200px,
      @NODES@
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// `field_program` with its field in a child surface: `kind` is `Window`, `Panel` or `Popup` (#260).
fn child_field_program(kind: &str, change: &str) -> String {
    let program = match kind {
        "Window" => WINDOW_FIELD,
        "Panel" => PANEL_FIELD,
        _ => POPUP_FIELD,
    };
    program.replace("@NODES@", &field_nodes(change))
}

/// The index of the first child surface (window, panel or popup) of the shell (#260).
fn child_at(shell: &Shell<'_, '_, Headless>) -> usize {
    shell.render.open.iter().position(|open| open.kind.child().is_some()).expect("a child surface is open")
}

/// The upper-casing program: each edit is answered with its upper case.
fn upper_program() -> String {
    field_program("seen = str.upper(t)")
}

/// The text of the focused `TextField` of the surface `at` as the render side shows it.
fn field_text(shell: &Shell<'_, '_, Headless>, at: usize) -> String {
    let view = &shell.render.open[at].view;
    let ident = view.focus().expect("a field has the focus");
    view.field(ident).expect("the focused field has a state").text.to_string()
}

/// The two Texts of the surface `at`: what the program shows as `seen`, and the `log` of what its handlers got.
fn seen_and_log(shell: &Shell<'_, '_, Headless>, at: usize) -> (String, String) {
    let texts = texts(shell.render.open[at].view.root().expect("a frame"));
    (texts[0].clone(), texts[1].clone())
}

/// The focus goes to the field of the surface `at`: a Tab that no `on_key` takes moves it to the first stop, the field.
fn focus_field(shell: &mut Shell<'_, '_, Headless>, at: usize) {
    turn(shell);
    press_key_on(shell, at, "Tab");
    turn(shell);
    assert!(shell.render.open[at].view.focus().is_some(), "the Tab focused the field");
}

/// A letter typed into the focused field of the surface `at`: the key carries its text, as the keyboard gives it.
fn type_letter(shell: &mut Shell<'_, '_, Headless>, at: usize, letter: &str) {
    let id = shell.render.open[at].id;
    shell.render.key_event(id, KeyPress { name: letter.to_string(), text: letter.to_string(), ..KeyPress::default() });
}

/// Letters pressed without a turn between them: each edit waits for the answer of the one before, and the text shown
/// before an answer is the edited one (ADR 0101, point 5).
#[test]
fn letters_pressed_in_a_row_each_go_to_the_text_the_program_made_of_the_one_before() {
    with_tab_program(&upper_program(), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        type_letter(shell, 0, "b");
        type_letter(shell, 0, "c");
        assert_eq!(field_text(shell, 0), "a", "the edited text is shown before the answer; the letters behind wait");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "ABC", "the program's text is shown after the answers");
        assert_eq!(seen_and_log(shell, 0), ("ABC".into(), "a|Ab|ABc|".into()), "each text went to on_change, in order");
    });
}

/// A letter or a key of a child surface in a row: a single character is typed, another name is pressed (#260).
fn press_in_field(shell: &mut Shell<'_, '_, Headless>, at: usize, key: &str) {
    if key.chars().count() == 1 {
        type_letter(shell, at, key);
    } else {
        press_key_on(shell, at, key);
    }
}

/// Letters pressed without a turn between them in a window, a panel and a popup: each edit goes to the text the program
/// made of the one before, as in the bar. The child surface shows the newest tree of its bar, not its last frame
/// (#260).
#[test]
fn letters_in_a_child_surface_go_to_the_text_the_program_made_of_the_one_before() {
    for kind in ["Window", "Panel", "Popup"] {
        with_tab_program(&child_field_program(kind, "seen = str.upper(t)"), |shell| {
            let at = child_at(shell);
            focus_field(shell, at);
            type_letter(shell, at, "a");
            type_letter(shell, at, "b");
            type_letter(shell, at, "c");
            for _ in 0..6 {
                turn(shell);
            }
            assert_eq!(field_text(shell, at), "ABC", "{kind}: the program's text is shown after the answers");
            assert_eq!(
                seen_and_log(shell, at),
                ("ABC".into(), "a|Ab|ABc|".into()),
                "{kind}: each text went to on_change"
            );
        });
    }
}

/// A program that limits the text to two letters, in a window: the third letter is refused, and the field shows the
/// text of the program (#260).
#[test]
fn a_limited_text_in_a_window_is_shown_as_the_program_has_it() {
    with_tab_program(&child_field_program("Window", "if str.len(t) <= 2 then seen = t end"), |shell| {
        let at = child_at(shell);
        focus_field(shell, at);
        type_letter(shell, at, "a");
        type_letter(shell, at, "b");
        type_letter(shell, at, "c");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, at), "ab", "the refused letter is gone from the field");
        assert_eq!(seen_and_log(shell, at), ("ab".into(), "a|ab|abc|".into()));
    });
}

/// A program in a window that ignores the change: its text stays empty, so the second letter goes to an empty text and
/// the field shows the empty text of the program (#260).
#[test]
fn a_change_the_program_ignores_in_a_window_leaves_the_field_with_the_program_text() {
    with_tab_program(&child_field_program("Window", ""), |shell| {
        let at = child_at(shell);
        focus_field(shell, at);
        type_letter(shell, at, "a");
        type_letter(shell, at, "b");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, at), "");
        assert_eq!(seen_and_log(shell, at), (String::new(), "a|b|".into()));
    });
}

/// A program in a window that sets another text for every change: each letter goes to the text the program set before
/// it, and the field shows the program's text (#260).
#[test]
fn a_program_text_other_than_the_typed_one_in_a_window_is_the_one_shown() {
    with_tab_program(&child_field_program("Window", "seen = \"x\""), |shell| {
        let at = child_at(shell);
        focus_field(shell, at);
        type_letter(shell, at, "a");
        type_letter(shell, at, "b");
        type_letter(shell, at, "c");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, at), "x", "the program's text is shown");
        assert_eq!(seen_and_log(shell, at), ("x".into(), "a|xb|xc|".into()), "b and c go to the text of the program");
    });
}

/// Letters mixed with BackSpace and Left in a row, in a window, give the same text and log as the same keys with a turn
/// between each (#260, ADR 0101, point 5).
#[test]
fn letters_mixed_with_backspace_and_left_in_a_window_match_the_same_keys_with_turns() {
    let keys = ["a", "b", "BackSpace", "c", "Left", "d"];
    let mut results = Vec::new();
    for with_turns in [false, true] {
        with_tab_program(&child_field_program("Window", "seen = str.upper(t)"), |shell| {
            let at = child_at(shell);
            focus_field(shell, at);
            for key in keys {
                if with_turns {
                    turn(shell);
                }
                press_in_field(shell, at, key);
            }
            for _ in 0..8 {
                turn(shell);
            }
            results.push((field_text(shell, at), seen_and_log(shell, at)));
        });
    }
    // a: "A"; b: "AB"; BackSpace: "A"; c: "AC"; Left moves the cursor before the C; d: "ADC".
    let expected = ("ADC".to_string(), ("ADC".to_string(), "a|Ab|A|Ac|AdC|".to_string()));
    assert_eq!(results[0], expected, "without turns");
    assert_eq!(results[1], expected, "with turns");
}

/// A program that limits the text to two letters: the third letter is refused, and the field shows the program's text.
#[test]
fn a_limited_text_is_shown_as_the_program_has_it() {
    with_tab_program(&field_program("if str.len(t) <= 2 then seen = t end"), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        type_letter(shell, 0, "b");
        type_letter(shell, 0, "c");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "ab", "the refused letter is gone from the field");
        assert_eq!(seen_and_log(shell, 0), ("ab".into(), "a|ab|abc|".into()));
    });
}

/// A program that ignores the change: its text stays empty, and the field shows that text after the answer.
#[test]
fn a_change_the_program_ignores_leaves_the_field_with_the_program_text() {
    with_tab_program(&field_program(""), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        type_letter(shell, 0, "b");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "");
        assert_eq!(
            seen_and_log(shell, 0),
            (String::new(), "a|b|".into()),
            "the second letter goes to the program's empty text"
        );
    });
}

/// BackSpace behind a pending letter removes the letter the program has made of it (ADR 0101, point 5).
#[test]
fn backspace_behind_a_pending_letter_removes_it_from_the_answered_text() {
    with_tab_program(&upper_program(), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        press_key(shell, "BackSpace");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "");
        assert_eq!(seen_and_log(shell, 0), (String::new(), "a||".into()));
    });
}

/// Return behind a letter submits the text with the letter in it; a handler that empties the text lets the next letter
/// start a new one (ADR 0101, point 5).
#[test]
fn return_behind_a_letter_submits_it_and_the_next_letter_starts_again() {
    with_tab_program(&upper_program(), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        press_key(shell, "Return");
        type_letter(shell, 0, "b");
        for _ in 0..8 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "B");
        assert_eq!(seen_and_log(shell, 0), ("B".into(), "a|submit:A|b|".into()));
    });
}

/// A repeat of a key is dropped while an edit is pending; a press of the same key is not (ADR 0101, point 5).
#[test]
fn a_repeat_is_dropped_while_an_edit_is_pending_and_a_press_is_not() {
    with_tab_program(&upper_program(), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        press_repeat(shell, "BackSpace");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(seen_and_log(shell, 0), ("A".into(), "a|".into()), "the repeat did nothing");
        press_key(shell, "BackSpace");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(seen_and_log(shell, 0), (String::new(), "a||".into()), "the press removed the letter");
    });
}

/// A panic in `on_change` counts as the answer: the field shows the program's text, and the key after it works.
#[test]
fn a_panic_in_on_change_is_an_answer_and_the_next_key_works() {
    with_tab_program(&field_program("if t == \"a\" then panic(\"boom\") end"), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        for _ in 0..4 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "", "the panic left the program's text");
        type_letter(shell, 0, "b");
        for _ in 0..4 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "");
        assert_eq!(seen_and_log(shell, 0).1, "b|", "the key after the panic reached on_change");
    });
}

/// A space is typed into the field, it is not a click (ADR 0101, point 6). The inspector's `key` gives no text with a
/// space, so the keyboard press is sent here.
#[test]
fn a_space_is_typed_into_the_field_and_is_not_a_click() {
    with_tab_program(&upper_program(), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        let id = shell.render.open[0].id;
        shell.render.key_event(id, KeyPress { name: "space".into(), text: " ".into(), ..KeyPress::default() });
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "A ");
        assert_eq!(seen_and_log(shell, 0), ("A ".into(), "a|A |".into()));
    });
}

/// Ctrl+A selects the whole text of the focused field, and a letter typed then replaces that selection with one
/// `on_change` of the whole new text (ADR 0101, #255, points 2 and 3).
#[test]
fn a_letter_typed_over_a_selection_replaces_it_in_one_change() {
    with_tab_program(&upper_program(), |shell| {
        focus_field(shell, 0);
        type_letter(shell, 0, "a");
        type_letter(shell, 0, "b");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "AB");
        let id = shell.render.open[0].id;
        shell.render.key_event(id, KeyPress { name: "a".into(), text: "a".into(), ctrl: true, ..KeyPress::default() });
        turn(shell);
        assert_eq!(focused_selection(shell), Some(0..2), "Ctrl+A selects the whole text");
        type_letter(shell, 0, "c");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "C", "the letter replaces the selection");
        assert_eq!(focused_selection(shell), None, "nothing is selected after the letter");
        assert_eq!(seen_and_log(shell, 0), ("C".into(), "a|Ab|c|".into()), "one change, of the whole new text");
    });
}

/// The selection of the focused field of the first surface, as the render side keeps it (#255).
fn focused_selection(shell: &Shell<'_, '_, Headless>) -> Option<std::ops::Range<usize>> {
    let view = &shell.render.open[0].view;
    let ident = view.focus().expect("a field has the focus");
    view.field(ident).expect("the focused field has a state").selection()
}

/// The node with the identity `ident` in `node`, leaving ones included (the identity the focus holds).
fn node_by_ident<'n>(node: &'n Node, ident: &str) -> Option<&'n Node> {
    if &*node.ident == ident {
        return Some(node);
    }
    node.children.iter().find_map(|child| node_by_ident(child, ident))
}

/// The program id of the focused node of the first surface, if the focus is on a node with an id (#254).
fn focused_id<B: SurfaceBackend>(shell: &Shell<'_, '_, B>) -> Option<String> {
    let view = &shell.render.open[0].view;
    let focus = view.focus()?;
    node_by_ident(view.root()?, focus).and_then(crate::node_id)
}

/// The painted box of the node with the program id `id` in the first surface.
fn painted_of(shell: &Shell<'_, '_, Headless>, id: &str) -> Bounds {
    node_with_ident(shell.render.open[0].view.root().expect("a frame"), id).expect("the node is shown").painted
}

/// A pointer action of the pointer on the first surface at (x, y), through the render side (`pointer_event`).
fn pointer_on_first(shell: &mut Shell<'_, '_, Headless>, action: PointerAction, x: f32, y: f32) {
    let id = shell.render.open[0].id;
    shell.render.pointer_event(id, action, crate::backend::Button::Left, x, y);
}

/// The cursor of the focused field of the first surface.
fn focused_cursor(shell: &Shell<'_, '_, Headless>) -> usize {
    let view = &shell.render.open[0].view;
    let ident = view.focus().expect("a field has the focus");
    view.field(ident).expect("the focused field has a state").cursor
}

/// A press places the cursor at the place of the press and focuses the field before the release; the release where the
/// press was keeps it; a letter typed after goes in at the cursor (ADR 0101, #254).
#[test]
fn a_press_focuses_the_field_and_places_the_cursor_before_the_release() {
    with_tab_program(&upper_program(), |shell| {
        turn(shell);
        let field = painted_of(shell, "field");
        let (x, y) = (field.x + 1.0, field.y + field.h / 2.0);
        pointer_on_first(shell, PointerAction::Down, x, y);
        assert_eq!(focused_id(shell).as_deref(), Some("field"), "the press focuses the field");
        assert_eq!(focused_cursor(shell), 0, "the press at the start puts the cursor there, before the release");
        pointer_on_first(shell, PointerAction::Up, x, y);
        assert_eq!(focused_id(shell).as_deref(), Some("field"), "the release where the press was keeps the focus");
        type_letter(shell, 0, "a");
        type_letter(shell, 0, "b");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "AB", "the letters go in at the cursor, which the press placed");
        assert_eq!(seen_and_log(shell, 0), ("AB".into(), "a|Ab|".into()), "each text went to on_change, in order");
    });
}

/// A release beside the field, after a press in it, keeps the focus: the field gets it at the press (ADR 0101, #254).
#[test]
fn a_release_beside_the_field_keeps_its_focus() {
    with_tab_program(&upper_program(), |shell| {
        turn(shell);
        let field = painted_of(shell, "field");
        pointer_on_first(shell, PointerAction::Down, field.x + 1.0, field.y + 1.0);
        pointer_on_first(shell, PointerAction::Up, field.x + field.w + 40.0, field.y + field.h + 10.0);
        turn(shell);
        assert_eq!(focused_id(shell).as_deref(), Some("field"), "a release outside the field keeps the focus");
    });
}

/// The program of the mouse tests (ADR 0101, #255): a field in a Box 120 px wide, with a text wider than the box. The
/// Box takes Escape and hides the field, which ends a drag on the field.
const SELECT_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state seen = "one two three four five six seven"
  state show = true
  state log = ""
  Column {
    Box { id = "frame", width = 120px, height = 40px,
      on_key = fn(k)
        if k.name == "Escape" then
          show = false
          true
        else
          false
        end
      end,
      if show then
        TextField { id = "field", text = seen,
          on_change = fn(t)
            log = "{log}{t}|"
            seen = t
          end }
      end },
    Text { text = log },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The text of `SELECT_PROGRAM`, which is 33 bytes long.
const SEVEN_WORDS: usize = 33;

/// The anchor, the cursor and the selection of the focused field of the first surface.
fn field_state(shell: &Shell<'_, '_, Headless>) -> (usize, usize, Option<std::ops::Range<usize>>) {
    let view = &shell.render.open[0].view;
    let ident = view.focus().expect("a field has the focus");
    let field = view.field(ident).expect("the focused field has a state");
    (field.anchor, field.cursor, field.selection())
}

/// The height of the middle of the field, and its left and right ends, a little inside the box.
fn field_ends(shell: &Shell<'_, '_, Headless>) -> (f32, f32, f32) {
    let field = painted_of(shell, "field");
    (field.y + field.h / 2.0, field.x + 2.0, field.x + field.w - 4.0)
}

/// A press on the field and a drag to its right select the text from the press to the pointer; a drag from the right to
/// the left selects backwards (ADR 0101, #255, point 5). The anchor stays where the press was.
#[test]
fn a_drag_to_the_right_and_one_to_the_left_select_between_press_and_pointer() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, right) = field_ends(shell);
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Move, right, y);
        let (anchor, cursor, selection) = field_state(shell);
        assert_eq!(anchor, 0, "the anchor stays where the press was");
        assert!(cursor > 0, "the cursor moved to the right, to the pointer");
        assert_eq!(selection, Some(0..cursor), "the text from the press to the pointer is selected");
        pointer_on_first(shell, PointerAction::Up, right, y);
        pointer_on_first(shell, PointerAction::Down, right, y);
        assert_eq!(field_state(shell), (cursor, cursor, None), "a press on the right places the cursor there");
        pointer_on_first(shell, PointerAction::Move, left, y);
        assert_eq!(field_state(shell), (cursor, 0, Some(0..cursor)), "a drag to the left selects backwards");
    });
}

/// A drag beyond both ends of the field stops at the start and at the end of the text (ADR 0101, #255, point 5).
#[test]
fn a_drag_beyond_both_ends_stops_at_the_start_and_the_end_of_the_text() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let field = painted_of(shell, "field");
        let (x, y) = (field.x + field.w / 2.0, field.y + field.h / 2.0);
        pointer_on_first(shell, PointerAction::Down, x, y);
        let (anchor, middle, _) = field_state(shell);
        pointer_on_first(shell, PointerAction::Move, field.x - 300.0, y);
        assert_eq!(field_state(shell), (anchor, 0, Some(0..anchor)), "left of the box is the start of the text");
        pointer_on_first(shell, PointerAction::Move, field.x + field.w + 300.0, y);
        assert_eq!(
            field_state(shell),
            (anchor, SEVEN_WORDS, Some(anchor..SEVEN_WORDS)),
            "right of the box is the end of the text, and the press at {middle} stays the anchor"
        );
    });
}

/// A drag that reaches past the box shifts the text, so that the cursor stays visible (ADR 0101, #255, point 5).
#[test]
fn a_long_text_shifts_while_dragged_so_that_the_cursor_stays_visible() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, _) = field_ends(shell);
        let field = painted_of(shell, "field");
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Move, field.x + field.w + 300.0, y);
        turn(shell);
        assert_eq!(field_state(shell).1, SEVEN_WORDS, "the drag reaches the end of the text");
        let view = &shell.render.open[0].view;
        let ident = view.focus().expect("a field has the focus");
        assert!(view.field(ident).expect("a state").offset != 0.0, "the text shifted to show the cursor at its end");
    });
}

/// A release ends the drag: a move after it changes nothing (ADR 0101, #255, point 5).
#[test]
fn up_ends_the_drag_and_a_later_move_changes_nothing() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, right) = field_ends(shell);
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Move, right, y);
        let (_, cursor, _) = field_state(shell);
        pointer_on_first(shell, PointerAction::Up, right, y);
        pointer_on_first(shell, PointerAction::Move, left, y);
        assert_eq!(field_state(shell), (0, cursor, Some(0..cursor)), "the move after the release changes nothing");
    });
}

/// A leave ends the drag, as the release does: the pointer is lost, and a move that comes back changes nothing.
#[test]
fn leave_ends_the_drag_and_a_later_move_changes_nothing() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, right) = field_ends(shell);
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Move, right, y);
        let (_, cursor, _) = field_state(shell);
        pointer_on_first(shell, PointerAction::Leave, 0.0, 0.0);
        pointer_on_first(shell, PointerAction::Move, left, y);
        assert_eq!(field_state(shell), (0, cursor, Some(0..cursor)), "the move after the leave changes nothing");
        assert!(shell.render.open[0].field_drag.is_none(), "the leave ended the drag");
    });
}

/// A field that leaves the tree during a drag ends the drag (ADR 0101, #255, point 5): the Box hides it on Escape.
#[test]
fn a_field_removed_during_the_drag_ends_it() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, right) = field_ends(shell);
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Move, right, y);
        assert!(shell.render.open[0].field_drag.is_some(), "the press on the field started a drag of it");
        press_key(shell, "Escape");
        for _ in 0..6 {
            turn(shell);
        }
        let root = shell.render.open[0].view.root().expect("a frame");
        assert!(node_with_ident(root, "field").is_none(), "the field is hidden");
        pointer_on_first(shell, PointerAction::Move, left, y);
        assert!(shell.render.open[0].field_drag.is_none(), "the next move finds the field gone and ends the drag");
        turn(shell);
    });
}

/// The drag over a field is the field's: an ancestor with an `on_drag` gets no drag, and its hover rests while the
/// pointer is outside of it, until the release (ADR 0101, #255, point 5).
#[test]
fn an_ancestor_with_on_drag_and_on_hover_gets_nothing_from_the_drag() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state log = ""
  Column {
    Box { id = "outer", on_drag = fn(d) log = "{log}drag|" end,
      on_hover = fn(inside) log = "{log}{inside}|" end,
      TextField { id = "field", text = "one two three", on_change = fn(t) end } },
    Text { text = log },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    let log = |shell: &mut Shell<'_, '_, Headless>| {
        for _ in 0..6 {
            turn(shell);
        }
        texts(shell.render.open[0].view.root().expect("a frame")).join("")
    };
    with_tab_program(program, |shell| {
        turn(shell);
        let field = painted_of(shell, "field");
        let (x, y) = (field.x + 2.0, field.y + field.h / 2.0);
        pointer_on_first(shell, PointerAction::Down, x, y);
        assert_eq!(log(shell), "true|", "the press finds the hover at its place");
        pointer_on_first(shell, PointerAction::Move, field.x + field.w - 4.0, y);
        pointer_on_first(shell, PointerAction::Move, field.x + field.w + 40.0, y + 400.0);
        assert_eq!(log(shell), "true|", "no drag, and the hover rests outside of the Box");
        pointer_on_first(shell, PointerAction::Up, field.x + field.w + 40.0, y + 400.0);
        assert_eq!(log(shell), "true|false|", "the release takes the hover up again");
    });
}

/// The text gets shorter and the pointer moves before the next frame: the place comes from the text drawn last, and it
/// is limited to the text the field has now, so the next letter goes to its end (#255).
#[test]
fn a_drag_right_after_an_edit_stays_inside_the_new_text() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, right) = field_ends(shell);
        pointer_on_first(shell, PointerAction::Down, left, y);
        let id = shell.render.open[0].id;
        shell.render.key_event(id, KeyPress { name: "a".into(), text: "a".into(), ctrl: true, ..KeyPress::default() });
        shell.render.key_event(id, KeyPress { name: "BackSpace".into(), ..KeyPress::default() });
        pointer_on_first(shell, PointerAction::Move, right, y);
        assert_eq!(field_state(shell), (0, 0, None), "the empty text has only the place 0");
        for _ in 0..6 {
            turn(shell);
        }
        type_letter(shell, 0, "x");
        for _ in 0..6 {
            turn(shell);
        }
        assert_eq!(field_text(shell, 0), "x");
    });
}

/// Two presses on one word within 400 ms select the word: the second press selects the segment under the pointer (ADR
/// 0101, #255, point 6). The first press places the cursor at the start; the second selects `one`.
#[test]
fn two_presses_within_400_ms_on_one_word_select_the_word() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, _) = field_ends(shell);
        shell.render.apply(ToRender::Tick(1000));
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Up, left, y);
        shell.render.apply(ToRender::Tick(1399));
        pointer_on_first(shell, PointerAction::Down, left, y);
        assert_eq!(field_state(shell), (0, 3, Some(0..3)), "the second press selects the word `one`");
    });
}

/// A second press 401 ms after the first is a first press: it places the cursor and selects nothing (ADR 0101, #255,
/// point 6).
#[test]
fn a_second_press_401_ms_after_the_first_selects_nothing() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, _) = field_ends(shell);
        shell.render.apply(ToRender::Tick(1000));
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Up, left, y);
        shell.render.apply(ToRender::Tick(1401));
        pointer_on_first(shell, PointerAction::Down, left, y);
        assert_eq!(field_state(shell), (0, 0, None), "401 ms is too late for a double click");
    });
}

/// A second press 6 px away from the first is a first press (ADR 0101, #255, point 6): it selects nothing.
#[test]
fn a_second_press_6_px_away_from_the_first_selects_nothing() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, _) = field_ends(shell);
        shell.render.apply(ToRender::Tick(1000));
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Up, left, y);
        shell.render.apply(ToRender::Tick(1100));
        pointer_on_first(shell, PointerAction::Down, left + 6.0, y);
        assert_eq!(field_state(shell).2, None, "6 px is too far for a double click");
    });
}

/// A third press starts again as a first one: after a double click it only places the cursor (ADR 0101, #255, point 6).
#[test]
fn a_third_press_only_places_the_cursor() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, _) = field_ends(shell);
        shell.render.apply(ToRender::Tick(1000));
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Up, left, y);
        shell.render.apply(ToRender::Tick(1100));
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Up, left, y);
        assert_eq!(field_state(shell), (0, 3, Some(0..3)), "the second press selected the word");
        shell.render.apply(ToRender::Tick(1200));
        pointer_on_first(shell, PointerAction::Down, left, y);
        assert_eq!(field_state(shell), (0, 0, None), "the third press places the cursor and selects nothing");
    });
}

/// A letter typed over a selection made by a drag replaces it in one edit: one `on_change` (ADR 0101, #255, point 3).
#[test]
fn a_letter_typed_after_a_drag_replaces_the_selection_with_one_change() {
    with_tab_program(SELECT_PROGRAM, |shell| {
        turn(shell);
        let (y, left, right) = field_ends(shell);
        pointer_on_first(shell, PointerAction::Down, left, y);
        pointer_on_first(shell, PointerAction::Move, right, y);
        pointer_on_first(shell, PointerAction::Up, right, y);
        let (_, cursor, _) = field_state(shell);
        type_letter(shell, 0, "Z");
        turn(shell);
        turn(shell);
        let seen = field_text(shell, 0);
        let text = "one two three four five six seven";
        assert_eq!(seen, format!("Z{}", &text[cursor..]), "the letter replaced the selected {cursor} bytes");
        let root = shell.render.open[0].view.root().expect("a frame");
        assert_eq!(texts(root)[0], format!("{seen}|"), "one on_change for the letter");
        assert_eq!(field_state(shell).2, None, "nothing stays selected");
    });
}

/// A press on a field inside a Box with an `on_click` and an `on_drag` runs neither, also when the pointer moves on
/// before the release (ADR 0101, #254): the field takes the press.
#[test]
fn a_press_on_a_field_inside_a_box_with_click_and_drag_runs_neither() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state seen = ""
  state log = ""
  Column {
    Box { id = "box", on_click = fn() log = "{log}click|" end,
      on_drag = fn(d) log = "{log}drag:{d.phase}|" end,
      TextField { id = "field", text = seen, on_change = fn(t) seen = t end } },
    Text { text = log },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_tab_program(program, |shell| {
        turn(shell);
        let field = painted_of(shell, "field");
        let (x, y) = (field.x + field.w / 2.0, field.y + field.h / 2.0);
        pointer_on_first(shell, PointerAction::Down, x, y);
        pointer_on_first(shell, PointerAction::Move, x + 50.0, y);
        pointer_on_first(shell, PointerAction::Up, x + 50.0, y);
        turn(shell);
        assert_eq!(texts(shell.render.open[0].view.root().expect("a frame"))[0], "", "no click and no drag ran");
        assert_eq!(focused_id(shell).as_deref(), Some("field"), "the press focused the field");
    });
}

/// `autofocus` takes the focus in the first frame of the field, with the cursor at the end of its text (ADR 0101, point 8).
#[test]
fn autofocus_takes_the_focus_in_the_first_frame() {
    let program = r#"import "kachel/shell"

component Bar({output})
  Column {
    TextField { id = "field", text = "abc", autofocus = true, on_change = fn(t) end },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_tab_program(program, |shell| {
        turn(shell);
        assert_eq!(focused_id(shell).as_deref(), Some("field"), "the new field has the focus at once");
        assert_eq!(focused_cursor(shell), 3, "the cursor is at the end of the text");
    });
}

/// Of two new fields with `autofocus`, the first in tree order takes the focus (ADR 0101, point 8).
#[test]
fn of_two_autofocus_fields_the_first_takes_it() {
    let program = r#"import "kachel/shell"

component Bar({output})
  Column {
    TextField { id = "one", text = "", autofocus = true, on_change = fn(t) end },
    TextField { id = "two", text = "", autofocus = true, on_change = fn(t) end },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_tab_program(program, |shell| {
        turn(shell);
        assert_eq!(focused_id(shell).as_deref(), Some("one"), "the first of the two takes the focus");
    });
}

/// A field with `autofocus` that appears by an `if` after a click takes the focus from the one that had it (ADR 0101,
/// #255, point 8). The click on the Text clears the focus, as a click on a node that is no stop does.
#[test]
fn an_autofocus_field_that_appears_later_takes_the_focus() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state show = false
  Column {
    TextField { id = "one", text = "", autofocus = true, on_change = fn(t) end },
    Text { id = "toggle", text = "show", on_click = fn() show = true end },
    if show then
      TextField { id = "two", text = "", autofocus = true, on_change = fn(t) end },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_tab_program(program, |shell| {
        turn(shell);
        assert_eq!(focused_id(shell).as_deref(), Some("one"));
        let toggle = painted_of(shell, "toggle");
        pointer_on_first(shell, PointerAction::Down, toggle.x + 1.0, toggle.y + 1.0);
        pointer_on_first(shell, PointerAction::Up, toggle.x + 1.0, toggle.y + 1.0);
        turn(shell);
        turn(shell);
        assert_eq!(focused_id(shell).as_deref(), Some("two"), "the new field takes the focus");
    });
}

/// A field whose `autofocus` turns true while the node stays does not take the focus again (ADR 0101, point 8).
#[test]
fn an_autofocus_that_turns_true_later_does_not_take_the_focus() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state show = false
  Column {
    TextField { id = "one", text = "", on_change = fn(t) end },
    Text { id = "toggle", text = "show", on_click = fn() show = true end },
    TextField { id = "two", text = "", autofocus = show, on_change = fn(t) end },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_tab_program(program, |shell| {
        focus_field(shell, 0);
        assert_eq!(focused_id(shell).as_deref(), Some("one"));
        let toggle = painted_of(shell, "toggle");
        pointer_on_first(shell, PointerAction::Down, toggle.x + 1.0, toggle.y + 1.0);
        pointer_on_first(shell, PointerAction::Up, toggle.x + 1.0, toggle.y + 1.0);
        turn(shell);
        turn(shell);
        assert_ne!(focused_id(shell).as_deref(), Some("two"), "a node that stays does not take the focus again");
    });
}

/// A field with `autofocus` that leaves and comes back while it leaves takes the focus again, with its cursor at the end
/// (ADR 0101, point 8). The leaving field stays in the tree as `exiting`, and the focus is not on it while it leaves.
#[test]
fn an_autofocus_field_that_comes_back_while_it_leaves_takes_the_focus_again() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state show = false
  Column {
    Text { id = "open", text = "open", on_click = fn() show = true end },
    Text { id = "toggle", text = "close", on_click = fn() show = false end },
    if show then
      TextField { id = "field", text = "abc", autofocus = true, on_change = fn(t) end,
        opacity = 1.0 ~ Ease(200ms), exiting = { opacity = 0.0 } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_tab_program(program, |shell| {
        turn(shell);
        let open = painted_of(shell, "open");
        pointer_on_first(shell, PointerAction::Down, open.x + 1.0, open.y + 1.0);
        pointer_on_first(shell, PointerAction::Up, open.x + 1.0, open.y + 1.0);
        turn(shell);
        turn(shell);
        assert_eq!(focused_id(shell).as_deref(), Some("field"), "the field appears and has the focus");
        press_key(shell, "Left");
        turn(shell);
        assert_eq!(focused_cursor(shell), 2, "Left moves the cursor to 2");
        let toggle = painted_of(shell, "toggle");
        pointer_on_first(shell, PointerAction::Down, toggle.x + 1.0, toggle.y + 1.0);
        pointer_on_first(shell, PointerAction::Up, toggle.x + 1.0, toggle.y + 1.0);
        turn(shell);
        turn(shell);
        assert_eq!(
            focused_id(shell).as_deref(),
            Some("toggle"),
            "the click on the Text, a stop, takes the focus from the field"
        );
        let root = shell.render.open[0].view.root().expect("a frame");
        assert!(
            node_with_ident(root, "field").is_some_and(|node| node.exiting),
            "the field is still in the tree, leaving"
        );
        let open = painted_of(shell, "open");
        pointer_on_first(shell, PointerAction::Down, open.x + 1.0, open.y + 1.0);
        pointer_on_first(shell, PointerAction::Up, open.x + 1.0, open.y + 1.0);
        turn(shell);
        turn(shell);
        assert_eq!(
            focused_id(shell).as_deref(),
            Some("field"),
            "the field that comes back while it leaves has the focus"
        );
        assert_eq!(focused_cursor(shell), 3, "its cursor is at the end of the text");
    });
}

/// A headless backend that does not take a frame while `refusing` is set: `present` answers Ok(false), as a backend
/// that is not ready does (ADR 0101, point 8).
struct RefusingFrames {
    inner: Headless,
    refusing: Rc<Cell<bool>>,
}

impl SurfaceBackend for RefusingFrames {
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
        if self.refusing.get() {
            return Ok(false);
        }
        self.inner.present(id, list, fonts)
    }
}

/// A frame that the backend does not take leaves the focus alone: a new field with `autofocus` takes it in the next frame
/// that is shown, not before (ADR 0101, point 8).
#[test]
fn a_frame_that_is_not_shown_leaves_the_focus_to_the_next_shown_one() {
    let program = r#"import "kachel/shell"

component Bar({output})
  Column {
    TextField { id = "field", text = "abc", autofocus = true, on_change = fn(t) end },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    let dir = std::env::temp_dir().join(format!("kachel-not-shown-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, program).expect("the program is written");
    let refusing = Rc::new(Cell::new(true));
    let backend = RefusingFrames { inner: Headless::default(), refusing: Rc::clone(&refusing) };
    with_program_on(std::slice::from_ref(&file), FAKE, backend, |shell| {
        turn(shell);
        turn(shell);
        assert_eq!(focused_id(shell), None, "the frames that were not shown leave the focus alone");
        refusing.set(false);
        turn(shell);
        assert_eq!(focused_id(shell).as_deref(), Some("field"), "the next frame that is shown gives it to the field");
    });
    let _ = fs::remove_dir_all(&dir);
}

/// A program with a `TextField` that has `autofocus` and whose `on_change` keeps the text it is given (`type`, ADR 0101,
/// point 10).
const TYPE_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state shown = ""
  Column {
    TextField { id = "field", text = shown, autofocus = true, on_change = fn(t) shown = t end },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// `type` sends one key press per grapheme cluster to the focused field, and replies with the text and the cursor in
/// clusters the program answered (ADR 0101, point 10).
#[test]
fn type_sends_each_cluster_and_replies_with_the_text_and_the_cursor() {
    with_tab_program(TYPE_PROGRAM, |shell| {
        turn(shell);
        let surface = shell.render.open[0].name.clone();
        let reply = shell.type_text(&json!({"surface": surface, "text": "Gr\u{fc}\u{df}e"})).ok().expect("typed");
        assert_eq!(reply, json!({"text": "Gr\u{fc}\u{df}e", "cursor": 5}), "the text and the cursor in clusters");
        assert_eq!(focused_text(shell), None, "the focus stays on the field");
    });
}

/// `type` is refused before any key when no field has the focus, or the surface is not open (ADR 0101, point 10).
#[test]
fn type_is_refused_when_no_field_has_the_focus() {
    let program = TYPE_PROGRAM.replace("autofocus = true, ", "");
    with_tab_program(&program, |shell| {
        turn(shell);
        let surface = shell.render.open[0].name.clone();
        let message = |shell: &mut Shell<'_, '_, Headless>, params: serde_json::Value| {
            shell.type_text(&params).expect_err("refused").message
        };
        let focus_msg = message(shell, json!({"surface": surface.clone(), "text": "x"}));
        assert_eq!(focus_msg, "no TextField has the focus: click the field or send Tab first");
        assert_eq!(focused_id(shell), None, "no field has the focus, and no key was sent");
        let missing = message(shell, json!({"surface": "nope", "text": "x"}));
        assert!(missing.contains("no open surface `nope`"), "{missing}");
    });
}

/// A field that loses the focus while `type` runs (an `on_change` closes it) stops the typing: the reply is `invalid`
/// and says how many clusters were typed (ADR 0101, point 10).
#[test]
fn type_stops_when_the_focus_leaves_the_field_in_the_middle() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state show = true
  state shown = ""
  Column {
    if show then
      TextField { id = "field", text = shown, autofocus = true,
        on_change = fn(t)
          shown = t
          if t == "ab" then show = false end
        end },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    with_tab_program(program, |shell| {
        turn(shell);
        let surface = shell.render.open[0].name.clone();
        let refused = shell.type_text(&json!({"surface": surface, "text": "abc"})).expect_err("refused");
        assert!(refused.message.contains("after 2 clusters"), "{}", refused.message);
    });
}

/// Another field that takes the focus in the middle (its `autofocus`) gets nothing of the text: `type` stops, as it does
/// when the focus is on no field. After the last cluster the same is an error too, since there is no text to reply with
/// (ADR 0101, point 10).
#[test]
fn type_does_not_go_on_in_another_field() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state more = false
  state first = ""
  state second = ""
  Column {
    TextField { id = "first", text = first, autofocus = true,
      on_change = fn(t)
        first = t
        if t == "ab" then more = true end
      end },
    if more then
      TextField { id = "second", text = second, autofocus = true, on_change = fn(t) second = t end },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    for (text, says) in [("abc", "after 2 clusters"), ("ab", "at the end of the text")] {
        with_tab_program(program, |shell| {
            turn(shell);
            let surface = shell.render.open[0].name.clone();
            let refused = shell.type_text(&json!({"surface": surface, "text": text})).expect_err("refused");
            assert!(refused.message.contains(says), "{text}: {}", refused.message);
            let view = &shell.render.open[0].view;
            let second = view.focus().and_then(|ident| view.field(ident)).expect("the second field has the focus");
            assert_eq!(&*second.text, "", "{text}: nothing is typed into the second field");
        });
    }
}

/// The text `type` answers with is the one the program made of the edits: an `on_change` that adds a `-` makes each
/// edit go on from it (ADR 0101, point 5).
#[test]
fn type_goes_on_from_the_text_the_program_answers() {
    let program = TYPE_PROGRAM.replace("shown = t end", "shown = \"{t}-\" end");
    with_tab_program(&program, |shell| {
        turn(shell);
        let surface = shell.render.open[0].name.clone();
        let reply = shell.type_text(&json!({"surface": surface, "text": "ab"})).ok().expect("typed");
        assert_eq!(reply["text"], json!("a-b-"), "each answer is the text that the next edit starts from");
    });
}

/// A `TextField` that starts with "one two three", `autofocus`, under a Box whose `on_key` logs the keys it gets: the
/// clipboard keys of the field never reach that `on_key` (ADR 0101, #255, points 9 and 10). `seen` and `log` are the
/// two Texts of the bar, in that order.
const CLIP_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state seen = "one two three"
  state log = ""
  Column {
    Box {
      on_key = fn(k)
        log = "{log}key:{k.name}|"
        false
      end,
      TextField { id = "field", text = seen, autofocus = true,
        on_change = fn(t)
          log = "{log}{t}|"
          seen = t
        end },
    },
    Text { text = seen },
    Text { text = log },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// Two `TextField`s, the first `autofocus`, each with its own text: `seen` for the first, `other` for the second.
const CLIP_TWO_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state seen = "one two three"
  state other = ""
  Column {
    TextField { id = "field", text = seen, autofocus = true, on_change = fn(t) seen = t end },
    TextField { id = "other", text = other, on_change = fn(t) other = t end },
    Text { text = seen },
    Text { text = other },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// A backend that keeps its clipboard as `Headless` does. With `later` a paste is answered later: `Paste::Later` with
/// the next number, which `asked` counts. The events the test queues are given as `Scripted`'s are.
#[derive(Default)]
struct Clip {
    inner: Headless,
    queued: Rc<std::cell::RefCell<Vec<BackendEvent>>>,
    later: bool,
    asked: Rc<Cell<u64>>,
}

impl SurfaceBackend for Clip {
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

    fn take_events(&mut self) -> Vec<BackendEvent> {
        std::mem::take(&mut self.queued.borrow_mut())
    }

    fn copy(&mut self, text: String) {
        self.inner.copy(text);
    }

    fn paste(&mut self) -> crate::backend::Paste {
        if !self.later {
            return self.inner.paste();
        }
        let number = self.asked.get() + 1;
        self.asked.set(number);
        crate::backend::Paste::Later(number)
    }

    fn clipboard(&mut self) -> Option<&mut Option<String>> {
        self.inner.clipboard()
    }
}

/// Runs `program` on the backend `backend`, until the fake clock's 1000 ms, then calls `check` with the shell.
fn with_clip(program: &str, backend: Clip, check: impl FnOnce(&mut Shell<'_, '_, Clip>)) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kachel-clip-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, program).expect("the program is written");
    with_program_on(std::slice::from_ref(&file), FAKE, backend, check);
    let _ = fs::remove_dir_all(&dir);
}

/// A headless backend whose clipboard holds `text`.
fn with_clipboard(text: &str) -> Headless {
    let mut headless = Headless::default();
    headless.copy(text.to_string());
    headless
}

/// A key press of the keyboard focus of the first surface of a `Clip` shell, with its text and Ctrl or Shift.
fn clip_key(shell: &mut Shell<'_, '_, Clip>, name: &str, text: &str, ctrl: bool, shift: bool) {
    let id = shell.render.open[0].id;
    let press = KeyPress { name: name.into(), text: text.into(), ctrl, shift, ..KeyPress::default() };
    shell.render.key_event(id, press);
}

/// A key press that the keyboard repeats (`repeat`), with Ctrl.
fn clip_repeat(shell: &mut Shell<'_, '_, Clip>, name: &str) {
    let id = shell.render.open[0].id;
    let press = KeyPress { name: name.into(), ctrl: true, repeat: true, ..KeyPress::default() };
    shell.render.key_event(id, press);
}

/// The clipboard of a `Clip` shell, as the backend keeps it.
fn clip_of(shell: &mut Shell<'_, '_, Clip>) -> Option<String> {
    shell.render.backend.clipboard().and_then(|clipboard| clipboard.clone())
}

/// The Texts of the first surface of a `Clip` shell: the `seen` and the `log`, or the `seen` and the `other`.
fn clip_texts(shell: &Shell<'_, '_, Clip>) -> (String, String) {
    let texts = texts(shell.render.open[0].view.root().expect("a frame"));
    (texts[0].clone(), texts[1].clone())
}

/// Ctrl+C copies the selection, and no key of it reaches the program: the `on_key` above the field logs nothing (ADR
/// 0101, #255, points 9 and 10).
#[test]
fn copy_puts_the_selection_on_the_clipboard_and_no_key_reaches_the_program() {
    with_clip(CLIP_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        clip_key(shell, "Home", "", false, false);
        for _ in 0..4 {
            clip_key(shell, "Right", "", false, true);
        }
        clip_key(shell, "c", "", true, false);
        assert_eq!(clip_of(shell), Some("one ".to_string()), "the selection is on the clipboard");
        assert_eq!(clip_texts(shell), ("one two three".to_string(), String::new()), "the text is kept");
        turn(shell);
        assert_eq!(clip_texts(shell).1, String::new(), "no key went to the Box's on_key, and no edit was made");
    });
}

/// Ctrl+C and Ctrl+X without a selection leave the clipboard as it is; Ctrl+X without one removes nothing (ADR 0101,
/// #255, point 9).
#[test]
fn copy_and_cut_without_a_selection_leave_the_clipboard() {
    let backend = Clip { inner: with_clipboard("kept"), ..Clip::default() };
    with_clip(CLIP_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "c", "", true, false);
        clip_key(shell, "x", "", true, false);
        turn(shell);
        assert_eq!(clip_of(shell), Some("kept".to_string()), "nothing was copied");
        assert_eq!(clip_texts(shell).0, "one two three", "nothing was cut");
    });
}

/// `CLIP_PROGRAM` with a secret field (ADR 0119): the same texts and logs, so a change of the text shows in `log`.
const SECRET_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state seen = "one two three"
  state log = ""
  Column {
    TextField { id = "field", text = seen, autofocus = true, secret = true,
      on_change = fn(t)
        log = "{log}{t}|"
        seen = t
      end },
    Text { text = seen },
    Text { text = log },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// Ctrl+C and Ctrl+X do nothing in a secret field: the clipboard keeps its text, nothing is cut and no change runs (ADR
/// 0119, point 2).
#[test]
fn copy_and_cut_leave_the_clipboard_and_the_secret_text() {
    let backend = Clip { inner: with_clipboard("kept"), ..Clip::default() };
    with_clip(SECRET_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "Home", "", false, false);
        for _ in 0..4 {
            clip_key(shell, "Right", "", false, true);
        }
        clip_key(shell, "c", "", true, false);
        clip_key(shell, "x", "", true, false);
        turn(shell);
        turn(shell);
        assert_eq!(clip_of(shell), Some("kept".to_string()), "the clipboard keeps its text");
        assert_eq!(clip_texts(shell), ("one two three".to_string(), String::new()), "nothing was cut, no change ran");
    });
}

/// Ctrl+V pastes into a secret field as into any other: the clipboard goes in at the cursor, as one change (ADR 0119,
/// point 4).
#[test]
fn paste_inserts_into_a_secret_field() {
    let backend = Clip { inner: with_clipboard("kept"), ..Clip::default() };
    with_clip(SECRET_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "End", "", false, false);
        clip_key(shell, "v", "", true, false);
        turn(shell);
        turn(shell);
        assert_eq!(clip_texts(shell), ("one two threekept".to_string(), "one two threekept|".to_string()));
    });
}

/// What a secret text is replaced by in an answer (ADR 0119).
const SECRET_MARKER: &str = "<secret text>";

/// The secret of the inspector tests (ADR 0119): 21 characters, in the program once, as the state's first value.
const INSPECT_SECRET: &str = "correct horse battery";

/// A secret field whose text is the secret, and a `Text` that shows the same text; `on_submit` empties the field.
const INSPECT_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state seen = "correct horse battery"
  derived shown = "<{seen}>"
  Column {
    TextField { id = "field", text = seen, autofocus = true, secret = true,
      on_change = fn(t) seen = t end,
      on_submit = fn(t) seen = "" end },
    Text { text = seen },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The answer of `method` on the inspector of the shell, as it is written: the value, or the message and the data of an
/// error.
fn answer_of(shell: &mut Shell<'_, '_, Clip>, method: &str, params: serde_json::Value) -> String {
    match shell.call(method, &params) {
        Ok(json) => json.to_string(),
        Err(error) => format!("{} {}", error.message, error.data.map_or(String::new(), |data| data.to_string())),
    }
}

/// The text of the bar's painted frame, as drawn: each `Text` command, in order.
fn painted_texts(shell: &Shell<'_, '_, Clip>) -> Vec<String> {
    shell.render.open[0]
        .view
        .list()
        .expect("a frame")
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The identity of the focused field of the first surface (the render side keys its state by it).
fn field_ident(shell: &Shell<'_, '_, Clip>) -> String {
    shell.render.open[0].view.focus().expect("a focused field").to_string()
}

/// The first surface's name, as the inspector's params name it.
fn surface_name(shell: &Shell<'_, '_, Clip>) -> String {
    shell.render.open[0].name.clone()
}

/// The inspector's tree of a secret field holds no secret: the field shows dots, the `Text` the marker (ADR 0119, points 5
/// and 6).
#[test]
fn the_tree_holds_no_secret_text_and_the_field_shows_dots() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        let tree = answer_of(shell, "tree", json!({}));
        assert!(!tree.contains(INSPECT_SECRET), "the tree has the secret: {tree}");
        assert!(tree.contains(&crate::field::DOT.repeat(21)), "the field's text is dots");
        assert!(tree.contains(SECRET_MARKER), "the Text shows the marker");
    });
}

/// An error whose message holds the secret is hidden, with the secret marker (ADR 0119, point 6).
#[test]
fn an_error_message_holds_no_secret_text() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        let error = answer_of(shell, "state.get", json!({"path": INSPECT_SECRET}));
        assert!(!error.contains(INSPECT_SECRET), "the error has the secret: {error}");
        assert!(error.starts_with(SECRET_MARKER), "{error}");
    });
}

/// `state.get` holds neither the state nor the derived value that contains the secret; after a Return has emptied the field,
/// nothing is hidden and the empty text is written (ADR 0119, point 6).
#[test]
fn state_get_holds_no_secret_in_state_or_derived() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        let before = answer_of(shell, "state.get", json!({"path": "Bar"}));
        assert!(!before.contains(INSPECT_SECRET), "the state has the secret: {before}");
        assert!(before.contains(&format!(r#""seen":"{SECRET_MARKER}""#)), "{before}");
        assert!(before.contains(&format!(r#""shown":"{SECRET_MARKER}""#)), "{before}");
        let surface = surface_name(shell);
        answer_of(shell, "key", json!({"surface": surface, "key": "Return"}));
        turn(shell);
        let after = answer_of(shell, "state.get", json!({"path": "Bar"}));
        assert!(after.contains(r#""seen":"""#), "the empty text is written: {after}");
        assert!(after.contains(r#""shown":"<>""#), "nothing is hidden now: {after}");
    });
}

/// The snapshot of two surfaces, a bar with the field and a popup with a `Text` of the same state: neither scene holds the
/// secret, the popup's shows the marker (ADR 0119, point 6, the secret texts of every shown tree).
#[test]
fn the_snapshot_of_two_surfaces_holds_no_secret_text() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state seen = "correct horse battery"
  Box {
    TextField { id = "field", text = seen, autofocus = true, secret = true, on_change = fn(t) seen = t end },
    Popup { placement = Below, offset = 4px, width = 200px, height = 40px, Text { text = seen } },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    // The pictures of a snapshot are drawn by wgpu: lavapipe, as in the devshell (ADR 0037), set once per test process.
    static LAVAPIPE: std::sync::Once = std::sync::Once::new();
    LAVAPIPE.call_once(|| {
        if let Ok(icd) = std::env::var("KACHEL_LAVAPIPE_ICD") {
            std::env::set_var("VK_ICD_FILENAMES", icd);
        }
    });
    with_clip(program, Clip::default(), |shell| {
        turn(shell);
        let views = shell.surfaces().expect("the surfaces are drawn");
        assert!(views.len() >= 2, "a bar and a popup: {}", views.len());
        for view in &views {
            let scene = view.scene.to_string();
            assert!(!scene.contains(INSPECT_SECRET), "{}: {scene}", view.name);
        }
        assert!(views.iter().any(|view| view.scene.to_string().contains(SECRET_MARKER)), "the popup shows the marker");
    });
}

/// `find` matches the dots of a secret field and never its text (ADR 0119, point 5).
#[test]
fn find_matches_the_dots_and_never_the_text() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        // A node whose text the secret guard hides never matches, so the plain `Text` (which shows the secret) and the field's
        // text do not match, and neither does a part of the secret (ADR 0119, points 5 and 6).
        let by_text = answer_of(shell, "find", json!({"text": INSPECT_SECRET}));
        assert_eq!(by_text, r#"{"matches":[],"revision":1}"#, "{by_text}");
        let by_part = answer_of(shell, "find", json!({"text": "corr"}));
        assert_eq!(by_part, r#"{"matches":[],"revision":1}"#, "a part of the secret is no match: {by_part}");
        let by_dots = answer_of(shell, "find", json!({"text": crate::field::DOT.repeat(21)}));
        assert!(by_dots.contains(r#""type":"TextField""#), "the dots are found: {by_dots}");
        assert!(!by_dots.contains(INSPECT_SECRET), "{by_dots}");
    });
}

/// `type` replies with the dots of the field, not its text (ADR 0119, point 5).
#[test]
fn type_replies_with_the_dots() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        let surface = surface_name(shell);
        let reply = answer_of(shell, "type", json!({"surface": surface, "text": "x"}));
        assert!(!reply.contains(INSPECT_SECRET), "the reply has the secret: {reply}");
        assert!(reply.contains(&crate::field::DOT.repeat(22)), "the reply has the dots: {reply}");
    });
}

/// `key` and `click` answer with paths and no text: the secret is in neither answer (ADR 0119, point 6).
#[test]
fn key_and_click_answers_hold_no_secret_text() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        let surface = surface_name(shell);
        let key = answer_of(shell, "key", json!({"surface": surface, "key": "End"}));
        assert!(!key.contains(INSPECT_SECRET), "{key}");
        let click = answer_of(shell, "click", json!({"surface": surface, "x": 1, "y": 1}));
        assert!(!click.contains(INSPECT_SECRET), "{click}");
    });
}

/// `clipboard.get` of a clipboard that holds the secret gives the marker (ADR 0119, point 6).
#[test]
fn clipboard_get_hides_the_secret_on_the_clipboard() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        answer_of(shell, "clipboard.set", json!({"text": INSPECT_SECRET}));
        let got = answer_of(shell, "clipboard.get", json!({}));
        assert!(!got.contains(INSPECT_SECRET), "{got}");
        assert_eq!(got, format!(r#"{{"text":"{SECRET_MARKER}"}}"#));
    });
}

/// `logs` holds no secret written to the log (ADR 0119, point 6).
#[test]
fn logs_hold_no_secret_text() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        kachel_ir::log::stderr_text(&format!("typed {INSPECT_SECRET} here"));
        let logs = answer_of(shell, "logs", json!({}));
        assert!(!logs.contains(INSPECT_SECRET), "{logs}");
        assert!(logs.contains(SECRET_MARKER), "the line is there, marked: {logs}");
    });
}

/// `record` of a Return that empties the field holds the secret in none of its samples: the text before the call is
/// hidden too (ADR 0119, point 6, the texts of every sample and of the state before and after the call).
#[test]
fn record_of_a_return_that_empties_the_field_holds_no_secret_text() {
    with_clip(INSPECT_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        let surface = surface_name(shell);
        let params = json!({"do": "key", "surface": surface, "key": "Return", "png": false});
        let recorded = answer_of(shell, "record", params);
        assert!(!recorded.contains(INSPECT_SECRET), "the recording has the secret: {recorded}");
        assert!(recorded.contains("\"changed\":true"), "the field changed: {recorded}");
    });
}

/// A program toggles `secret` while the field has its text: the paint shows dots, then the text, then dots again; the
/// cursor and the text stay; Ctrl+C copies again while `secret` is false (ADR 0119, points 2, 4 and 8).
#[test]
fn a_secret_switched_by_the_program_paints_dots_and_back() {
    let program = r#"import "kachel/shell"

component Bar({output})
  state seen = "correct horse battery"
  state hide = true
  Column {
    Box {
      on_key = fn(k)
        if k.name == "F2" then hide = not hide end
        false
      end,
      TextField { id = "field", text = seen, autofocus = true, secret = hide,
        on_change = fn(t) seen = t end },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;
    let backend = Clip { inner: with_clipboard("kept"), ..Clip::default() };
    with_clip(program, backend, |shell| {
        turn(shell);
        let dots = crate::field::DOT.repeat(21);
        assert!(painted_texts(shell).contains(&dots), "dots: {:?}", painted_texts(shell));
        clip_key(shell, "Home", "", false, false);
        for _ in 0..4 {
            clip_key(shell, "Right", "", false, true);
        }
        clip_key(shell, "c", "", true, false);
        assert_eq!(clip_of(shell), Some("kept".to_string()), "no copy of a secret");
        let ident = field_ident(shell);
        let cursor = shell.render.open[0].view.field(&ident).expect("the field").cursor;
        clip_key(shell, "F2", "", false, false);
        turn(shell);
        turn(shell);
        assert!(painted_texts(shell).contains(&INSPECT_SECRET.to_string()), "the text: {:?}", painted_texts(shell));
        assert!(!painted_texts(shell).contains(&dots), "no dots while shown");
        clip_key(shell, "c", "", true, false);
        assert_eq!(clip_of(shell), Some("corr".to_string()), "Ctrl+C works again");
        clip_key(shell, "F2", "", false, false);
        turn(shell);
        turn(shell);
        assert!(painted_texts(shell).contains(&dots), "dots again: {:?}", painted_texts(shell));
        let field = shell.render.open[0].view.field(&ident).expect("the field");
        assert_eq!((&*field.text, field.cursor), (INSPECT_SECRET, cursor), "the text and the cursor stay");
    });
}

/// Ctrl+X copies the selection and removes it in one change: one `on_change` with the rest of the text (ADR 0101, #255,
/// point 3).
#[test]
fn cut_copies_the_selection_and_removes_it_in_one_change() {
    with_clip(CLIP_PROGRAM, Clip::default(), |shell| {
        turn(shell);
        clip_key(shell, "Home", "", false, false);
        for _ in 0..4 {
            clip_key(shell, "Right", "", false, true);
        }
        clip_key(shell, "x", "", true, false);
        turn(shell);
        turn(shell);
        assert_eq!(clip_of(shell), Some("one ".to_string()), "the cut text is on the clipboard");
        assert_eq!(clip_texts(shell), ("two three".to_string(), "two three|".to_string()), "one change");
    });
}

/// Ctrl+V replaces the selection with the clipboard in one change (ADR 0101, #255, points 3 and 10).
#[test]
fn paste_over_a_selection_replaces_it_in_one_change() {
    let backend = Clip { inner: with_clipboard("X"), ..Clip::default() };
    with_clip(CLIP_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "Home", "", false, false);
        for _ in 0..3 {
            clip_key(shell, "Right", "", false, true);
        }
        clip_key(shell, "v", "", true, false);
        turn(shell);
        turn(shell);
        assert_eq!(clip_texts(shell), ("X two three".to_string(), "X two three|".to_string()), "one change");
    });
}

/// A paste of several lines is one line: each break and tab is a space, and the break at the end goes (ADR 0101, #255,
/// point 11).
#[test]
fn a_paste_of_several_lines_is_one_line_at_the_cursor() {
    let backend = Clip { inner: with_clipboard("a\r\nb\tc\n"), ..Clip::default() };
    with_clip(CLIP_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "End", "", false, false);
        clip_key(shell, "v", "", true, false);
        turn(shell);
        turn(shell);
        assert_eq!(clip_texts(shell).0, "one two threea b c", "the lines are one line, at the end of the text");
    });
}

/// A repeated Ctrl+C copies nothing; a repeated Ctrl+V pastes again, once the first paste is answered (ADR 0101, #255,
/// point 9).
#[test]
fn a_repeated_copy_leaves_the_clipboard_and_a_repeated_paste_pastes_again() {
    let backend = Clip { inner: with_clipboard("kept"), ..Clip::default() };
    with_clip(CLIP_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "Home", "", false, false);
        for _ in 0..4 {
            clip_key(shell, "Right", "", false, true);
        }
        clip_repeat(shell, "c");
        assert_eq!(clip_of(shell), Some("kept".to_string()), "a repeated copy does nothing");
        clip_key(shell, "v", "", true, false);
        turn(shell);
        turn(shell);
        assert_eq!(clip_texts(shell).0, "kepttwo three", "the paste replaced the selection");
        clip_repeat(shell, "v");
        turn(shell);
        turn(shell);
        assert_eq!(clip_texts(shell).0, "keptkepttwo three", "the repeat pasted again");
    });
}

/// A paste that waits (`Later`) puts the keys typed behind it after the pasted text, in order, once it is answered (ADR
/// 0101, #255, point 10).
#[test]
fn letters_typed_behind_a_waiting_paste_come_after_the_pasted_text() {
    let backend = Clip { later: true, ..Clip::default() };
    let asked = Rc::clone(&backend.asked);
    let queued = Rc::clone(&backend.queued);
    with_clip(CLIP_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "v", "", true, false);
        clip_key(shell, "x", "x", false, false);
        clip_key(shell, "y", "y", false, false);
        assert_eq!(asked.get(), 1, "the paste asked the backend once");
        assert_eq!(clip_texts(shell).0, "one two three", "nothing is inserted before the answer");
        queued.borrow_mut().push(BackendEvent::Pasted { number: 1, text: Some("P".into()) });
        shell.handle_input();
        turn(shell);
        turn(shell);
        turn(shell);
        assert_eq!(clip_texts(shell).0, "one two threePxy", "the pasted text, then the letters, in order");
        let log = "one two threeP|one two threePx|one two threePxy|";
        assert_eq!(clip_texts(shell).1, log, "one change for the pasted text, then one for each letter");
    });
}

/// A paste holds the keys of its own surface only: a field of another surface takes its keys meanwhile (ADR 0101, #255,
/// point 10).
#[test]
fn another_surface_takes_its_keys_while_a_paste_waits() {
    let program = r#"import "kachel/shell"

component Bar({start})
  state seen = start
  Column {
    TextField { text = seen, autofocus = true, on_change = fn(t) seen = t end },
    Text { text = seen },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {start = "a"})
  shell.bar({output = "HEADLESS-1", anchor = Bottom, height = 60px}, Bar {start = "b"})
end
"#;
    let backend = Clip { later: true, ..Clip::default() };
    let queued = Rc::clone(&backend.queued);
    with_clip(program, backend, |shell| {
        turn(shell);
        let seen = |shell: &Shell<'_, '_, Clip>, index: usize| {
            texts(shell.render.open[index].view.root().expect("a frame"))[0].clone()
        };
        let letter = |shell: &mut Shell<'_, '_, Clip>, index: usize| {
            let id = shell.render.open[index].id;
            shell.render.key_event(id, KeyPress { name: "x".into(), text: "x".into(), ..KeyPress::default() });
        };
        clip_key(shell, "v", "", true, false);
        letter(shell, 0);
        letter(shell, 1);
        turn(shell);
        turn(shell);
        assert_eq!((seen(shell, 0), seen(shell, 1)), ("a".into(), "bx".into()), "only the first surface waits");
        queued.borrow_mut().push(BackendEvent::Pasted { number: 1, text: Some("P".into()) });
        shell.handle_input();
        for _ in 0..3 {
            turn(shell);
        }
        assert_eq!((seen(shell, 0), seen(shell, 1)), ("aPx".into(), "bx".into()), "the paste went to its field");
    });
}

/// A paste answered with no text (`Pasted` with None) inserts nothing, and the keys waiting behind it go on (ADR 0101,
/// #255, point 10).
#[test]
fn a_paste_answered_with_no_text_lets_the_waiting_keys_go_on() {
    let backend = Clip { later: true, ..Clip::default() };
    let queued = Rc::clone(&backend.queued);
    with_clip(CLIP_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "v", "", true, false);
        clip_key(shell, "x", "x", false, false);
        queued.borrow_mut().push(BackendEvent::Pasted { number: 1, text: None });
        shell.handle_input();
        turn(shell);
        turn(shell);
        assert_eq!(clip_texts(shell).0, "one two threex", "only the letter went in, at the end the cursor is at");
    });
}

/// A `Pasted` with a number that no surface waits for is ignored: the keys behind the paste still wait for its answer
/// (ADR 0101, #255, point 10).
#[test]
fn a_pasted_with_a_wrong_number_is_ignored() {
    let backend = Clip { later: true, ..Clip::default() };
    let queued = Rc::clone(&backend.queued);
    with_clip(CLIP_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "v", "", true, false);
        clip_key(shell, "x", "x", false, false);
        queued.borrow_mut().push(BackendEvent::Pasted { number: 99, text: Some("P".into()) });
        shell.handle_input();
        turn(shell);
        assert_eq!(clip_texts(shell).0, "one two three", "the wrong number inserted nothing and the letter waits");
        queued.borrow_mut().push(BackendEvent::Pasted { number: 1, text: None });
        shell.handle_input();
        turn(shell);
        turn(shell);
        assert_eq!(clip_texts(shell).0, "one two threex", "the right number lets the letter go on");
    });
}

/// A paste whose focus moved by a press meanwhile is dropped, and the keys behind it go on in the field that has the
/// focus now (ADR 0101, #255, point 10).
#[test]
fn a_paste_is_dropped_when_a_press_moved_the_focus_and_the_keys_go_to_the_new_field() {
    let backend = Clip { later: true, ..Clip::default() };
    let asked = Rc::clone(&backend.asked);
    let queued = Rc::clone(&backend.queued);
    with_clip(CLIP_TWO_PROGRAM, backend, |shell| {
        turn(shell);
        clip_key(shell, "v", "", true, false);
        assert_eq!(asked.get(), 1, "the paste asked the backend once");
        let id = shell.render.open[0].id;
        let other =
            node_with_ident(shell.render.open[0].view.root().expect("a frame"), "other").expect("shown").painted;
        let (x, y) = (other.x + other.w / 2.0, other.y + other.h / 2.0);
        shell.render.pointer_event(id, PointerAction::Down, crate::backend::Button::Left, x, y);
        shell.render.pointer_event(id, PointerAction::Up, crate::backend::Button::Left, x, y);
        clip_key(shell, "x", "x", false, false);
        queued.borrow_mut().push(BackendEvent::Pasted { number: 1, text: Some("P".into()) });
        shell.handle_input();
        turn(shell);
        turn(shell);
        let root = shell.render.open[0].view.root().expect("a frame");
        let texts = texts(root);
        assert_eq!(texts[0], "one two three", "the paste did not go into the field that lost the focus");
        assert_eq!(texts[1], "x", "the letter went into the field that has the focus");
    });
}

/// A backend that answers the activation token later (ADR 0103, point 5 and its Details): each request gets the next
/// number, and the test queues the `BackendEvent::Token` that answers it.
struct Later {
    inner: Headless,
    queued: Rc<std::cell::RefCell<Vec<BackendEvent>>>,
    asked: Rc<Cell<u64>>,
}

impl SurfaceBackend for Later {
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

    fn take_events(&mut self) -> Vec<BackendEvent> {
        std::mem::take(&mut self.queued.borrow_mut())
    }

    fn activation_token(&mut self) -> Token {
        let number = self.asked.get();
        self.asked.set(number + 1);
        Token::Later(number)
    }
}

/// A click asks for two tokens in one handler; the text shows the two answers (ADR 0103, point 5 and its Details).
const TOKEN_PROGRAM: &str = r#"import "kachel/shell"

fn show(t: Option[string]): string
  match t
    Some(s) => s
    None => "none"
  end
end

component Bar({output})
  state first = "-"
  state second = "-"
  Box { width = 200px, height = 60px,
    on_click = fn()
      shell.activation_token(fn(t) first = show(t) end)
      shell.activation_token(fn(t) second = show(t) end)
    end,
    Text { text = "{first} {second}" },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// A hover asks for a token: outside an input handler there is none, and the backend is not asked (ADR 0103, point 5
/// and its Details).
const HOVER_TOKEN_PROGRAM: &str = r#"import "kachel/shell"

fn show(t: Option[string]): string
  match t
    Some(s) => s
    None => "none"
  end
end

component Bar({output})
  state hover = "-"
  Box { width = 200px, height = 60px,
    on_hover = fn(h)
      if h then shell.activation_token(fn(t) hover = show(t) end) end
    end,
    Text { text = "{hover}" },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// A click whose handler panics: the panic ends the handler and nothing else (ADR 0009, ADR 0103, point 5 and its
/// Details).
const PANIC_CLICK_PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state n = 0
  Box { width = 200px, height = 60px,
    on_click = fn()
      n = 10 / n
    end,
    Text { text = "{n}" },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// Runs the one-bar program `source` on a shell whose backend answers tokens later, then calls `check` (ADR 0103).
fn with_token_program(source: &str, backend: Later, check: impl FnOnce(&mut Shell<'_, '_, Later>)) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kachel-token-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, source).expect("the program is written");
    with_program_on(std::slice::from_ref(&file), FAKE, backend, check);
    let _ = fs::remove_dir_all(&dir);
}

/// Lets the loop handle what is waiting: the events, the answers of the program, and the frames, a few times over.
fn pump<B: SurfaceBackend>(shell: &mut Shell<'_, '_, B>) {
    for _ in 0..4 {
        shell.handle_input();
        shell.tree.settle();
        shell.frame();
        let _ = shell.tree.runtime().step();
    }
}

/// A press and a release at the centre of the root of the bar's first surface.
fn click_root<B: SurfaceBackend>(shell: &mut Shell<'_, '_, B>) {
    let id = shell.render.open[0].id;
    let b = shell.render.open[0].view.root().expect("a frame").bounds;
    let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    pointer_event(shell, id, PointerAction::Move, x, y);
    pointer_event(shell, id, PointerAction::Down, x, y);
    pointer_event(shell, id, PointerAction::Up, x, y);
    pump(shell);
}

/// Two requests in one click reach the backend in order, and their answers come in the same order: the first request
/// fills `first`, the second `second` (ADR 0103, point 5 and its Details).
#[test]
fn two_token_requests_in_one_click_are_answered_in_order() {
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let asked = Rc::new(Cell::new(0));
    let backend = Later { inner: Headless::default(), queued: Rc::clone(&queued), asked: Rc::clone(&asked) };
    with_token_program(TOKEN_PROGRAM, backend, |shell| {
        click_root(shell);
        assert_eq!(asked.get(), 2, "the backend is asked once per request, in the click");
        queued.borrow_mut().push(BackendEvent::Token { number: 0, token: Some("a".to_string()) });
        queued.borrow_mut().push(BackendEvent::Token { number: 1, token: Some("b".to_string()) });
        pump(shell);
        let root = shell.render.open[0].view.root().expect("a frame");
        assert!(texts(root).iter().any(|t| t == "a b"), "the first answer is first: {:?}", texts(root));
    });
}

/// A hover asks outside an input handler: the answer is none at once, and the backend is never asked (ADR 0103, point
/// 2).
#[test]
fn a_request_outside_an_input_handler_is_none_and_the_backend_is_not_asked() {
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let asked = Rc::new(Cell::new(0));
    let backend = Later { inner: Headless::default(), queued: Rc::clone(&queued), asked: Rc::clone(&asked) };
    with_token_program(HOVER_TOKEN_PROGRAM, backend, |shell| {
        let id = shell.render.open[0].id;
        let b = shell.render.open[0].view.root().expect("a frame").bounds;
        pointer_event(shell, id, PointerAction::Move, b.x + b.w / 2.0, b.y + b.h / 2.0);
        pump(shell);
        assert_eq!(asked.get(), 0, "no input handler runs, so the backend is not asked");
        let root = shell.render.open[0].view.root().expect("a frame");
        assert!(texts(root).iter().any(|t| t == "none"), "the answer is none: {:?}", texts(root));
    });
}

/// An answer for a request that the program does not wait for calls nothing and changes nothing (ADR 0103, point 5 and
/// its Details): the request of an earlier generation is such an answer after a reload.
#[test]
fn an_answer_that_no_request_waits_for_calls_nothing() {
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let asked = Rc::new(Cell::new(0));
    let backend = Later { inner: Headless::default(), queued: Rc::clone(&queued), asked: Rc::clone(&asked) };
    with_token_program(TOKEN_PROGRAM, backend, |shell| {
        queued.borrow_mut().push(BackendEvent::Token { number: 42, token: Some("late".to_string()) });
        pump(shell);
        let root = shell.render.open[0].view.root().expect("a frame");
        assert!(texts(root).iter().any(|t| t == "- -"), "no handler ran: {:?}", texts(root));
    });
}

/// A panic in the click handler ends the handler, and the input flag is cleared with it (ADR 0103, point 5 and its
/// Details): a request that comes after it is not an input request.
#[test]
fn a_panic_in_the_click_handler_clears_the_input_flag() {
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let asked = Rc::new(Cell::new(0));
    let backend = Later { inner: Headless::default(), queued: Rc::clone(&queued), asked: Rc::clone(&asked) };
    with_token_program(PANIC_CLICK_PROGRAM, backend, |shell| {
        click_root(shell);
        assert!(!shell.tree.runtime().input_handler_runs(), "the flag is clear after the panic");
    });
}

/// Runs `source` as one generation, calls `first` on it, then reloads it: the next generation runs the same program
/// with the same backend, as `kachel-cli` resumes a reload (ADR 0034), and `second` is called on it.
fn with_reload(
    source: &str,
    backend: Later,
    first: impl FnOnce(&mut Shell<'_, '_, Later>),
    second: impl FnOnce(&mut Shell<'_, '_, Later>),
) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kachel-reload-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, source).expect("the program is written");
    let args = vec![Arg { display: "main.kl".to_string(), path: file.clone() }];
    let analysis = analyze(&args).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    let program = lower(&analysis);
    let main = program.main.expect("a main");
    let clock = || Clock::Fake(Fake::new(0, 1_000, None));
    let niri = || {
        Some(FakeNiri { file: parse_fake_niri(FAKE).expect("the fake file parses"), log: None, recorded: Vec::new() })
    };
    let mut out1: Vec<u8> = Vec::new();
    let mut runtime = Runtime::with_niri(&program, &mut out1, clock(), niri()).expect("a runtime");
    let mut shell = Shell::new(&mut runtime, &program, backend);
    let panics = shell.run(main).expect("main runs");
    assert!(panics.is_empty(), "no panic: {panics:?}");
    first(&mut shell);
    let (render, mut carry) = shell.into_parts();
    // The edits made the next generation: `Reload::run_due` counts it up before the new program runs (ADR 0034).
    carry.generation += 1;
    let mut out2: Vec<u8> = Vec::new();
    let mut runtime = Runtime::with_niri(&program, &mut out2, clock(), niri()).expect("a runtime");
    let mut shell = Shell::on(&mut runtime, &program, render);
    shell.resume(carry);
    let panics = shell.run(main).expect("main runs");
    assert!(panics.is_empty(), "no panic: {panics:?}");
    second(&mut shell);
    let _ = fs::remove_dir_all(&dir);
}

/// A hot reload between a request and its answer (ADR 0034, ADR 0103, point 5 and its Details): the answers of the old
/// generation call nothing, even while the new generation waits for its own answers, whose numbers the program counts
/// from the start again. Each new request gets its own answer.
#[test]
fn a_hot_reload_between_request_and_answer_calls_no_old_callback() {
    let queued = Rc::new(std::cell::RefCell::new(Vec::new()));
    let asked = Rc::new(Cell::new(0));
    let backend = Later { inner: Headless::default(), queued: Rc::clone(&queued), asked: Rc::clone(&asked) };
    with_reload(
        TOKEN_PROGRAM,
        backend,
        |shell| {
            click_root(shell);
            assert_eq!(asked.get(), 2, "the first generation asks twice and gets no answer");
        },
        |shell| {
            click_root(shell);
            assert_eq!(asked.get(), 4, "the new generation asks under the numbers that follow");
            queued.borrow_mut().push(BackendEvent::Token { number: 0, token: Some("old-a".to_string()) });
            queued.borrow_mut().push(BackendEvent::Token { number: 1, token: Some("old-b".to_string()) });
            pump(shell);
            let root = shell.render.open[0].view.root().expect("a frame");
            assert!(texts(root).iter().any(|t| t == "- -"), "no old callback ran: {:?}", texts(root));
            queued.borrow_mut().push(BackendEvent::Token { number: 2, token: Some("a".to_string()) });
            queued.borrow_mut().push(BackendEvent::Token { number: 3, token: Some("b".to_string()) });
            pump(shell);
            let root = shell.render.open[0].view.root().expect("a frame");
            assert!(
                texts(root).iter().any(|t| t == "a b"),
                "the new answers fill the new generation: {:?}",
                texts(root)
            );
        },
    );
}

/// A bar with two buttons: the first opens a panel, the second makes the panel taller. The panel's child takes the hover
/// and writes it into a state that its text shows (#269).
const GROWING_PANEL_PROGRAM: &str = r#"import "kachel/shell"
import "kachel/palette" as p

component Bar({output})
  state open = false
  state big = false
  state entered = false
  Row { padding = 4px,
    Text { id = "toggle", text = "panel", on_click = fn() open = not open end },
    Text { id = "grow", text = "grow", on_click = fn() big = true end },
    if open then
      Panel { position = TopRight, width = 120px, height = if big then 90px else 40px end, keyboard = Never,
        Box { width = 120px, height = if big then 90px else 40px end, paint = [Fill(p.slate_700)],
          on_hover = fn(inside) entered = inside end,
          Text { text = if entered then "in" else "out" end, padding = 8px } } },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// A press (a move, a press and a release) on `surface` at (`x`, `y`), then a frame.
fn press_at(shell: &mut Shell<'_, '_, Headless>, surface: SurfaceId, x: f32, y: f32) {
    for action in [PointerAction::Move, PointerAction::Down, PointerAction::Up] {
        pointer_event(shell, surface, action, x, y);
    }
    shell.tree.settle();
    shell.frame();
}

/// A panel whose content grows keeps its surface name and its surface, takes the new size, and still gets the pointer
/// leave, so its `on_hover(false)` runs (#269, as on Wayland, where a surface is resized and not opened again).
#[test]
fn a_panel_that_grows_keeps_its_name_and_its_hover() {
    with_source(GROWING_PANEL_PROGRAM, |shell| {
        let bar = shell.render.open[0].id;
        let (x, y) = button_centre(shell, 0);
        press_at(shell, bar, x, y);
        assert_eq!(shell.render.open.len(), 2, "the panel opened");
        let (panel, name) = (shell.render.open[1].id, shell.render.open[1].name.clone());
        assert_eq!(name, "panel-1");
        run_motion(shell);
        let (x, y) = button_centre(shell, 1);
        press_at(shell, bar, x, y);
        assert_eq!(shell.render.open.len(), 2, "the panel is still open");
        assert_eq!(shell.render.open[1].id, panel, "the panel is resized, not opened again");
        assert_eq!(shell.render.open[1].name, "panel-1", "the panel keeps its name");
        assert_eq!((shell.render.open[1].desc.width, shell.render.open[1].desc.height), (120.0, 90.0));
        pointer_event(shell, panel, PointerAction::Move, 20.0, 10.0);
        shell.tree.settle();
        shell.frame();
        assert!(
            texts(shell.render.open[1].view.root().expect("a frame")).contains(&"in".to_string()),
            "the hover reaches it"
        );
        pointer_event(shell, panel, PointerAction::Leave, 0.0, 0.0);
        shell.tree.settle();
        shell.frame();
        assert!(
            texts(shell.render.open[1].view.root().expect("a frame")).contains(&"out".to_string()),
            "the leave after the resize runs on_hover(false)"
        );
    });
}

/// The chord that gives a lock program up (ADR 0117, #309): Ctrl+Alt+Escape, not a repeat, on a lock surface only.
#[test]
fn the_rescue_chord_is_ctrl_alt_escape_on_a_lock_surface() {
    let press = |name: &str, ctrl, alt, shift, logo, repeat| KeyPress {
        name: name.to_string(),
        text: String::new(),
        ctrl,
        alt,
        shift,
        logo,
        repeat,
    };
    let lock = kachel_ir::Anchor::Lock;
    assert!(is_rescue_chord(lock, &press("Escape", true, true, false, false, false)));
    assert!(!is_rescue_chord(lock, &press("Escape", true, true, false, false, true)), "a repeat is no chord");
    assert!(!is_rescue_chord(lock, &press("Escape", true, true, true, false, false)), "Shift is a wrong modifier");
    assert!(!is_rescue_chord(lock, &press("Escape", true, true, false, true, false)), "Super is a wrong modifier");
    assert!(!is_rescue_chord(lock, &press("Escape", true, false, false, false, false)), "without Alt it is no chord");
    assert!(!is_rescue_chord(lock, &press("Return", true, true, false, false, false)), "another key is no chord");
    let bar = kachel_ir::Anchor::All;
    assert!(!is_rescue_chord(bar, &press("Escape", true, true, false, false, false)), "no lock surface, no chord");
}

/// A `Text` with a panicking component, which is not drawn: the panic is the rescue's, so the render side gets no error node
/// and the rescue program is the next generation (ADR 0117, #309, step 1a).
#[test]
fn a_panicking_component_shows_no_error_node_when_a_rescue_is_armed() {
    const PANICKING: &str = r#"import "kachel/shell"

fn boom(): string
  panic("boom")
end

component Bar({output})
  Text { text = boom() }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;
    const PLAIN: &str = "pub fn main()\nend\n";
    fn has_error_node(node: &Node) -> bool {
        matches!(node.data.kind, Kind::Error { .. }) || node.children.iter().any(has_error_node)
    }
    let dir = std::env::temp_dir().join(format!("kachel-rescue-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    let fallback = dir.join("fallback.kl");
    fs::write(&file, PANICKING).expect("the program is written");
    fs::write(&fallback, PLAIN).expect("the fallback is written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path: file.clone() }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    let program = lower(&analysis);
    let main = program.main.expect("a main");
    let niri = parse_fake_niri(FAKE).expect("the fake file parses");
    let mut out: Vec<u8> = Vec::new();
    let clock = Clock::Fake(Fake::new(0, 1_000, None));
    let fake = Some(FakeNiri { file: niri, log: None, recorded: Vec::new() });
    let mut runtime = Runtime::with_niri(&program, &mut out, clock, fake).expect("a runtime");
    let mut shell = Shell::new(&mut runtime, &program, Headless::default());
    let rescue = fallback.clone();
    shell.rescue_with(move || {
        let analysis = analyze(&[Arg { display: "fallback.kl".into(), path: rescue }]).expect("the fallback is read");
        lower(&analysis)
    });
    let panics = shell.run(main).expect("main runs");
    assert!(panics.is_empty(), "the rescue prints its panics itself, and returns none: {panics:?}");
    assert!(shell.take_reloaded().is_some(), "the rescue program is the next generation");
    for surface in &shell.render.open {
        if let Some(root) = surface.view.root() {
            assert!(!has_error_node(root), "no error node is presented");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}
