//! The surfaces of a shell, headless (SPEC 10.4, 10.6, ADR 0030): one bar per output, the frame model (a surface is rendered
//! only when it has damage), and a scripted niri event that changes one output's workspaces, which renders only that bar.

use std::fs;

use kachel_ir::{lower, parse_fake_niri, Clock, Fake, FakeNiri, Runtime};
use kachel_render::{DrawList, FontSystem, RenderError};
use kachel_sema::{analyze, Arg};
use kachel_ui::{Headless, Shell, SurfaceBackend, SurfaceDesc, SurfaceId};

/// Two outputs: DP-1 (1920 wide) with three workspaces, and HDMI-A-1 (2560 wide) with one.
const OUTPUTS: &str = r#""outputs": {
    "DP-1": {"name": "DP-1", "make": "Acme", "model": "One", "modes": [], "current_mode": null,
             "is_custom_mode": false, "vrr_supported": false, "vrr_enabled": false,
             "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}},
    "HDMI-A-1": {"name": "HDMI-A-1", "make": "Acme", "model": "Two", "modes": [], "current_mode": null,
                 "is_custom_mode": false, "vrr_supported": false, "vrr_enabled": false,
                 "logical": {"x": 1920, "y": 0, "width": 2560, "height": 1440, "scale": 1.0, "transform": "Normal"}}
  },
  "workspaces": [
    {"id": 1, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false, "is_active": true, "is_focused": true, "active_window_id": null},
    {"id": 2, "idx": 2, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null},
    {"id": 3, "idx": 3, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null},
    {"id": 4, "idx": 1, "name": null, "output": "HDMI-A-1", "is_urgent": false, "is_active": true, "is_focused": false, "active_window_id": null}
  ],
  "windows": [],"#;

/// No scripted events: nothing changes after the start.
fn still() -> String {
    format!("{{{OUTPUTS}\n  \"events\": []}}")
}

/// The event focuses workspace 2 on DP-1: only the bar of DP-1 has damage.
fn focus_on_dp1() -> String {
    format!(
        "{{{OUTPUTS}\n  \"events\": [{{\"after_ms\": 500, \"event\": {{\"WorkspaceActivated\": {{\"id\": 2, \"focused\": true}}}}}}]}}"
    )
}

/// One bar per output (`shell.each_output`), each showing the workspaces of its output.
const PROGRAM: &str = r#"import "kachel/shell"
import "kachel/niri"
import "std/array"

fn mark(focused: bool): string
  if focused then "*" else "-" end
end

component Bar({output})
  Column {
    for ws in niri.workspaces |> array.filter(fn(w) w.output == Some(output) end) key ws.id do
      Text { text = mark(ws.is_focused) }
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// Runs the program with the fake niri `fake` on a headless shell, and returns each open surface's output, frames and width
/// and height in pixels.
fn run_headless(name: &str, fake: &str) -> Vec<(String, u64, u32, u32)> {
    run_headless_until(name, fake, 1_000)
}

/// Points wgpu at lavapipe for the frames of these tests (ADR 0037): once per test process, from `KACHEL_LAVAPIPE_ICD`
/// (set by the devshell). It panics when the variable is missing.
fn use_lavapipe() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let icd = std::env::var("KACHEL_LAVAPIPE_ICD")
            .expect("KACHEL_LAVAPIPE_ICD is not set: run the tests with `nix develop -c cargo test`");
        std::env::set_var("VK_ICD_FILENAMES", icd);
    });
}

/// `run_headless` with the fake clock running until `until` milliseconds.
fn run_headless_until(name: &str, fake: &str, until: i64) -> Vec<(String, u64, u32, u32)> {
    use_lavapipe();
    let dir = std::env::temp_dir().join(format!("kachel-shell-surfaces-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, PROGRAM).expect("the program is written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    let program = lower(&analysis);
    let main = program.main.expect("a main");
    let niri = parse_fake_niri(fake).expect("the fake file parses");
    let clock = Clock::Fake(Fake { start: 0, until, zone: None });
    let mut out: Vec<u8> = Vec::new();
    let result = {
        let mut runtime = Runtime::with_niri(
            &program,
            &mut out,
            clock,
            Some(FakeNiri { file: niri, log: None, recorded: Vec::new() }),
        )
        .expect("a runtime");
        let mut shell = Shell::new(&mut runtime, &program, Headless::default());
        let panics = shell.run(main).expect("main runs");
        assert!(panics.is_empty(), "no panic: {panics:?}");
        shell
            .surfaces()
            .expect("the frames render")
            .iter()
            .map(|s| (s.output.to_string(), s.frames, s.frame.width, s.frame.height))
            .collect::<Vec<_>>()
    };
    let _ = fs::remove_dir_all(&dir);
    assert!(out.is_empty(), "the shell prints nothing: {}", String::from_utf8_lossy(&out));
    result
}

fn frames_of(surfaces: &[(String, u64, u32, u32)], output: &str) -> u64 {
    surfaces.iter().find(|s| s.0 == output).map_or(0, |s| s.1)
}

#[test]
fn two_fake_outputs_open_two_bars_of_their_output_width_and_the_bar_height() {
    let surfaces = run_headless("two_bars", &still());
    assert_eq!(surfaces.len(), 2, "one bar per output: {surfaces:?}");
    let dp1 = surfaces.iter().find(|s| s.0 == "DP-1").expect("a bar on DP-1");
    let hdmi = surfaces.iter().find(|s| s.0 == "HDMI-A-1").expect("a bar on HDMI-A-1");
    assert_eq!((dp1.2, dp1.3), (1920, 30), "DP-1's bar is its width and 30 px tall");
    assert_eq!((hdmi.2, hdmi.3), (2560, 30), "HDMI-A-1's bar is its width and 30 px tall");
}

#[test]
fn with_no_source_changes_each_surface_is_rendered_once() {
    let surfaces = run_headless("counter", &still());
    assert_eq!(frames_of(&surfaces, "DP-1"), 1, "{surfaces:?}");
    assert_eq!(frames_of(&surfaces, "HDMI-A-1"), 1, "{surfaces:?}");
}

/// The idle shell draws nothing as time passes (ADR 0037 amendment, ADR 0063): ten seconds of fake time with no change keep
/// the frame count of each bar at its value after the first frame.
#[test]
fn an_idle_shell_draws_no_frame_as_ten_seconds_pass() {
    let surfaces = run_headless_until("idle_ten_seconds", &still(), 10_000);
    assert_eq!(frames_of(&surfaces, "DP-1"), 1, "{surfaces:?}");
    assert_eq!(frames_of(&surfaces, "HDMI-A-1"), 1, "{surfaces:?}");
}

#[test]
fn a_scripted_event_renders_only_the_bar_whose_workspaces_changed() {
    let surfaces = run_headless("damage", &focus_on_dp1());
    assert_eq!(frames_of(&surfaces, "DP-1"), 2, "DP-1's bar renders again: {surfaces:?}");
    assert_eq!(frames_of(&surfaces, "HDMI-A-1"), 1, "HDMI-A-1's bar is not rendered again: {surfaces:?}");
}

/// A clock bar that needs a frame each second (its timer), on a shell whose GPU cannot draw.
const CLOCK_PROGRAM: &str = r#"import "std/time"
import "kachel/shell"

component Clock({size = 32px})
  Text { text = time.format(time.now(1s), "%H:%M:%S") }
end

pub fn main()
  shell.bar({output = "DP-1", anchor = Top, height = 30px}, Clock {})
end
"#;

/// A backend whose frames the GPU cannot draw: every `present` fails with E0028, as a shell without an adapter would.
struct NoGpu {
    opened: u64,
    presents: u64,
}

impl SurfaceBackend for NoGpu {
    fn open(&mut self, _desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        self.opened += 1;
        Ok(SurfaceId(self.opened))
    }

    fn close(&mut self, _id: SurfaceId) {}

    fn ready(&self, _id: SurfaceId) -> Option<(f32, f32)> {
        Some((1920.0, 30.0))
    }

    fn present(&mut self, _id: SurfaceId, _list: &DrawList, _fonts: &mut FontSystem) -> Result<bool, RenderError> {
        self.presents += 1;
        Err(RenderError::NoAdapter("no adapter in the test".into()))
    }
}

/// Runs the clock bar for five seconds of fake time on the failing backend. Returns the number of presents and the code of
/// the shell's render error. Everything is built here, so that the test can run it on its own thread.
fn run_without_gpu() -> (u64, Option<&'static str>) {
    let dir = std::env::temp_dir().join(format!("kachel-shell-surfaces-{}-no-gpu", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, CLOCK_PROGRAM).expect("the program is written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    let program = lower(&analysis);
    let main = program.main.expect("a main");
    let niri = parse_fake_niri(&still()).expect("the fake file parses");
    let clock = Clock::Fake(Fake { start: 0, until: 5_000, zone: None });
    let mut out: Vec<u8> = Vec::new();
    let result = {
        let mut runtime = Runtime::with_niri(
            &program,
            &mut out,
            clock,
            Some(FakeNiri { file: niri, log: None, recorded: Vec::new() }),
        )
        .expect("a runtime");
        let mut shell = Shell::new(&mut runtime, &program, NoGpu { opened: 0, presents: 0 });
        let panics = shell.run(main).expect("main runs");
        assert!(panics.is_empty(), "no panic: {panics:?}");
        let error = shell.render_error().map(|e| e.code());
        (shell.backend().presents, error)
    };
    let _ = fs::remove_dir_all(&dir);
    result
}

/// The first frame the GPU cannot draw ends the run with its error (ADR 0063 amendment): the clock's timer would draw again
/// each second, so a run that goes on shows more than one present. A regression fails here after ten seconds instead of
/// hanging.
#[test]
fn the_first_frame_the_gpu_cannot_draw_ends_the_run() {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(run_without_gpu());
    });
    let (presents, error) = receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the run with a failing GPU ends within 10 s");
    assert_eq!(presents, 1, "the run ends with its first failed frame");
    assert_eq!(error, Some("E0028"), "the shell keeps the GPU error");
}
