//! The niri sources of a shell (SPEC 9.4, ADR 0027, ADR 0028): a scripted event changes the workspaces it names, the items of
//! those workspaces are updated, and only their bindings run again.

use std::fs;

use kachel_ir::{parse_fake_niri, Clock, Fake, FakeNiri, Runtime};
use kachel_sema::{analyze, Arg};
use kachel_ui::Tree;

/// Three workspaces on DP-1 and one on DP-2. The event focuses workspace 2: workspaces 1 and 2 change, workspace 3 does not.
const FAKE: &str = r#"{
  "outputs": {
    "DP-1": {"name": "DP-1", "make": "Acme", "model": "One", "modes": [], "current_mode": null,
             "is_custom_mode": false, "vrr_supported": false, "vrr_enabled": false,
             "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}}
  },
  "workspaces": [
    {"id": 1, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false, "is_active": true, "is_focused": true, "active_window_id": null},
    {"id": 2, "idx": 2, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null},
    {"id": 3, "idx": 3, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null},
    {"id": 4, "idx": 1, "name": null, "output": "DP-2", "is_urgent": false, "is_active": true, "is_focused": false, "active_window_id": null}
  ],
  "windows": [],
  "events": [{"after_ms": 500, "event": {"WorkspaceActivated": {"id": 2, "focused": true}}}]
}"#;

const PROGRAM: &str = r#"import "kachel/niri"
import "std/array"

fn mark(focused: bool): string
  print("mark")
  if focused then "*" else "-" end
end

component Workspaces({output})
  Column {
    for ws in niri.workspaces |> array.filter(fn(w) w.output == output end) key ws.id do
      Text { text = mark(ws.is_focused) }
    end,
  }
end
"#;

#[test]
fn a_scripted_event_runs_only_the_bindings_of_the_items_that_changed() {
    let dir = std::env::temp_dir().join(format!("kachel-niri-bindings-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    fs::write(&file, PROGRAM).expect("the program is written");
    let analysis = analyze(&[Arg {
        display: "main.kl".into(),
        path: file,
    }])
    .expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    let program = kachel_ir::lower(&analysis);
    let component = program
        .components
        .iter()
        .find(|c| c.name == "Workspaces")
        .expect("Workspaces");
    let fake = parse_fake_niri(FAKE).expect("the fake file parses");
    let clock = Clock::Fake(Fake {
        start: 0,
        until: 1_000,
        zone: None,
    });
    let mut out: Vec<u8> = Vec::new();
    {
        let mut runtime = Runtime::with_niri(&program, &mut out, clock, Some(FakeNiri { file: fake, log: None, recorded: Vec::new() }))
            .expect("a runtime");
        let mut tree = Tree::new(&mut runtime, &program);
        // The props are decoded as the CLI does it: `output` is an `Option[string]`, since a workspace's output is one.
        let given = kachel_ir::decode_props(&program, component, r#"{"output":"DP-1"}"#).expect("the props decode");
        tree.build_root(component, given);
        assert!(tree.panics.is_empty(), "the tree builds: {:?}", tree.panics);
        // The three items of DP-1 are built: three bindings run.
        let panics = tree.run_pending();
        assert!(panics.is_empty(), "no callback panics: {panics:?}");
    }
    let text = String::from_utf8(out).expect("utf-8");
    // The event changes workspaces 1 and 2 (two bindings run); workspace 3 keeps its value and does not run again.
    assert_eq!(text, "mark\nmark\nmark\nmark\nmark\n");
    let _ = fs::remove_dir_all(&dir);
}
