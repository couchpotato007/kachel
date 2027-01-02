//! The shell on a nested niri (ADR 0032 amendment, #260). `scripts/nested-niri.sh` starts niri inside a headless sway,
//! with its own session bus; these tests run `examples/bar` on it and check the bar, a click, the keyboard and the end
//! of the setup. They are skipped with a printed reason when a tool of the setup is not on PATH, as the sway tests are.
//! The tests run one at a time, since each has a compositor pair. Every wait has a timeout, and the setup is ended when
//! a test fails.

use std::collections::HashMap;
use std::fs;
use std::future::poll_fn;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

mod common;

use common::item::offer_at;
use common::player::{Player, State};
use common::wayland::{
    pixel, read_ppm, surfaces, try_surfaces, wait_for, Process, Toplevels, VirtualPointer, BTN_LEFT, BTN_MIDDLE,
    BTN_RIGHT, KACHEL, TIMEOUT,
};
use common::{lavapipe_icd, WithBackend};
use serde_json::Value as Json;
use zbus::export::futures_core::Stream;

use common::nested::*;

/// Copies the directory `from` to `to`, recursively.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("the copy is created");
    for entry in fs::read_dir(from).expect("the directory is read") {
        let entry = entry.expect("the entry is read");
        let target = to.join(entry.file_name());
        // The links of the sample bar's lock program are kept as links (#310).
        if entry.file_type().expect("the type is read").is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(entry.path()).expect("the link is read"), &target)
                .expect("the link is made");
        } else if entry.file_type().expect("the type is read").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("the file is copied");
        }
    }
}

/// The first node with `id` in the JSON `value`, depth first.
fn find_id<'j>(value: &'j Json, id: &str) -> Option<&'j Json> {
    // The props of a component may have an `id` too: only a node has a type.
    if value["id"] == id && value["type"].is_string() {
        return Some(value);
    }
    match value {
        Json::Object(map) => map.values().find_map(|child| find_id(child, id)),
        Json::Array(items) => items.iter().find_map(|child| find_id(child, id)),
        _ => None,
    }
}

/// The ids of all nodes of `value` that start with `prefix`, depth first.
fn ids_with(value: &Json, prefix: &str, out: &mut Vec<String>) {
    if let Some(id) = value["id"].as_str() {
        if id.starts_with(prefix) {
            out.push(id.to_string());
        }
    }
    match value {
        Json::Object(map) => map.values().for_each(|child| ids_with(child, prefix, out)),
        Json::Array(items) => items.iter().for_each(|child| ids_with(child, prefix, out)),
        _ => {}
    }
}

/// The colour of the first `Fill` of the node `id` in the inspector (`props.paint`, `#rrggbbaa`), or None.
fn fill_of(tree: &Json, id: &str) -> Option<[u8; 3]> {
    let fill = find_id(tree, id)?["props"]["paint"].as_array()?.iter().find_map(|paint| paint["Fill"].as_str())?;
    let hex = fill.strip_prefix('#')?.get(..6)?;
    let rgb = u32::from_str_radix(hex, 16).ok()?;
    Some([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8])
}

/// The bounds (x, y, w, h) of the node `id` in the inspector, in output coordinates.
fn bounds_of(tree: &Json, id: &str) -> Option<(f64, f64, f64, f64)> {
    let b = &find_id(tree, id)?["bounds"];
    Some((b["x"].as_f64()?, b["y"].as_f64()?, b["w"].as_f64()?, b["h"].as_f64()?))
}

/// Whether the screenshot of `output` shows the fill of the node `id` just inside its left edge, at its middle, and not
/// that colour at the same x 60 px down (below the bar). The screenshot is written to `shot`.
fn left_edge_shows(setup: &NestedNiri, tree: &Json, id: &str, output: &str, shot: &Path) -> bool {
    let (Some(fill), Some((x, y, _, h))) = (fill_of(tree, id), bounds_of(tree, id)) else {
        return false;
    };
    screenshot(setup, output, shot);
    let bytes = fs::read(shot).expect("the screenshot is read");
    let (width, _, data) = read_ppm(&bytes);
    let (px, py) = (x.ceil() as usize + 1, (y + h / 2.0) as usize);
    near(pixel(data, width, px, py), fill) && !near(pixel(data, width, px, 60), fill)
}

/// The centre, in output coordinates, of the node with `id` (its `bounds`, as the inspector gives them).
fn centre_of(tree: &Json, id: &str) -> Option<(u32, u32)> {
    let node = find_id(tree, id)?;
    let b = &node["bounds"];
    let x = b["x"].as_f64()? + b["w"].as_f64()? / 2.0;
    let y = b["y"].as_f64()? + b["h"].as_f64()? / 2.0;
    Some((x as u32, y as u32))
}

/// Starts `kachel run` on the bar of the setup, with its inspector socket in `app`, and waits until the bar of `output`
/// is drawn. The process ends when the returned guard is dropped.
fn run_bar(setup: &NestedNiri, app: &Path, output: &str) -> (PathBuf, Process) {
    run_program(setup, app, Path::new(BAR), output)
}

/// Like `run_bar`, for the program in the directory `source`, which is copied to `app/bar`.
fn run_program(setup: &NestedNiri, app: &Path, source: &Path, output: &str) -> (PathBuf, Process) {
    copy_dir(source, &app.join("bar"));
    let socket = app.join("inspect.sock");
    let child = setup
        .command(KACHEL)
        .arg("run")
        .with_backend("jit")
        .arg("--inspect-socket")
        .arg(&socket)
        .arg(app.join("bar"))
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .stdout(Stdio::null())
        .stderr(fs::File::create(app.join("kachel.err")).expect("the stderr log is created"))
        .spawn()
        .expect("kachel runs");
    let bar = format!("bar-{output}");
    wait_for("the bar to be drawn on the nested niri", || {
        try_surfaces(&socket).is_some_and(|s| s.get(&bar).is_some_and(|bar| bar.get("root").is_some()))
    });
    (socket, Process(child))
}

/// The indices of the workspaces of `output` in `niri msg -j workspaces`, sorted.
fn niri_indices(setup: &NestedNiri, output: &str) -> Vec<u64> {
    let mut indices: Vec<u64> = setup
        .niri_json(&["workspaces"])
        .as_array()
        .expect("niri lists workspaces")
        .iter()
        .filter(|ws| ws["output"] == output)
        .filter_map(|ws| ws["idx"].as_u64())
        .collect();
    indices.sort();
    indices
}

/// The indices of the workspace buttons of the bar of `output` (`ws-N`), sorted.
fn bar_indices(surfaces: &Json, output: &str) -> Vec<u64> {
    let mut ids = Vec::new();
    ids_with(&surfaces[format!("bar-{output}")]["root"], "ws-", &mut ids);
    let mut indices: Vec<u64> = ids.iter().filter_map(|id| id["ws-".len()..].parse().ok()).collect();
    indices.sort();
    indices
}

/// The id of the focused workspace in niri, on `output`.
fn focused_workspace(setup: &NestedNiri, output: &str) -> Option<u64> {
    setup.niri_json(&["workspaces"]).as_array()?.iter().find(|ws| ws["output"] == output && ws["is_focused"] == true)?
        ["idx"]
        .as_u64()
}

/// A bar with a box that asks for an activation token when it is clicked, and a text that shows the answer: `-` before
/// the first answer, `none` when the compositor gives no token (ADR 0103, point 5 and its Details).
const TOKEN_BAR: &str = r#"import "kachel/shell"

fn show(t: Option[string]): string
  match t
    Some(s) => s
    None => "none"
  end
end

component Bar({output})
  state token = "-"
  Row { height = 60px,
    Box {
      id = "ask", width = 200px, height = 40px, padding = 8px, paint = [Fill(#334155ff)],
      on_click = fn()
        shell.activation_token(fn(t) token = show(t) end)
      end,
      Text { id = "ask-label", text = "ask" },
    },
    Text { id = "token", text = token },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The app id of the focused window in niri, if one is focused.
fn focused_app(setup: &NestedNiri) -> Option<String> {
    let windows = setup.niri_json(&["windows"]);
    windows.as_array()?.iter().find(|w| w["is_focused"] == true)?["app_id"].as_str().map(str::to_string)
}

/// The id in niri of the window with `app_id`, if niri lists it.
fn window_id(setup: &NestedNiri, app_id: &str) -> Option<u64> {
    let windows = setup.niri_json(&["windows"]);
    windows.as_array()?.iter().find(|w| w["app_id"] == app_id)?["id"].as_u64()
}

/// The text of the node `token` of the bar, which shows the last answer of the program.
fn token_text(socket: &Path) -> Option<String> {
    let tree = try_surfaces(socket)?;
    find_id(&tree, "token")?["props"]["text"].as_str().map(str::to_string)
}

/// A press and a release of the left button at the centre of the node `id` of the bar.
fn click_node(pointer: &mut VirtualPointer, socket: &Path, id: &str) {
    let at = centre_of(&surfaces(socket), id).expect("the node is on the bar");
    pointer.move_to(at.0, at.1, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
}

/// A press and a release of the left button at the centre of the node `id` of the panel of the bar. The bounds of a
/// panel's nodes are in the panel's own surface; its `position` is in the output (the inspector's `tree`).
fn click_panel_node(pointer: &mut VirtualPointer, socket: &Path, id: &str) {
    // A panel that has just opened has its nodes before niri has given it a size and they have bounds.
    wait_for("the node of the panel to be laid out", || {
        try_surfaces(socket).is_some_and(|tree| {
            panels(&tree)
                .first()
                .and_then(|name| find_id(&tree[name.as_str()], id))
                .is_some_and(|n| n["bounds"].is_object())
        })
    });
    let tree = surfaces(socket);
    let surface = panels(&tree).into_iter().next().expect("a panel is open");
    let panel = &tree[surface.as_str()];
    let (px, py) = (panel["position"]["x"].as_f64(), panel["position"]["y"].as_f64());
    let (px, py) = (px.expect("the panel has a position"), py.expect("the panel has a position"));
    let b = &find_id(panel, id).expect("the node is on the panel")["bounds"];
    let (x, y) = (b["x"].as_f64(), b["y"].as_f64());
    let (w, h) = (b["w"].as_f64(), b["h"].as_f64());
    let at = px + x.expect("the node has bounds") + w.expect("the node has bounds") / 2.0;
    let down = py + y.expect("the node has bounds") + h.expect("the node has bounds") / 2.0;
    pointer.move_to(at as u32, down as u32, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
}

/// Waits until the bar shows a token that is not `before` (and not the start text), and returns it. A bar that shows
/// `none` gives no token: that fails the test.
fn wait_for_token(socket: &Path, before: Option<&str>) -> String {
    wait_for("the click to show a token", || {
        token_text(socket).is_some_and(|text| text != "-" && Some(text.as_str()) != before)
    });
    let token = token_text(socket).expect("the token is shown");
    assert_ne!(token, "none", "the compositor gave the click no token");
    token
}

/// A click on the box of the bar asks niri for an activation token, and the token brings a window of this test to the
/// front (ADR 0103, point 5 and its Details). The counter-check comes first: a made-up token focuses nothing. Then the
/// token of a click, used at once; then the token of another click, used 3 s later, which is recorded and not asserted.
#[test]
fn an_activation_token_from_a_click_brings_a_window_to_the_front() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("token");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    let source = base.join("source");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    fs::create_dir_all(&source).expect("the directory of the program is created");
    fs::write(source.join("main.kl"), TOKEN_BAR).expect("the program is written");
    let (socket, bar) = run_program(&setup, &app, &source, &output);

    // Two windows of this test; the second one opened is the focused one.
    let mut toplevels = Toplevels::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    toplevels.open("kachel.test.a");
    toplevels.open("kachel.test.b");
    wait_for("niri to list both windows, with b focused", || {
        window_id(&setup, "kachel.test.a").is_some()
            && window_id(&setup, "kachel.test.b").is_some()
            && focused_app(&setup).as_deref() == Some("kachel.test.b")
    });
    let (a, b) = (window_id(&setup, "kachel.test.a").unwrap(), window_id(&setup, "kachel.test.b").unwrap());

    // The counter-check: a made-up token focuses nothing. The round trip makes sure niri has read the request first.
    toplevels.activate("made-up-token", 0);
    toplevels.roundtrip();
    sleep(Duration::from_millis(500));
    eprintln!("nested niri: a made-up token: focused {:?}", focused_app(&setup));
    assert_eq!(focused_app(&setup).as_deref(), Some("kachel.test.b"), "a made-up token does not focus a");

    // The token of a click, used at once: a is focused.
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    click_node(&mut pointer, &socket, "ask");
    let first = wait_for_token(&socket, None);
    toplevels.activate(&first, 0);
    toplevels.roundtrip();
    wait_for("niri to focus a with the token of the click", || focused_app(&setup).as_deref() == Some("kachel.test.a"));
    eprintln!(
        "nested niri: the token of a click, used at once ({} bytes): focused {:?}",
        first.len(),
        focused_app(&setup)
    );

    // The token of another click, used 3 s after it: b is focused again first.
    setup.niri_action(&["focus-window", "--id", &b.to_string()]);
    wait_for("niri to focus b again", || focused_app(&setup).as_deref() == Some("kachel.test.b"));
    click_node(&mut pointer, &socket, "ask");
    let later = wait_for_token(&socket, Some(&first));
    sleep(Duration::from_secs(3));
    toplevels.activate(&later, 0);
    toplevels.roundtrip();
    sleep(Duration::from_millis(500));
    eprintln!("nested niri: a token used 3 s after its click (a is {a}, b is {b}): focused {:?}", focused_app(&setup));

    drop(toplevels);
    drop(pointer);
    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

#[test]
fn the_sample_bar_runs_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("bar");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    let (socket, bar) = run_bar(&setup, &app, &output);

    // The workspaces of the bar are those of niri, before and after a window opens and when the focus moves.
    assert_eq!(bar_indices(&surfaces(&socket), &output), niri_indices(&setup, &output), "the bar lists the workspaces");
    let before = niri_indices(&setup, &output);

    // The focused workspace button shows its fill on the screenshot, just inside its left edge, and the same pixel
    // lower down (outside the bar) does not.
    let shot = app.join("bar.ppm");
    let accent = fill_of(&surfaces(&socket), "ws-1").expect("the focused workspace button has a fill");
    wait_for("the focused workspace button to show its fill on the screenshot", || {
        left_edge_shows(&setup, &surfaces(&socket), "ws-1", &output, &shot)
    });

    // A pointer click on the window demo opens the demo window, which niri lists.
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    let at = centre_of(&surfaces(&socket), "window-demo").expect("the window demo is on the bar");
    pointer.move_to(at.0, at.1, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
    wait_for("the demo window to be listed by niri", || {
        setup.niri_json(&["windows"]).as_array().is_some_and(|ws| ws.iter().any(|w| w["app_id"] == "kachel.demo"))
    });

    // The typed name arrives in the demo window's field, and the greeting shows it. The keys go to the focused window,
    // so the test waits until niri focuses the demo window.
    wait_for("niri to focus the demo window", || {
        setup
            .niri_json(&["windows"])
            .as_array()
            .is_some_and(|ws| ws.iter().any(|w| w["app_id"] == "kachel.demo" && w["is_focused"] == true))
    });
    // The name goes in fast, without a delay between the letters: a letter that a fast sequence loses is a defect
    // (#260).
    type_text(&setup, "Ada Lovelace");
    wait_for("the greeting to show the typed name", || {
        try_surfaces(&socket).is_some_and(|s| {
            find_id(&s, "demo-greeting").is_some_and(|node| node["props"]["text"] == "Hello, Ada Lovelace!")
        })
    });

    // The workspaces follow niri once more: the list changes when the window is on the first one, and the focus moves.
    assert_ne!(niri_indices(&setup, &output), before, "the window on the first workspace adds one to the list");
    wait_for("the bar to list the workspaces of niri", || {
        bar_indices(&surfaces(&socket), &output) == niri_indices(&setup, &output)
    });
    let focused = focused_workspace(&setup, &output);
    setup.niri_action(&["focus-workspace-down"]);
    wait_for("niri to move the focus to another workspace", || focused_workspace(&setup, &output) != focused);
    // The bar follows: the focused fill moves to the other button, on the inspector and on the screenshot.
    wait_for("the bar to move the focused fill to ws-2", || {
        let tree = surfaces(&socket);
        fill_of(&tree, "ws-2").is_some_and(|fill| near(fill, accent))
            && fill_of(&tree, "ws-1").is_some_and(|fill| !near(fill, accent))
            && left_edge_shows(&setup, &tree, "ws-2", &output, &shot)
    });

    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

/// The id of the tray button of the bar: the first node whose id starts with `tray--`, the button of an item.
fn tray_button(tree: &Json) -> Option<String> {
    let mut ids = Vec::new();
    ids_with(tree, "tray--", &mut ids);
    ids.into_iter().next()
}

/// Whether the bar shows an attention dot of a tray button.
fn tray_dot_shown(tree: &Json) -> bool {
    let mut ids = Vec::new();
    ids_with(tree, "tray-dot--", &mut ids);
    !ids.is_empty()
}

/// Moves the pointer to the centre of the node `id` of the bar, and waits until the bar says that the node is hovered.
fn point_at(pointer: &mut VirtualPointer, socket: &Path, id: &str) {
    let at = centre_of(&surfaces(socket), id).expect("the node is on the bar");
    pointer.move_to(at.0, at.1, OUTPUT_SIZE);
    wait_for("the pointer to hover the node", || {
        try_surfaces(socket).is_some_and(|tree| find_id(&tree, id).is_some_and(|node| node["hovered"] == true))
    });
}

/// A press and a release of `button` on the node `id` of the bar.
fn press_button_at(pointer: &mut VirtualPointer, socket: &Path, id: &str, button: u32) {
    point_at(pointer, socket, id);
    pointer.press_button(button);
    pointer.release_button(button);
}

/// Sets the status of the test's item and sends `NewStatus` of it, as an item does when its status changes.
fn set_status(client: &zbus::Connection, item: &common::item::Item, status: &str) {
    *item.status.lock().expect("the status") = status.to_string();
    zbus::block_on(client.emit_signal(
        None::<&str>,
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
        "NewStatus",
        &(status,),
    ))
    .expect("NewStatus is sent");
}

/// The tray of the sample bar on the nested niri (ADR 0105, #271): an item that the test offers on the setup's bus is
/// shown only when it is active, with its first letter; its attention dot comes and goes with its status; a click of
/// each button sends its call after the token, the wheel sends `Scroll`; and the button goes when the item's connection
/// ends. The status changes and the signal are the item's own, which a test double of the fake bus cannot make.
#[test]
fn the_sample_bar_shows_the_tray_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("tray");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    let (socket, bar) = run_bar(&setup, &app, &output);

    // The item is offered passive, and registered with the watcher that the bar owns (its path of the sender).
    let address = setup.var("DBUS_SESSION_BUS_ADDRESS").to_string();
    let (client, item) = offer_at(&address, None, "Alpha");
    *item.status.lock().expect("the status") = "Passive".to_string();
    zbus::block_on(client.call_method(
        Some("org.kde.StatusNotifierWatcher"),
        "/StatusNotifierWatcher",
        Some("org.kde.StatusNotifierWatcher"),
        "RegisterStatusNotifierItem",
        &("/StatusNotifierItem",),
    ))
    .expect("the bar answers the registration");
    wait_for("the bar to read the item's title", || item.reads.load(Ordering::SeqCst) > 0);
    assert!(tray_button(&surfaces(&socket)).is_none(), "a passive item is not shown");

    // Active: the button comes with the letter of its title, and its colour is on the screenshot.
    set_status(&client, &item, "Active");
    wait_for("the bar to show the button of the item", || tray_button(&surfaces(&socket)).is_some());
    let button = tray_button(&surfaces(&socket)).expect("the button is shown");
    let letter = button.replacen("tray--", "tray-letter--", 1);
    assert_eq!(find_id(&surfaces(&socket), &letter).expect("the letter is shown")["props"]["text"], "A");
    let shot = app.join("tray.ppm");
    wait_for("the button to show its colour on the screenshot", || {
        left_edge_shows(&setup, &surfaces(&socket), &button, &output, &shot)
    });

    // Attention: the dot comes, and goes when the item is active again.
    set_status(&client, &item, "NeedsAttention");
    wait_for("the attention dot of the button", || tray_dot_shown(&surfaces(&socket)));
    set_status(&client, &item, "Active");
    wait_for("the attention dot to go", || !tray_dot_shown(&surfaces(&socket)));

    // The clicks: each call comes after a token that is not empty; the wheel is a `Scroll`, 120 px down are two notches
    // of 48 px and the sign is up and left positive.
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    press_button_at(&mut pointer, &socket, &button, BTN_LEFT);
    wait_for("the activation of the button", || item_calls(&item).iter().any(|c| c == "Activate 0 0"));
    press_button_at(&mut pointer, &socket, &button, BTN_MIDDLE);
    wait_for("the secondary activation of the button", || {
        item_calls(&item).iter().any(|c| c == "SecondaryActivate 0 0")
    });
    press_button_at(&mut pointer, &socket, &button, BTN_RIGHT);
    wait_for("the menu of the button", || item_calls(&item).iter().any(|c| c == "ContextMenu 0 0"));
    point_at(&mut pointer, &socket, &button);
    pointer.scroll_y(120.0);
    wait_for("the scroll of the button", || item_calls(&item).iter().any(|c| c == "Scroll -240 vertical"));
    let calls = item_calls(&item);
    // The wheel asks for no token: only the three clicks come after one.
    let clicks = ["Activate ", "SecondaryActivate ", "ContextMenu "];
    for (at, call) in calls.iter().enumerate().filter(|(_, c)| clicks.iter().any(|k| c.starts_with(k))) {
        assert!(at > 0 && calls[at - 1].starts_with("Token "), "the token comes before `{call}`: {calls:?}");
        assert!(calls[at - 1].len() > "Token ".len(), "the token of `{call}` is not empty: {calls:?}");
    }

    // The connection of the item ends: its button goes.
    drop(client);
    wait_for("the button to go with the connection", || tray_button(&surfaces(&socket)).is_none());

    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

/// The menu of the test's item: four entries, the third a submenu of two (ADR 0105, #272).
fn give_test_menu(item: &common::item::Item) {
    item.give_menu(&[(1, Some("Open")), (2, None), (3, Some("More")), (4, Some("Quit"))], false);
    item.give_submenu(3, &[(31, "Inner"), (32, "Second")]);
}

/// Whether a menu of the tray is on the bar's tree: a row of a menu is in one of the popups.
fn menu_shown(socket: &Path) -> bool {
    try_surfaces(socket).is_some_and(|tree| {
        let mut ids = Vec::new();
        ids_with(&tree, "menu-entry-", &mut ids);
        !ids.is_empty()
    })
}

/// Whether a submenu of the tray menu is shown: a level of a submenu is in one of the popups.
fn submenu_shown(socket: &Path) -> bool {
    try_surfaces(socket).is_some_and(|tree| {
        let mut ids = Vec::new();
        ids_with(&tree, "menu-level-", &mut ids);
        !ids.is_empty()
    })
}

/// The popup and the node `id` of a menu, when one of the popups has that node.
fn menu_node<'j>(tree: &'j Json, id: &str) -> Option<(&'j Json, &'j Json)> {
    tree.as_object()?.values().filter(|s| s["kind"] == "popup").find_map(|s| find_id(s, id).map(|n| (s, n)))
}

/// Whether the row `id` of a menu is selected: the fill of the row is not transparent.
fn row_selected(socket: &Path, id: &str) -> bool {
    try_surfaces(socket).is_some_and(|tree| {
        menu_node(&tree, id).is_some_and(|(_, node)| node["props"]["paint"][0]["Fill"] != "#00000000")
    })
}

/// A key of the keyboard, as `wtype` sends it to the focused surface of the nested niri.
fn press_key(setup: &NestedNiri, key: &str) {
    let out = setup.command("wtype").args(["-k", key]).output().expect("wtype runs");
    assert!(out.status.success(), "wtype -k {key} works");
}

/// A press and a release of the left button at the centre of the row `id` of a menu. The bounds of a popup's nodes are
/// in the popup's own surface; its `position` is in the output, as the bar's is (the inspector's `tree`).
fn click_menu_node(pointer: &mut VirtualPointer, socket: &Path, id: &str) {
    // A popup that has just opened has its nodes before niri has given it a size and they have bounds.
    wait_for("the row of the menu to be laid out", || {
        try_surfaces(socket).is_some_and(|tree| menu_node(&tree, id).is_some_and(|(_, n)| n["bounds"].is_object()))
    });
    let tree = surfaces(socket);
    let (surface, node) = menu_node(&tree, id).expect("the row is on a menu");
    let (px, py) = (surface["position"]["x"].as_f64(), surface["position"]["y"].as_f64());
    let (px, py) = (px.expect("the popup has a position"), py.expect("the popup has a position"));
    let b = &node["bounds"];
    let at = px + b["x"].as_f64().expect("bounds") + b["w"].as_f64().expect("bounds") / 2.0;
    let down = py + b["y"].as_f64().expect("bounds") + b["h"].as_f64().expect("bounds") / 2.0;
    pointer.move_to(at as u32, down as u32, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
}

/// The menu calls that the test's item got so far (`Event ID EVENT`, `AboutToShow ID`, `GetLayout`).
fn menu_calls(item: &common::item::Item) -> Vec<String> {
    item.menu.calls.lock().expect("the menu calls").clone()
}

/// The tray menu on the nested niri (ADR 0105, #272): a right click opens the menu of the test's item on the bar, and
/// the keys move through it (Down selects, Right opens the submenu, which gets the keys, and Return chooses its entry:
/// the item gets a token and the entry is clicked). Then a pointer click on an entry chooses it, a press on a window
/// outside the menu closes it, and the item's connection ending while its menu is open takes the menu away.
#[test]
fn a_tray_menu_is_used_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("tray-menu");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    let (socket, bar) = run_bar(&setup, &app, &output);

    // The item is offered with its menu, and registered with the watcher of the bar.
    let address = setup.var("DBUS_SESSION_BUS_ADDRESS").to_string();
    let (client, item) = offer_at(&address, None, "Alpha");
    give_test_menu(&item);
    zbus::block_on(client.call_method(
        Some("org.kde.StatusNotifierWatcher"),
        "/StatusNotifierWatcher",
        Some("org.kde.StatusNotifierWatcher"),
        "RegisterStatusNotifierItem",
        &("/StatusNotifierItem",),
    ))
    .expect("the bar answers the registration");
    set_status(&client, &item, "Active");
    wait_for("the button of the item", || tray_button(&surfaces(&socket)).is_some());
    let button = tray_button(&surfaces(&socket)).expect("the button is shown");
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    // The first motion of a pointer is not passed on until the bar has it: a motion to its corner comes first.
    pointer.move_to(5, 5, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));

    // The keys: Down selects the first entry, Down the submenu entry `More`, Right opens its submenu (whose first entry
    // is selected, as the keys opened it), Down selects `Second`, and Return chooses it.
    press_button_at(&mut pointer, &socket, &button, BTN_RIGHT);
    wait_for("the menu", || menu_shown(&socket));
    // The popup is in the tree before niri has it: a key right now would still go to the window.
    sleep(Duration::from_millis(300));
    press_key(&setup, "Down");
    wait_for("the first entry is selected", || row_selected(&socket, "menu-entry-1"));
    press_key(&setup, "Down");
    wait_for("the submenu entry is selected", || row_selected(&socket, "menu-entry-3"));
    press_key(&setup, "Right");
    wait_for("the submenu", || submenu_shown(&socket));
    sleep(Duration::from_millis(300));
    wait_for("the first entry of the submenu is selected", || row_selected(&socket, "menu-entry-31"));
    press_key(&setup, "Down");
    wait_for("the second entry of the submenu is selected", || row_selected(&socket, "menu-entry-32"));
    press_key(&setup, "Return");
    wait_for("the choice of the second entry", || menu_calls(&item).iter().any(|c| c == "Event 32 clicked"));
    wait_for("the menu to go after the choice", || !menu_shown(&socket));
    assert!(
        item_calls(&item).iter().any(|c| c.starts_with("Token ") && c.len() > "Token ".len()),
        "the item got a token before the choice: {:?}",
        item_calls(&item)
    );

    // A pointer choice: the menu opens again, and a click on `Open` chooses it.
    press_button_at(&mut pointer, &socket, &button, BTN_RIGHT);
    wait_for("the menu again", || menu_shown(&socket));
    click_menu_node(&mut pointer, &socket, "menu-entry-1");
    wait_for("the choice of the first entry", || menu_calls(&item).iter().any(|c| c == "Event 1 clicked"));
    wait_for("the menu to go after the click", || !menu_shown(&socket));

    // A press on a window outside the menu closes it: the window is opened first, the menu is open, and then the press.
    let mut toplevels = Toplevels::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    toplevels.open("kachel.test.a");
    wait_for("the window has the focus", || focused_app(&setup).as_deref() == Some("kachel.test.a"));
    press_button_at(&mut pointer, &socket, &button, BTN_RIGHT);
    wait_for("the menu before the press outside", || menu_shown(&socket));
    sleep(Duration::from_millis(300));
    pointer.move_to(600, 500, OUTPUT_SIZE);
    sleep(Duration::from_millis(100));
    pointer.press();
    pointer.release();
    wait_for("the press on the window closes the menu", || !menu_shown(&socket));
    drop(toplevels);

    // The item's connection ends while its menu is open: the menu goes with it. The first motion back to the bar after
    // the window had the pointer is not passed on, as at the start, so the bar gets a motion to its corner first.
    pointer.move_to(5, 5, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    press_button_at(&mut pointer, &socket, &button, BTN_RIGHT);
    wait_for("the menu before the connection ends", || menu_shown(&socket));
    drop(client);
    wait_for("the menu to go with the connection", || !menu_shown(&socket));

    drop(pointer);
    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

/// The calls that the test's item got so far.
fn item_calls(item: &common::item::Item) -> Vec<String> {
    item.calls.lock().expect("the calls").clone()
}

/// The notification service of the setup's bus, as the test program calls it.
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

/// A signal of the service as the test gets it: its member, the notification id and the text (the action key or the
/// activation token).
type Signal = (String, u32, String);

/// A connection to the session bus of the setup, for the calls of the test program.
fn bus_of(setup: &NestedNiri) -> zbus::Connection {
    let address = setup.var("DBUS_SESSION_BUS_ADDRESS").to_string();
    zbus::block_on(async {
        zbus::connection::Builder::address(address.as_str())
            .build()
            .await
            .expect("the test connects to the setup's bus")
    })
}

/// Listens on `bus` in a thread for the signals of the service with an id and a text (`ActionInvoked`,
/// `ActivationToken`), and sends them in the order they come. Other signals do not match and are skipped.
fn listen(bus: &zbus::Connection) -> mpsc::Receiver<Signal> {
    let (tx, rx) = mpsc::channel();
    let bus = bus.clone();
    thread::spawn(move || {
        zbus::block_on(async move {
            let rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface(NOTIFICATIONS)
                .build()
                .expect("the rule is valid");
            let mut stream =
                zbus::MessageStream::for_match_rule(rule, &bus, None).await.expect("the signals are listened to");
            while let Some(Ok(message)) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let Some(member) = message.header().member().map(|m| m.to_string()) else { continue };
                let Ok((id, text)) = message.body().deserialize::<(u32, String)>() else { continue };
                if tx.send((member, id, text)).is_err() {
                    return;
                }
            }
        })
    });
    rx
}

/// The next `count` signals from `signals`, for at most `TIMEOUT`. Panics with the ones that came when the time is up.
fn signals_within(signals: &mpsc::Receiver<Signal>, count: usize) -> Vec<Signal> {
    let deadline = Instant::now() + TIMEOUT;
    let mut got = Vec::new();
    while got.len() < count {
        match signals.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(signal) => got.push(signal),
            Err(_) => panic!("{count} signals did not come within {TIMEOUT:?}; the ones that came: {got:?}"),
        }
    }
    got
}

/// `Notify` as the test program sends it (app `rex-rune`, no expiry); the id that the service answers. `replaces` is 0
/// for a new notification.
fn notify(
    bus: &zbus::Connection,
    replaces: u32,
    summary: &str,
    actions: &[&str],
    hints: HashMap<&str, zbus::Variant<'_>>,
) -> u32 {
    let actions: Vec<String> = actions.iter().map(|action| action.to_string()).collect();
    let reply = zbus::block_on(bus.call_method(
        Some(NOTIFICATIONS),
        NOTIFICATIONS_PATH,
        Some(NOTIFICATIONS),
        "Notify",
        &("rex-rune", replaces, "", summary, "sent by the test", actions, hints, -1i32),
    ))
    .expect("Notify is answered");
    reply.body().deserialize::<u32>().expect("the id is read")
}

/// The hints of a critical notification with a picture of 64 by 64 pixels (`image-data`) and urgency 2.
fn critical_hints() -> HashMap<&'static str, zbus::Variant<'static>> {
    let pixels = [0x30u8, 0x90, 0xd0, 0xff].repeat(64 * 64);
    let mut hints = HashMap::new();
    hints.insert("image-data", image_data(64, 64, pixels));
    hints.insert("urgency", zbus::Variant::from(2u8));
    hints
}

/// The hint `image-data`: a `(iiibiiay)` struct of the width, height, rowstride, alpha, 8 bits a sample, 4 channels and
/// the bytes.
fn image_data(width: i32, height: i32, data: Vec<u8>) -> zbus::Variant<'static> {
    zbus::Variant::new((width, height, width * 4, true, 8i32, 4i32, data))
}

/// The ids of the toasts on the panels of the bar: the nodes `toast-N`, where N is a notification id. The bar's own
/// tree holds the panel's nodes too, so only the panels are searched.
fn toast_ids(tree: &Json) -> Vec<u32> {
    let mut ids = Vec::new();
    for panel in panels(tree) {
        ids_with(&tree[panel.as_str()], "toast-", &mut ids);
    }
    ids.iter().filter_map(|id| id["toast-".len()..].parse().ok()).collect()
}

/// The names of the panels of the bar (`panel-N`) in the inspector.
fn panels(tree: &Json) -> Vec<String> {
    let Some(map) = tree.as_object() else { return Vec::new() };
    map.keys().filter(|name| name.starts_with("panel-")).cloned().collect()
}

/// The brightest pixel (the sum of its channels) of the screenshot in `file` inside the box `(x, y, w, h)`. A toast has
/// light text on a card that is as dark as the wallpaper, so the text is what shows it.
fn brightest_in(file: &Path, (x, y, w, h): (f64, f64, f64, f64)) -> u32 {
    let bytes = fs::read(file).expect("the screenshot is read");
    let (width, height, data) = read_ppm(&bytes);
    let (x0, y0) = (x.max(0.0) as usize, y.max(0.0) as usize);
    let (x1, y1) = (((x + w) as usize).min(width), ((y + h) as usize).min(height));
    let mut brightest = 0;
    for py in y0..y1 {
        for px in x0..x1 {
            let [r, g, b] = pixel(data, width, px, py);
            brightest = brightest.max(u32::from(r) + u32::from(g) + u32::from(b));
        }
    }
    brightest
}

/// The sample bar on the nested niri shows the toasts of notifications (ADR 0103, #269). `notify-send` shows one with a
/// button, and the button ends it with its key. The test program sends a critical one with a picture and a default
/// action, replaces it, and a click on it gives the activation token before the action: the token brings its window
/// to the front. The program withdraws a third one, and its toast goes with the panel. All of it on the bus of the
/// setup.
#[test]
fn the_sample_bar_shows_toasts_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("toasts");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    let (socket, bar) = run_bar(&setup, &app, &output);
    let bus = bus_of(&setup);
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    assert!(panels(&surfaces(&socket)).is_empty(), "there is no panel before a notification");

    // Step 1: notify-send shows a toast with a button; the button ends notify-send with its key. The first
    // notification of the setup's bus is id 1.
    let before = app.join("before.ppm");
    screenshot(&setup, &output, &before);
    let mut command = setup.command("notify-send");
    command
        .args(["--action=yes=Yes", "--wait", "Build", "finished"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut sent = Process(command.spawn().expect("notify-send runs"));
    wait_for("the toast of notify-send", || {
        try_surfaces(&socket).is_some_and(|tree| {
            find_id(&tree, "toast-title-1").is_some_and(|node| node["props"]["text"] == "Build")
                && find_id(&tree, "toast-action-1-yes").is_some()
        })
    });
    let after = app.join("after.ppm");
    // The panel of TopRight is at the top right of the output, below the bar. The bounds of its nodes are in the
    // panel's own surface, so the place is the corner of the output.
    let corner = (f64::from(OUTPUT_SIZE.0) - 420.0, 40.0, 420.0, 160.0);
    wait_for("the toast to be drawn at its place on the screenshot", || {
        screenshot(&setup, &output, &after);
        brightest_in(&after, corner) > brightest_in(&before, corner) + 150
    });
    assert_eq!(panels(&surfaces(&socket)).len(), 1, "one panel holds the toast");
    click_panel_node(&mut pointer, &socket, "toast-action-1-yes");
    wait_for("notify-send to end after the button", || sent.0.try_wait().ok().flatten().is_some());
    let mut out = String::new();
    sent.0.stdout.take().expect("the stdout is piped").read_to_string(&mut out).expect("the stdout is read");
    assert_eq!(out.trim(), "yes", "notify-send prints the key of the button");
    wait_for("the toast and the panel to go after the button", || {
        try_surfaces(&socket).is_some_and(|tree| toast_ids(&tree).is_empty() && panels(&tree).is_empty())
    });

    // Step 2: the program sends a critical notification with a picture and a default action, and replaces it. Its
    // window is kachel.test.a; kachel.test.b has the focus.
    let mut toplevels = Toplevels::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    toplevels.open("kachel.test.a");
    toplevels.open("kachel.test.b");
    wait_for("niri to focus kachel.test.b", || focused_app(&setup).as_deref() == Some("kachel.test.b"));
    let signals = listen(&bus);
    let id = notify(&bus, 0, "Pixels", &["default", "Open"], critical_hints());
    wait_for("the critical toast with its picture", || {
        try_surfaces(&socket).is_some_and(|tree| {
            find_id(&tree, &format!("toast-title-{id}")).is_some_and(|node| node["props"]["text"] == "Pixels")
                && find_id(&tree, &format!("toast-picture-{id}")).is_some()
        })
    });
    let again = notify(&bus, id, "Pixels, replaced", &["default", "Open"], critical_hints());
    assert_eq!(again, id, "the replacement keeps the id");
    wait_for("the toast to show its new text", || {
        try_surfaces(&socket).is_some_and(|tree| {
            find_id(&tree, &format!("toast-title-{id}")).is_some_and(|node| node["props"]["text"] == "Pixels, replaced")
        })
    });
    // The bar's tree has the toast before niri has configured the panel that shows it: wait for the panel too.
    wait_for("the panel to be open", || try_surfaces(&socket).is_some_and(|tree| !panels(&tree).is_empty()));
    assert_eq!(toast_ids(&surfaces(&socket)), vec![id], "one toast, with the replaced id");

    // A click on the toast: the token comes first, then the default action, both for the id; the program activates
    // kachel.test.a with the token, and niri focuses it.
    click_panel_node(&mut pointer, &socket, &format!("toast-{id}"));
    let got = signals_within(&signals, 2);
    assert_eq!(got[0].0, "ActivationToken", "the token comes before the action: {got:?}");
    assert_eq!(got[1].0, "ActionInvoked", "the action comes after the token: {got:?}");
    assert!(got.iter().all(|signal| signal.1 == id), "both signals are for the notification: {got:?}");
    assert_eq!(got[1].2, "default", "the click chose the default action");
    assert!(!got[0].2.is_empty(), "the token is not empty");
    toplevels.activate(&got[0].2, 0);
    toplevels.roundtrip();
    wait_for("niri to focus kachel.test.a with the token", || focused_app(&setup).as_deref() == Some("kachel.test.a"));
    wait_for("the toast to go after its action", || {
        try_surfaces(&socket).is_some_and(|tree| toast_ids(&tree).is_empty())
    });

    // Step 3: the program withdraws a third notification with CloseNotification; its toast goes, and so does the panel.
    let third = notify(&bus, 0, "Third", &[], HashMap::new());
    wait_for("the third toast", || try_surfaces(&socket).is_some_and(|tree| toast_ids(&tree) == vec![third]));
    zbus::block_on(bus.call_method(
        Some(NOTIFICATIONS),
        NOTIFICATIONS_PATH,
        Some(NOTIFICATIONS),
        "CloseNotification",
        &(third,),
    ))
    .expect("CloseNotification is answered");
    wait_for("the third toast and the panel to go", || {
        try_surfaces(&socket).is_some_and(|tree| toast_ids(&tree).is_empty() && panels(&tree).is_empty())
    });

    // Step 4 (#270): the bell opens the history, which takes the place of the toasts. "Do not disturb" is switched on there,
    // so the next notification is kept without a toast; a click on the entry that waits runs its action and closes it.
    let waiting = notify(&bus, 0, "Waiting", &["default", "Open"], critical_hints());
    let has = |id: &str| try_surfaces(&socket).is_some_and(|tree| find_id(&tree, id).is_some());
    wait_for("the dot of the bell", || has("bell-dot"));
    wait_for("the toast that waits", || {
        try_surfaces(&socket).is_some_and(|tree| !panels(&tree).is_empty() && toast_ids(&tree) == vec![waiting])
    });
    click_node(&mut pointer, &socket, "bell");
    let entry = format!("entry-{waiting}");
    // The one panel that is open holds the history: the panel of the toasts has gone.
    wait_for("the history to replace the toasts", || {
        try_surfaces(&socket).is_some_and(|tree| {
            let open = panels(&tree);
            open.len() == 1 && find_id(&tree[open[0].as_str()], &entry).is_some() && toast_ids(&tree).is_empty()
        })
    });
    assert!(!has("bell-dot"), "the history has been seen");
    click_panel_node(&mut pointer, &socket, "history-dnd");
    wait_for("the bell to show do not disturb", || has("bell-off"));
    let quiet = notify(&bus, 0, "Quiet", &[], HashMap::new());
    wait_for("the quiet notification in the history", || has(&format!("entry-{quiet}")));
    // The new entry moves the others down: let the list come to rest before the click.
    sleep(Duration::from_millis(400));
    // What came for the notifications before (they closed) is not what this click sends.
    signals.try_iter().for_each(drop);
    click_panel_node(&mut pointer, &socket, &entry);
    let got = signals_within(&signals, 2);
    assert_eq!((got[0].0.as_str(), got[1].0.as_str()), ("ActivationToken", "ActionInvoked"), "{got:?}");
    assert!(got.iter().all(|signal| signal.1 == waiting), "both signals are for the entry: {got:?}");
    wait_for("the history to close, without a toast for the quiet one", || {
        try_surfaces(&socket).is_some_and(|tree| toast_ids(&tree).is_empty() && panels(&tree).is_empty())
    });

    drop(signals);
    drop(toplevels);
    drop(pointer);
    drop(bus);
    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

/// The processes whose command line or environment names `dir`, found in /proc.
fn processes_naming(dir: &Path) -> Vec<String> {
    let needle = dir.to_string_lossy().into_owned();
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let pid = entry.file_name().to_string_lossy().into_owned();
        if !pid.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let names = |file: &str| {
            fs::read(format!("/proc/{pid}/{file}"))
                .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " "))
                .unwrap_or_default()
        };
        if names("cmdline").contains(&needle) || names("environ").contains(&needle) {
            found.push(format!("{pid}: {}", names("cmdline")));
        }
    }
    found
}

/// Waits until no process names `dir`, for at most ten seconds; returns the ones that remain.
fn wait_for_nothing_naming(dir: &Path) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let found = processes_naming(dir);
        if found.is_empty() || Instant::now() >= deadline {
            return found;
        }
        sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_setup_leaves_nothing_behind() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    // Ended by the guard: the script ends its children with it.
    let base = test_dir("left");
    {
        let setup = NestedNiri::start(&base);
        assert!(!processes_naming(&base).is_empty(), "the setup runs");
        drop(setup);
    }
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "after the guard is dropped");
    remove_test_dir(&base);

    // Killed with SIGKILL: the children end with their script, through PR_SET_PDEATHSIG.
    let base = test_dir("killed");
    let mut setup = NestedNiri::start(&base);
    unsafe { libc::kill(setup.child.id() as libc::pid_t, libc::SIGKILL) };
    let _ = setup.child.wait();
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "after the script is killed");
    remove_test_dir(&base);
}

#[test]
fn the_setup_reports_a_server_that_does_not_start() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("broken");
    let config = base.with_extension("kdl");
    fs::write(&config, "this is not a niri configuration {\n").expect("the broken configuration is written");
    let started = Instant::now();
    let setup = NestedNiri::try_start(&base, Some(&config));
    let why = match setup {
        Ok(_) => panic!("a broken niri configuration gives a setup"),
        Err(why) => why,
    };
    assert!(started.elapsed() < READY, "the script gives up in time");
    assert!(
        why.contains("niri configuration is not valid") && why.contains("niri.log"),
        "the message names the configuration and its log: {why}"
    );
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "a setup that does not start leaves nothing");
    let _ = fs::remove_file(&config);
    remove_test_dir(&base);
}

/// `scripts/nested-niri.sh DIR ARGS` in the background, its stderr in `DIR.err`; it ends with the test process
/// (SIGTERM).
fn script(dir: &Path, args: &[&str]) -> Child {
    let err = fs::File::create(dir.with_extension("err")).expect("the stderr of the script is created");
    Command::new("setpriv")
        .args(["--pdeathsig", "TERM", SCRIPT])
        .arg(dir)
        .args(args)
        .env_remove("NESTED_NIRI_CONFIG")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err)
        .spawn()
        .expect("the setup script starts")
}

#[test]
fn a_command_ends_with_the_setup() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    // The script ends with the exit code of the command, and leaves nothing behind.
    let base = test_dir("exit");
    let status = script(&base, &["--", "sh", "-c", "exit 7"]).wait().expect("the script ends");
    assert_eq!(status.code(), Some(7), "the script ends with the exit code of the command");
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "nothing is left after the command");
    remove_test_dir(&base);

    // SIGTERM while `sleep 100` runs: the script ends within ten seconds, and the command with it.
    let base = test_dir("term");
    let mut child = script(&base, &["--", "sleep", "100"]);
    wait_for("the command to run in the setup", || {
        processes_naming(&base).iter().any(|line| line.split_once(": ").is_some_and(|(_, cmd)| cmd == "sleep 100 "))
    });
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let started = Instant::now();
    loop {
        if child.try_wait().expect("the script is waited for").is_some() {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "the script ends within ten seconds of SIGTERM");
        sleep(Duration::from_millis(100));
    }
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "nothing is left after SIGTERM");
    remove_test_dir(&base);
}

#[test]
fn the_directory_of_the_setup_must_be_short() {
    let base = std::env::temp_dir().join(format!("kn{}-{}", std::process::id(), "x".repeat(80)));
    let status = script(&base, &[]).wait().expect("the script ends");
    assert_eq!(status.code(), Some(2), "a directory of more than 70 bytes is refused with exit code 2");
    let err = fs::read_to_string(base.with_extension("err")).unwrap_or_default();
    assert!(err.contains("too long"), "the message says why: {err}");
    remove_test_dir(&base);
}

/// Two menus that a right click opens: `a` hangs on the bar, `b` in a panel with `keyboard = Exclusive`. `Right` opens a
/// submenu. The text `token` lists what reached them: the keys of the outer menu, those of the inner one with `i-`, and
/// `D1` and `D2` when the outer and the inner one are dismissed.
const MENU_KEYS: &str = r#"import "kachel/shell"

component Menu({say, close})
  state inner = false
  Popup { placement = Below, on_dismiss = fn() say("D1") close() end,
    on_key = fn(k)
      if k.name == "Escape" then false else
        say(k.name)
        if k.name == "Right" then inner = true end
        true
      end
    end,
    Box { id = "outer", width = 100px, height = 30px, paint = [Fill(#334155ff)],
      if inner then
        Popup { placement = Right, on_dismiss = fn() say("D2") inner = false end,
          on_key = fn(k)
            if k.name == "Escape" then false else
              say("i-" .. k.name)
              true
            end
          end,
          Box { id = "inner", width = 100px, height = 30px, paint = [Fill(#ff4155ff)] },
        }
      end,
    },
  }
end

component Bar({output})
  state keys = "-"
  state a = false
  state b = false
  Row { height = 60px, gap = 10px,
    Box { id = "a", width = 100px, height = 40px, paint = [Fill(#334155ff)],
      on_right_click = fn() a = true end,
      if a then Menu { say = fn(s) keys = keys .. s .. "," end, close = fn() a = false end } end,
    },
    Box { id = "b", width = 100px, height = 40px, paint = [Fill(#334155ff)],
      on_right_click = fn() b = true end,
      if b then
        Panel { position = TopRight, keyboard = Exclusive, width = 200px, height = 20px,
          Box { id = "anchor", width = 20px, height = 20px,
            Menu { say = fn(s) keys = keys .. s .. "," end, close = fn() b = false end } },
        }
      end,
    },
    Text { id = "token", text = keys },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The keys of a menu on the nested niri (ADR 0072, #272): a popup that grabs gets them at every opening, whether it hangs
/// on the bar, which has no keyboard otherwise, or in an exclusive panel that opened with it, though niri keeps the focus
/// where it is while a grab lasts. Escape closes level by level, a click on another program's window closes the menu, and
/// then that window has the keyboard again. The menus open several times: the grab used to win the race only sometimes.
#[test]
fn a_menu_gets_the_keys_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("menu-keys");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(app.join("bar")).expect("the program's directory is made");
    fs::write(app.join("bar/main.kl"), MENU_KEYS).expect("the program is written");
    let socket = app.join("inspect.sock");
    let bar = Process(
        setup
            .command(KACHEL)
            .arg("run")
            .with_backend("jit")
            .arg("--inspect-socket")
            .arg(&socket)
            .arg(app.join("bar"))
            .env("VK_ICD_FILENAMES", lavapipe_icd())
            .stdout(Stdio::null())
            .stderr(fs::File::create(app.join("kachel.err")).expect("the log is made"))
            .spawn()
            .expect("kachel starts"),
    );
    let name = format!("bar-{output}");
    wait_for("the bar", || {
        try_surfaces(&socket).is_some_and(|s| s.get(&name).is_some_and(|bar| bar.get("root").is_some()))
    });
    let mut toplevels = Toplevels::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    toplevels.open("kachel.test.a");
    wait_for("the window has the focus", || focused_app(&setup).as_deref() == Some("kachel.test.a"));
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    let shown = || token_text(&socket).unwrap_or_default();
    let popups = || {
        let tree = surfaces(&socket);
        tree.as_object().map_or(0, |all| all.values().filter(|s| s["kind"] == "popup").count())
    };
    for round in 0..6 {
        for id in ["a", "b"] {
            let mut expected = shown();
            let mut key = |key: &str, says: &str| {
                let out = setup.command("wtype").args(["-k", key]).output().expect("wtype runs");
                assert!(out.status.success(), "wtype -k {key} works");
                expected.push_str(says);
                wait_for(&format!("round {round}, menu {id}, {key}: {expected}"), || shown() == expected);
            };
            press_button_at(&mut pointer, &socket, id, BTN_RIGHT);
            wait_for("the menu", || popups() == 1);
            // The popup is in the tree before niri has it: a key right now would still go to the window.
            sleep(Duration::from_millis(300));
            key("Down", "Down,");
            if round % 2 == 0 {
                key("Right", "Right,");
                wait_for("the submenu", || popups() == 2);
                sleep(Duration::from_millis(300));
                key("Up", "i-Up,");
                key("Escape", "D2,");
                key("Escape", "D1,");
            }
            // niri's grab of the pointer ends with the first motion after the menu, which it does not pass on.
            pointer.move_to(600, 500, OUTPUT_SIZE);
            sleep(Duration::from_millis(100));
            if round % 2 == 1 {
                pointer.press();
                pointer.release();
                expected.push_str("D1,");
                wait_for("the click outside closes the menu", || shown() == expected);
            }
            wait_for("the menu is gone", || popups() == 0);
            sleep(Duration::from_millis(200));
            type_text(&setup, "x");
            sleep(Duration::from_millis(200));
            assert_eq!(shown(), expected, "the window has the keyboard again after menu {id}");
        }
    }
    drop(toplevels);
    drop(pointer);
    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

/// The media of the sample bar on the nested niri (ADR 0104, #273): a player that the test offers on the setup's bus
/// shows its button with its title; a click opens its card, whose toggle reaches the player; and the button and the
/// card go when the player's connection ends.
#[test]
fn the_sample_bar_shows_media_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("media");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    let (socket, _bar) = run_bar(&setup, &app, &output);

    // The player is offered on the bus of the setup, and the bar lists it: its button shows its title.
    let address = setup.var("DBUS_SESSION_BUS_ADDRESS").to_string();
    let player = Player::offer(&address, "alpha", State::playing("Alpha Player"));
    wait_for("the bar to show the media button", || find_id(&surfaces(&socket), "media-button").is_some());
    let tree = surfaces(&socket);
    let name = find_id(&tree, "media-name").expect("the title is shown");
    assert_eq!(name["props"]["text"], "Song");

    // A click on the button opens the card; its toggle sends `PlayPause` to the player.
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    press_button_at(&mut pointer, &socket, "media-button", BTN_LEFT);
    wait_for("the card of the player", || find_id(&surfaces(&socket), "media-toggle").is_some());
    click_menu_node(&mut pointer, &socket, "media-toggle");
    wait_for("the toggle to reach the player", || player.recorded().iter().any(|c| c == "PlayPause"));

    // The player's connection ends: the button and the card go with it.
    drop(player);
    wait_for("the media to go from the bar", || find_id(&surfaces(&socket), "media-button").is_none());
    assert!(find_id(&surfaces(&socket), "media-card").is_none(), "the card goes with the player");
}

/// The program of the call test: a state that `bump` changes, shown by the bar (ADR 0111).
const BUMP_BAR: &str = r#"import "kachel/shell"
import "kachel/calls"

state count = 0

fn bump(): int
  count += 1
  count
end

component Bar({output})
  Text { id = "count", text = "count {count}" }
end

pub fn main()
  calls.offer("kachel", "bump", bump)
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// A key binding of niri runs `kachel call` in the nested niri and changes the state of a shell (ADR 0111): the bar shows the
/// count after each press. The key goes to sway, where niri is the focused window, so that niri gets it as from a keyboard: a
/// virtual keyboard on niri itself passes its bindings by.
#[test]
fn a_key_binding_of_niri_calls_a_function_of_the_shell() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("call");
    let app = base.join("app");
    let source = base.join("source");
    let config = base.with_extension("kdl");
    let socket = app.join("inspect.sock");
    let bind = format!(
        "binds {{\n    Escape {{ spawn {KACHEL:?} \"call\" \"--socket\" {:?} \"kachel\" \"bump\"; }}\n}}\n",
        socket.display().to_string()
    );
    fs::write(&config, bind).expect("the binding is written");
    let setup = NestedNiri::try_start(&base, Some(&config)).unwrap_or_else(|why| panic!("no setup: {why}"));
    let output = the_output(&setup);
    fs::create_dir_all(&app).expect("the directory of the app is created");
    fs::create_dir_all(&source).expect("the directory of the program is created");
    fs::write(source.join("main.kl"), BUMP_BAR).expect("the program is written");
    let (socket, bar) = run_program(&setup, &app, &source, &output);
    let count = || {
        try_surfaces(&socket).and_then(|tree| {
            find_id(&tree, "count").and_then(|node| node["props"]["text"].as_str().map(str::to_string))
        })
    };
    wait_for("the bar to show count 0", || count().as_deref() == Some("count 0"));
    for expected in ["count 1", "count 2"] {
        press_escape_on_sway(&setup);
        wait_for("the key to run bump, and the bar to show it", || count().as_deref() == Some(expected));
    }
    drop(bar);
    drop(setup);
    let _ = fs::remove_file(&config);
    remove_test_dir(&base);
}

/// Presses Escape on the sway around the nested niri, whose focused window is niri: for niri it is a key of a keyboard. Only
/// Escape works: `wtype` sends the first key code with a keymap of its own, and niri reads the code with its own keymap, where
/// the first one is Escape. The pauses give sway and niri the time to see the new keyboard.
fn press_escape_on_sway(setup: &NestedNiri) {
    let niri = setup.var("WAYLAND_DISPLAY");
    let sway = fs::read_dir(setup.runtime_dir())
        .expect("the runtime directory is read")
        .filter_map(|entry| entry.expect("the entry is read").file_name().into_string().ok())
        .find(|name| name.starts_with("wayland-") && !name.ends_with(".lock") && name != niri)
        .expect("sway has a display");
    let keys = ["-s", "300", "-k", "Escape", "-s", "300"];
    let out = setup.command("wtype").args(keys).env("WAYLAND_DISPLAY", sway).output().expect("wtype runs");
    assert!(out.status.success(), "wtype works on sway: {}", String::from_utf8_lossy(&out.stderr));
}

/// The bar of the apps test: a button starts the program `kwin-test` of the variable's directory, and its label shows the
/// answer of `apps.start`.
const APPS_BAR: &str = r#"import "kachel/shell"
import "kachel/apps"
import "std/array"

derived shown: [apps.App] = apps.list()

fn show(r: Result[(), string]): string
  match r
    Ok(_) => "started"
    Err(reason) => reason
  end
end

component Bar({output})
  state last = "-"
  Row { height = 60px,
    Box {
      id = "start", width = 200px, height = 40px, padding = 8px, paint = [Fill(#334155ff)],
      on_click = fn() last = show(apps.start("kwin-test", [])) end,
      Text { id = "start-label", text = "start" },
    },
    Text { id = "last", text = last },
    -- The list is empty until the first reading of the directories ends: a start before that is refused.
    Text { id = "count", text = "count {array.fold(shown, 0, fn(n, a) n + 1 end)}" },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The program that `kwin-test.desktop` starts: a window with the app id `kachel.test.apps`.
const APPS_WINDOW: &str = r#"import "kachel/shell"

component Host()
  Column {
    Window { title = "started", app_id = "kachel.test.apps", width = 200px, height = 100px, on_close = fn() end,
      Text { text = "started" } },
  }
end

pub fn main()
  shell.window(Host {})
end
"#;

/// A program of `kachel/apps` on a nested niri (#285, ADR 0112): `apps.start` of a program of the desktop files makes its window
/// appear, and the window stays when the shell that started it is stopped (the program is a child of niri, ADR 0082).
#[test]
fn apps_start_opens_a_window_that_outlives_the_shell_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("apps-start");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    let source = base.join("source");
    let window = base.join("window");
    let apps = base.join("apps");
    for dir in [&app, &source, &window, &apps] {
        fs::create_dir_all(dir).expect("a directory of the test is created");
    }
    fs::write(source.join("main.kl"), APPS_BAR).expect("the bar is written");
    fs::write(window.join("main.kl"), APPS_WINDOW).expect("the window program is written");
    // The program starts the window program through `env`, which sets the software Vulkan driver of the devshell.
    fs::write(
        apps.join("kwin-test.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName=Test Window\nExec=env VK_ICD_FILENAMES={} \"{KACHEL}\" run \"{}\"\n",
            lavapipe_icd(),
            window.display()
        ),
    )
    .expect("the desktop file is written");

    copy_dir(&source, &app.join("bar"));
    let socket = app.join("inspect.sock");
    let child = setup
        .command(KACHEL)
        .arg("run")
        .with_backend("jit")
        .arg("--inspect-socket")
        .arg(&socket)
        .arg(app.join("bar"))
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .env("KACHEL_APP_DIRS", &apps)
        .stdout(Stdio::null())
        .stderr(fs::File::create(app.join("kachel.err")).expect("the stderr log is created"))
        .spawn()
        .expect("kachel runs");
    let bar = Process(child);
    let bar_name = format!("bar-{output}");
    wait_for("the bar to be drawn on the nested niri", || {
        try_surfaces(&socket).is_some_and(|s| s.get(&bar_name).is_some_and(|bar| bar.get("root").is_some()))
    });

    // The first reading of the directories ends on its own thread: the click waits until the list has its program.
    wait_for("the list of the programs to have the program", || {
        find_id(&surfaces(&socket), "count")
            .and_then(|n| n["props"]["text"].as_str().map(str::to_string))
            .is_some_and(|text| text == "count 1")
    });
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    click_node(&mut pointer, &socket, "start");
    sleep(Duration::from_millis(500));
    let label = find_id(&surfaces(&socket), "last").and_then(|n| n["props"]["text"].as_str().map(str::to_string));
    assert_eq!(label.as_deref(), Some("started"), "apps.start answers ok");
    wait_for("the window of the program to appear on niri", || window_id(&setup, "kachel.test.apps").is_some());

    // The shell is stopped: the window that it started is still there.
    drop(pointer);
    drop(bar);
    sleep(Duration::from_secs(2));
    assert!(window_id(&setup, "kachel.test.apps").is_some(), "the window outlives the shell");

    drop(setup);
    remove_test_dir(&base);
}

/// The launcher of the sample bar on a nested niri (#286): a key of niri opens it (`kachel call launcher toggle`), its
/// field has the focus without a click, `wtype` types part of the name of a program, Return starts it, and its window
/// appears. The key is Escape, the one key that `wtype` sends reliably to niri here (`press_escape_on_sway`).
#[test]
fn a_launcher_opens_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("launcher");
    let app = base.join("app");
    let window = base.join("window");
    let apps = base.join("apps");
    let config = base.with_extension("kdl");
    let socket = app.join("inspect.sock");
    let bind = format!(
        "binds {{\n    Escape {{ spawn {KACHEL:?} \"call\" \"--socket\" {:?} \"launcher\" \"toggle\"; }}\n}}\n",
        socket.display().to_string()
    );
    fs::write(&config, bind).expect("the binding is written");
    let setup = NestedNiri::try_start(&base, Some(&config)).unwrap_or_else(|why| panic!("no setup: {why}"));
    let output = the_output(&setup);
    // Written after the setup starts: it clears its directory.
    for dir in [&app, &window, &apps] {
        fs::create_dir_all(dir).expect("a directory of the test is created");
    }
    fs::write(window.join("main.kl"), APPS_WINDOW).expect("the window program is written");
    fs::write(
        apps.join("kwin-test.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName=Test Window\nExec=env VK_ICD_FILENAMES={} \"{KACHEL}\" run \"{}\"\n",
            lavapipe_icd(),
            window.display()
        ),
    )
    .expect("the desktop file is written");

    copy_dir(Path::new(BAR), &app.join("bar"));
    let child = setup
        .command(KACHEL)
        .arg("run")
        .with_backend("jit")
        .arg("--inspect-socket")
        .arg(&socket)
        .arg(app.join("bar"))
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .env("KACHEL_APP_DIRS", &apps)
        .stdout(Stdio::null())
        .stderr(fs::File::create(app.join("kachel.err")).expect("the stderr log is created"))
        .spawn()
        .expect("kachel runs");
    let bar = Process(child);
    let bar_name = format!("bar-{output}");
    wait_for("the bar to be drawn on the nested niri", || {
        try_surfaces(&socket).is_some_and(|s| s.get(&bar_name).is_some_and(|bar| bar.get("root").is_some()))
    });

    // The key opens the launcher; its field has the focus, so the name goes into it without a click.
    press_escape_on_sway(&setup);
    wait_for("the launcher to list the program", || find_id(&surfaces(&socket), "launch-app:kwin-test").is_some());
    type_text(&setup, "Test Win");
    wait_for("the field to show the typed name", || {
        find_id(&surfaces(&socket), "launcher-search").is_some_and(|node| node["field"]["text"] == "Test Win")
    });

    // Return starts the chosen entry: the program's window appears on niri.
    press_key(&setup, "Return");
    wait_for("the window of the program to appear on niri", || window_id(&setup, "kachel.test.apps").is_some());

    drop(bar);
    drop(setup);
    let _ = fs::remove_file(&config);
    remove_test_dir(&base);
}

/// The rows of the clipboard history in `tree`, in tree order (newest first): the ids `clip-N`, not `clip-N-text` and the like.
/// The bar's own surface holds the panel too, so each row is found twice: the first of each id is kept.
fn clip_rows(tree: &Json) -> Vec<String> {
    let mut ids = Vec::new();
    ids_with(tree, "clip-", &mut ids);
    let mut rows: Vec<String> = Vec::new();
    for id in ids.into_iter().filter(|id| !id["clip-".len()..].contains('-')) {
        if !rows.contains(&id) {
            rows.push(id);
        }
    }
    rows
}

#[test]
fn a_clipboard_history_puts_the_older_copy_back_on_the_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("clipboard-history");
    let app = base.join("app");
    let socket = app.join("inspect.sock");
    let config = base.with_extension("kdl");
    let bind = format!(
        "binds {{\n    Escape {{ spawn {KACHEL:?} \"call\" \"--socket\" {:?} \"clipboard\" \"toggle\"; }}\n}}\n",
        socket.display().to_string()
    );
    fs::write(&config, bind).expect("the binding is written");
    let setup = NestedNiri::try_start(&base, Some(&config)).unwrap_or_else(|why| panic!("no setup: {why}"));
    let output = the_output(&setup);
    // Written after the setup starts: it clears its directory.
    fs::create_dir_all(&app).expect("a directory of the test is created");

    copy_dir(Path::new(BAR), &app.join("bar"));
    let child = setup
        .command(KACHEL)
        .arg("run")
        .with_backend("jit")
        .arg("--inspect-socket")
        .arg(&socket)
        .arg(app.join("bar"))
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .stdout(Stdio::null())
        .stderr(fs::File::create(app.join("kachel.err")).expect("the stderr log is created"))
        .spawn()
        .expect("kachel runs");
    let bar = Process(child);
    let bar_name = format!("bar-{output}");
    wait_for("the bar to be drawn on the nested niri", || {
        try_surfaces(&socket).is_some_and(|s| s.get(&bar_name).is_some_and(|bar| bar.get("root").is_some()))
    });

    // The bar records what is copied while it runs. A copy ends the reading of the one before it (ADR 0115, point 4), so the
    // first text is listed before the second copy is made: the key opens the history, and it closes again by the same key.
    wl_copy(&setup, &[], b"first text");
    press_escape_on_sway(&setup);
    wait_for("the first copy to be listed", || clip_rows(&surfaces(&socket)).len() == 1);
    press_escape_on_sway(&setup);
    wait_for("the history to close", || find_id(&surfaces(&socket), "clipboard-search").is_none());
    wl_copy(&setup, &[], b"second text");
    // The key opens the history again; its rows are the copies, the newest on top.
    press_escape_on_sway(&setup);
    let mut rows = Vec::new();
    wait_for("the history to list both copies", || {
        rows = clip_rows(&surfaces(&socket));
        rows.len() == 2
    });
    let (newest, older) = (rows[0].clone(), rows[1].clone());
    // On a display the inspector shows no content: the texts are the placeholder.
    wait_for_text(&socket, &format!("{newest}-text"), |text| text == "<clipboard content>");
    wait_for_text(&socket, &format!("{older}-text"), |text| text == "<clipboard content>");
    // The first row is chosen; Down chooses the older copy, whose row shows its `x`.
    wait_for("the newest copy to be chosen", || find_id(&surfaces(&socket), &format!("{newest}-delete")).is_some());
    press_key(&setup, "Down");
    wait_for("the older copy to be chosen", || find_id(&surfaces(&socket), &format!("{older}-delete")).is_some());
    // Return puts the older copy on the clipboard and closes the history.
    press_key(&setup, "Return");
    wait_for("the history to close", || find_id(&surfaces(&socket), "clipboard-search").is_none());
    wait_for("the older copy to be on the clipboard", || wl_paste(&setup, &["-n"]) == b"first text");

    drop(bar);
    drop(setup);
    let _ = fs::remove_file(&config);
    remove_test_dir(&base);
}

// kachel/audio on a private PipeWire (ADR 0113, #287): `scripts/private-pipewire.sh` starts a private bus, PipeWire and
// WirePlumber with three virtual devices, and no compositor is needed.

/// The setup of `scripts/private-pipewire.sh` (ADR 0113, #287), ready when its `env` file is there. Dropping it ends the
/// setup with SIGTERM, and kills it after ten seconds if it has not ended.
const PIPEWIRE_SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/private-pipewire.sh");

/// The bar of the audio tests: the outputs and the microphones, with their titles and volumes.
const AUDIO_BAR: &str = "import \"kachel/shell\"\nimport \"kachel/audio\"\nimport \"std/array\"\n\n\
fn names(xs: [audio.Device]): string\n  array.fold(xs, \"\", fn(acc, d) if acc == \"\" then \"{d.title} {d.volume}\" else \"{acc} | {d.title} {d.volume}\" end end)\nend\n\n\
pub fn main()\n  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, Panel {})\nend\n\n\
component Panel()\n  Column { gap = 2px,\n    Text { id = \"outputs\", text = names(audio.outputs()) },\n    Text { id = \"microphones\", text = names(audio.microphones()) },\n  }\nend\n";

/// A bar that does not use `kachel/audio`.
const PLAIN_BAR: &str = "import \"kachel/shell\"\n\npub fn main()\n  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, Panel {})\nend\n\ncomponent Panel()\n  Text { id = \"plain\", text = \"plain\" }\nend\n";

/// The tools of the private PipeWire, which are on PATH in the devshell only; prints the first one that is not.
fn pipewire_tools_present() -> bool {
    for tool in ["pipewire", "wireplumber", "wpctl", "dbus-daemon", "setpriv"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the private PipeWire runs in the devshell (`nix develop`)");
            return false;
        }
    }
    true
}

struct PrivatePipewire {
    child: Child,
    env: Vec<(String, String)>,
}

impl PrivatePipewire {
    /// The setup in `dir`, which must be new; panics when it does not get ready.
    fn start(dir: &Path) -> PrivatePipewire {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir).expect("the directory of the setup is created");
        let err = dir.with_extension("err");
        let child = Command::new("setpriv")
            .args(["--pdeathsig", "TERM", PIPEWIRE_SCRIPT])
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(&err).expect("the stderr of the setup is created"))
            .spawn()
            .expect("the setup script starts");
        let mut setup = PrivatePipewire { child, env: Vec::new() };
        let deadline = Instant::now() + READY;
        loop {
            if let Ok(text) = fs::read_to_string(dir.join("env")) {
                setup.env = parse_env(&text);
                return setup;
            }
            if let Ok(Some(status)) = setup.child.try_wait() {
                panic!("the private PipeWire ends with {status}: {}", tail(&err));
            }
            if Instant::now() >= deadline {
                panic!("the private PipeWire is not ready within {READY:?}: {}", tail(&err));
            }
            sleep(Duration::from_millis(100));
        }
    }

    /// A command in the setup's environment.
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        // Without this the outputs are those of the niri of the session that the tests run in, and HEADLESS-1 is not one.
        command.env_remove("WAYLAND_DISPLAY").env_remove("NIRI_SOCKET").env_remove("DISPLAY").env_remove("SWAYSOCK");
        for (name, value) in &self.env {
            command.env(name, value);
        }
        command
    }

    /// `kachel run --headless ARGS` on `main.kl` in `app`, with its inspector socket in `app`; the bar is not waited for.
    fn run(&self, app: &Path, args: &[&str]) -> (PathBuf, Process) {
        let socket = app.join("inspect.sock");
        let child = self
            .command(KACHEL)
            .arg("run")
            .arg("--headless")
            .args(args)
            .arg("--inspect-socket")
            .arg(&socket)
            .arg(app.join("main.kl"))
            .env("VK_ICD_FILENAMES", lavapipe_icd())
            .stdout(Stdio::null())
            .stderr(fs::File::create(app.join("kachel.err")).expect("the stderr log is created"))
            .spawn()
            .expect("kachel runs");
        (socket, Process(child))
    }
}

impl Drop for PrivatePipewire {
    fn drop(&mut self) {
        // SIGTERM: the script ends WirePlumber, PipeWire and the bus, and waits for them.
        unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Writes `main.kl` with `source` into a new `app` directory of `dir`, and returns the directory.
fn audio_app(dir: &Path, source: &str) -> PathBuf {
    let app = dir.join("app");
    fs::create_dir_all(&app).expect("the app directory is created");
    fs::write(app.join("main.kl"), source).expect("the program is written");
    app
}

/// The text of the node `id` of the bar, once it satisfies `accept`.
fn wait_for_text(socket: &Path, id: &str, accept: impl Fn(&str) -> bool) -> String {
    let mut found = String::new();
    wait_for(&format!("the node {id} to show the expected text"), || {
        let text =
            try_surfaces(socket).and_then(|tree| find_id(&tree, id)?["props"]["text"].as_str().map(str::to_string));
        match text {
            Some(text) if accept(&text) => {
                found = text;
                true
            }
            _ => false,
        }
    });
    found
}

/// The maps of the process `pid` name `libpipewire` (its library is loaded by the program's thread, ADR 0113).
fn maps_name_libpipewire(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/maps")).is_ok_and(|maps| maps.contains("libpipewire-0.3"))
}

#[test]
fn kachel_audio_on_the_private_pipewire_shows_its_devices_and_a_volume_set_from_outside() {
    if !pipewire_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("pipewire");
    let setup = PrivatePipewire::start(&dir);
    let app = audio_app(&dir, AUDIO_BAR);
    let (socket, _run) = setup.run(&app, &["--real", "audio"]);

    let outputs = wait_for_text(&socket, "outputs", |text| text.contains("Speakers") && text.contains("Headphones"));
    assert!(!outputs.contains("Mic"), "the microphone is not an output: {outputs}");
    let microphones = wait_for_text(&socket, "microphones", |text| text.contains("Mic"));
    assert!(microphones.starts_with("Mic"), "the microphone is listed: {microphones}");

    // A volume set from outside (wpctl, as the user does) changes the text the next time the list is read.
    let set = setup.command("wpctl").args(["set-volume", "@DEFAULT_AUDIO_SINK@", "0.5"]).status().expect("wpctl runs");
    assert!(set.success(), "wpctl set-volume succeeds");
    let changed = wait_for_text(&socket, "outputs", |text| text.contains(" 0.5"));
    assert!(changed.contains(" 0.5"), "the volume set from outside is shown: {changed}");
}

/// A bar of `kachel/audio` sets (#288): a click on `set` sets the volume of the default output to 0.45, and `result` shows
/// what the set answered. `present` tells when PipeWire has named a default output, so that the click has one to set.
const AUDIO_SET_BAR: &str = r#"import "kachel/shell"
import "kachel/audio"

fn set_output(): string
  match audio.output()
    Some(d) => match audio.set_volume(d.id, 0.45) Ok(_) => "ok" Err(reason) => reason end
    None => "no output"
  end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Panel {})
end

component Panel()
  state last = "-"
  Column { gap = 2px,
    Box {
      id = "set", width = 200px, height = 30px,
      on_click = fn() last = set_output() end,
      Text { id = "set_label", text = "set" },
    },
    Text { id = "result", text = last },
    Text { id = "present", text = match audio.output() Some(_) => "yes" None => "no" end },
  }
end
"#;

/// A volume that `kachel/audio` sets with a click (#288) is the volume that PipeWire keeps: `wpctl get-volume` of the
/// default output reads 0.45 after the set, from outside the shell.
#[test]
fn kachel_audio_sets_a_volume_that_wpctl_reads_on_the_private_pipewire() {
    if !pipewire_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("pipewire_set");
    let setup = PrivatePipewire::start(&dir);
    let app = audio_app(&dir, AUDIO_SET_BAR);
    let (socket, _run) = setup.run(&app, &["--real", "audio"]);
    wait_for_text(&socket, "present", |text| text == "yes");

    let click = Command::new(KACHEL)
        .arg("inspect")
        .arg("--socket")
        .arg(&socket)
        .args(["click", "surface=bar-HEADLESS-1", "node=#set"])
        .output()
        .expect("kachel inspect runs");
    assert!(click.status.success(), "the click is answered: {}", String::from_utf8_lossy(&click.stderr));
    wait_for_text(&socket, "result", |text| text == "ok");

    let mut volume = String::new();
    wait_for("wpctl to read the volume that kachel set", || {
        let out = setup.command("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).output().expect("wpctl runs");
        volume = String::from_utf8_lossy(&out.stdout).to_string();
        volume.contains("0.45")
    });
    assert!(volume.contains("0.45"), "wpctl shows the volume that kachel set: {volume}");
}

#[test]
fn libpipewire_is_loaded_only_by_a_run_that_uses_the_package_with_real_audio() {
    if !pipewire_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("pipewire_maps");
    let setup = PrivatePipewire::start(&dir);

    // A: the package with `--real audio` connects, so the library is loaded.
    let with = audio_app(&dir.join("with"), AUDIO_BAR);
    let (socket, run) = setup.run(&with, &["--real", "audio"]);
    wait_for_text(&socket, "outputs", |text| text.contains("Speakers"));
    assert!(maps_name_libpipewire(run.0.id()), "a run with `--real audio` that uses the package loads libpipewire");

    // B: the same program headless without `--real audio`: no connection, no library.
    let without = audio_app(&dir.join("without"), AUDIO_BAR);
    let (socket, run) = setup.run(&without, &[]);
    wait_for_text(&socket, "outputs", |text| text.is_empty());
    assert!(!maps_name_libpipewire(run.0.id()), "without `--real audio` no library is loaded");

    // C: `--real audio` with a program that does not use the package: the thread starts at the first use, so none is loaded.
    let unused = audio_app(&dir.join("unused"), PLAIN_BAR);
    let (socket, run) = setup.run(&unused, &["--real", "audio"]);
    wait_for_text(&socket, "plain", |text| text == "plain");
    assert!(!maps_name_libpipewire(run.0.id()), "a program that does not use the package loads no library");
}

#[test]
fn without_the_library_the_run_warns_once_and_shows_no_connection_and_ends_with_zero() {
    if !pipewire_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("pipewire_nolib");
    let setup = PrivatePipewire::start(&dir);
    let app = audio_app(
        &dir,
        "import \"kachel/audio\"\n\npub fn main()\n  print(\"connected {audio.connected()}\")\n  print(\"outputs {len(audio.outputs())}\")\nend\n",
    );
    let output = setup
        .command(KACHEL)
        .args(["run", "--headless", "--real", "audio"])
        .arg(app.join("main.kl"))
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .env("LD_LIBRARY_PATH", "")
        .output()
        .expect("kachel runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "the run ends with zero: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "connected false\noutputs 0\n");
    assert_eq!(stderr.matches("warning[W0026]").count(), 1, "one warning that the library is missing: {stderr}");
}

// The sound of the sample bar (#289, ADR 0113): the bar's button and its panel, on a nested niri with a private PipeWire.

/// The volume of the default output in percent, as `wpctl get-volume` gives it (`Volume: 0.50`, with ` [MUTED]` when muted).
fn sink_percent(setup: &NestedNiri) -> u32 {
    let out = setup.command("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).output().expect("wpctl runs");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let volume: f64 = text.split_whitespace().nth(1).expect("wpctl prints the volume").parse().expect("a number");
    (volume * 100.0).round() as u32
}

/// Whether `wpctl get-volume` of the default output says it is muted.
fn sink_muted(setup: &NestedNiri) -> bool {
    let out = setup.command("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).output().expect("wpctl runs");
    String::from_utf8_lossy(&out.stdout).contains("[MUTED]")
}

/// The surface of the sound panel: a panel or a popup whose tree has the node `sound-panel` (a `Panel` of the bar, ADR 0113).
fn sound_surface(tree: &Json) -> Option<String> {
    let map = tree.as_object()?;
    map.keys()
        .find(|name| {
            (name.starts_with("panel-") || name.starts_with("popup-"))
                && find_id(&tree[name.as_str()], "sound-panel").is_some()
        })
        .cloned()
}

/// The surface of the sound panel, when one is open.
fn sound_surface_of(socket: &Path) -> Option<String> {
    sound_surface(&try_surfaces(socket)?)
}

/// The id of the focused node (`"focused": true`) in the JSON `value`, depth first.
fn focused_node_id(value: &Json) -> Option<String> {
    if value.get("focused") == Some(&Json::Bool(true)) {
        if let Some(id) = value.get("id").and_then(Json::as_str) {
            return Some(id.to_string());
        }
    }
    match value {
        Json::Object(map) => map.values().find_map(focused_node_id),
        Json::Array(items) => items.iter().find_map(focused_node_id),
        _ => None,
    }
}

/// The id of the focused node of the sound panel, when one is open and something in it has the focus.
fn focused_in_sound(socket: &Path) -> Option<String> {
    let tree = try_surfaces(socket)?;
    let name = sound_surface(&tree)?;
    focused_node_id(&tree[name.as_str()])
}

/// The place of the node `id` of the sound panel, in the output: its left end, its middle line, and its width.
fn sound_node_box(socket: &Path, id: &str) -> (f64, f64, f64) {
    let mut found = (0.0, 0.0, 0.0);
    wait_for(&format!("the node {id} of the sound panel to be laid out"), || {
        let Some(tree) = try_surfaces(socket) else { return false };
        let Some(name) = sound_surface(&tree) else { return false };
        let surface = &tree[name.as_str()];
        let (Some(px), Some(py)) = (surface["position"]["x"].as_f64(), surface["position"]["y"].as_f64()) else {
            return false;
        };
        let Some(node) = find_id(surface, id) else { return false };
        let b = &node["bounds"];
        let (Some(x), Some(y), Some(w), Some(h)) = (b["x"].as_f64(), b["y"].as_f64(), b["w"].as_f64(), b["h"].as_f64())
        else {
            return false;
        };
        found = (px + x, py + y + h / 2.0, w);
        true
    });
    found
}

/// The bar of the sample bar on a nested niri with a private PipeWire: the bar shows the volume of the default output, a wheel
/// over its button steps it, a click opens its panel, a drag along the line of the output ends at the volume that `wpctl`
/// gives, `kachel call audio mute` mutes it, and a volume that `wpctl` sets from outside shows in the bar (ADR 0113, #289).
#[test]
fn the_sample_bar_sets_the_volume_on_a_nested_niri() {
    if !tools_present() || !pipewire_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("sound");
    let setup = NestedNiri::start_with_audio(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");

    // The default output at 50 %, set from outside as the user does; the bar shows it.
    let set = setup.command("wpctl").args(["set-volume", "@DEFAULT_AUDIO_SINK@", "0.5"]).status().expect("wpctl runs");
    assert!(set.success(), "wpctl set-volume succeeds");
    let (socket, _bar) = run_bar(&setup, &app, &output);
    wait_for_text(&socket, "sound-label", |text| text == "50%");

    // A wheel down over the button steps the output to 45 %, and a wheel up back to 50 %.
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    point_at(&mut pointer, &socket, "sound-button");
    pointer.scroll_y(15.0);
    wait_for("the wheel down to step the output to 45 %", || sink_percent(&setup) == 45);
    wait_for_text(&socket, "sound-label", |text| text == "45%");
    point_at(&mut pointer, &socket, "sound-button");
    pointer.scroll_y(-15.0);
    wait_for("the wheel up to step the output back to 50 %", || sink_percent(&setup) == 50);

    // `kachel call audio mute` mutes the output (wpctl shows it), and a second call unmutes it.
    let call = |function: &str| {
        setup
            .command(KACHEL)
            .args(["call", "--socket"])
            .arg(&socket)
            .args(["audio", function])
            .status()
            .expect("kachel call runs")
    };
    assert!(call("mute").success(), "kachel call audio mute answers");
    wait_for("the call to mute the output", || sink_muted(&setup));
    assert!(call("mute").success(), "the second kachel call audio mute answers");
    wait_for("the second call to unmute the output", || !sink_muted(&setup));

    // A click on the button opens the panel. Without a click into it, Tab reaches the line of the output and Right steps
    // the output by 5 % (the panel is a keyboard surface of its own, ADR 0113, #289); Escape closes the panel.
    click_node(&mut pointer, &socket, "sound-button");
    wait_for("the sound panel to open", || sound_surface_of(&socket).is_some());
    let before = sink_percent(&setup);
    for _ in 0..8 {
        if focused_in_sound(&socket).as_deref() == Some("sound-line-output") {
            break;
        }
        press_key(&setup, "Tab");
        sleep(Duration::from_millis(300));
    }
    assert_eq!(
        focused_in_sound(&socket).as_deref(),
        Some("sound-line-output"),
        "Tab reaches the line of the output without a click into the panel"
    );
    press_key(&setup, "Right");
    wait_for("Right to step the output by 5 %", || sink_percent(&setup) == before + 5);
    press_key(&setup, "Escape");
    wait_for("Escape to close the sound panel", || sound_surface_of(&socket).is_none());

    // A drag along the line of the output from 20 % to 60 % ends at the volume that wpctl gives.
    click_node(&mut pointer, &socket, "sound-button");
    wait_for("the sound panel to open again", || sound_surface_of(&socket).is_some());
    let (left, mid, w) = sound_node_box(&socket, "sound-line-output");
    let start = ((left + w * 0.2) as u32, mid as u32);
    let end = ((left + w * 0.6) as u32, mid as u32);
    pointer.move_to(start.0, start.1, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.move_to(end.0 - 10, end.1, OUTPUT_SIZE);
    pointer.move_to(end.0, end.1, OUTPUT_SIZE);
    sleep(Duration::from_millis(100));
    pointer.release();
    let percent = sink_percent(&setup);
    assert!((58..=62).contains(&percent), "the drag ends at about 60 % on wpctl, not {percent} %");
    wait_for_text(&socket, "sound-label", move |text| text == format!("{percent}%"));

    // A volume that wpctl sets from outside is shown by the bar: 130 %.
    let set = setup.command("wpctl").args(["set-volume", "@DEFAULT_AUDIO_SINK@", "1.3"]).status().expect("wpctl runs");
    assert!(set.success(), "wpctl set-volume 1.3 succeeds");
    wait_for_text(&socket, "sound-label", |text| text == "130%");
}

/// The surface of the control center, when one is open: the panel that has the node `control`.
fn control_surface(socket: &Path) -> Option<String> {
    let tree = try_surfaces(socket)?;
    let map = tree.as_object()?;
    map.keys()
        .find(|name| {
            (name.starts_with("panel-") || name.starts_with("popup-"))
                && find_id(&tree[name.as_str()], "control").is_some()
        })
        .cloned()
}

/// The control center on a nested niri (#300): a click on its button opens it, Tab reaches its first tile and Return
/// presses the tile, Escape closes it, a second click opens it again, and `kachel call control toggle` closes it. The
/// session buttons are not pressed here: a press of one of them would reboot, power off or log out the session.
#[test]
fn the_control_center_opens_and_closes_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("control");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    let (socket, _bar) = run_bar(&setup, &app, &output);
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));

    // A click on the button opens the panel, and Tab reaches the tile "Do not disturb" (no focus when it opens).
    click_node(&mut pointer, &socket, "control-button");
    wait_for("the control center to open", || control_surface(&socket).is_some());
    for _ in 0..8 {
        if focused_in_control(&socket).as_deref() == Some("control-dnd") {
            break;
        }
        press_key(&setup, "Tab");
        sleep(Duration::from_millis(300));
    }
    assert_eq!(
        focused_in_control(&socket).as_deref(),
        Some("control-dnd"),
        "Tab reaches the first tile of the control center without a click into it"
    );

    // Return presses the tile: "Do not disturb" is on, and the panel stays open.
    press_key(&setup, "Return");
    wait_for_text(&socket, "control-dnd-detail", |text| text == "On");
    assert!(control_surface(&socket).is_some(), "the control center stays open after a tile is pressed");

    // Escape closes the panel.
    press_key(&setup, "Escape");
    wait_for("Escape to close the control center", || control_surface(&socket).is_none());

    // The button opens it again; `kachel call control toggle` closes it.
    click_node(&mut pointer, &socket, "control-button");
    wait_for("the control center to open again", || control_surface(&socket).is_some());
    let toggle = setup
        .command(KACHEL)
        .args(["call", "--socket"])
        .arg(&socket)
        .args(["control", "toggle"])
        .status()
        .expect("kachel call runs");
    assert!(toggle.success(), "kachel call control toggle answers");
    wait_for("the call to close the control center", || control_surface(&socket).is_none());
}

/// The id of the focused node of the control center, when one is open and something in it has the focus.
fn focused_in_control(socket: &Path) -> Option<String> {
    let tree = try_surfaces(socket)?;
    let name = control_surface(socket)?;
    focused_node_id(&tree[name.as_str()])
}

/// A program for the click-through test (ADR 0114): a panel over the whole output counts the clicks in its area, and a
/// panel in its middle lets the pointer through (`click_through`), so a click there reaches the count.
const CLICK_THROUGH_BAR: &str = r#"import "kachel/shell"

component Bar({output})
  state count = 0
  state over_count = 0
  Box { height = 1px,
    Panel { id = "background", position = TopLeft, width = 1280px, height = 800px, keyboard = Never,
      Box { id = "background-area", width = 1280px, height = 800px, paint = [Fill(#1e293bff)],
        on_click = fn() count = count + 1 end,
        Text { id = "count", text = "{count}" },
      },
    },
    Panel { id = "over", position = Middle, width = 400px, height = 200px, keyboard = Never, click_through = count == 0,
      Box { id = "over-area", width = 400px, height = 200px, paint = [Fill(#f59e0bff)],
        on_click = fn() over_count = over_count + 1 end,
        Text { id = "over-count", text = "{over_count}" },
      },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 1px}, Bar {output = o.name}) end)
end
"#;

/// The text of the node `id` of the panel that has it, when a panel is open that shows it.
fn node_text(socket: &Path, id: &str) -> Option<String> {
    let tree = try_surfaces(socket)?;
    panels(&tree)
        .iter()
        .find_map(|name| find_id(&tree[name.as_str()], id))
        .and_then(|node| node["props"]["text"].as_str().map(str::to_string))
}

/// The text of the background's count.
fn count_text(socket: &Path) -> Option<String> {
    node_text(socket, "count")
}

/// A `click_through` panel lets the click in its middle reach the panel under it (ADR 0114, Part A): the count of the
/// background goes up, where a panel without the prop would take the click. The centre of the output is the middle of
/// the `Middle` panel.
#[test]
fn a_click_through_panel_lets_the_click_reach_the_background() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("click-through");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    let source = base.join("source");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    fs::create_dir_all(&source).expect("the directory of the program is created");
    fs::write(source.join("main.kl"), CLICK_THROUGH_BAR).expect("the program is written");
    let (socket, bar) = run_program(&setup, &app, &source, &output);
    wait_for("the background to show the count 0", || count_text(&socket).as_deref() == Some("0"));

    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    pointer.move_to(OUTPUT_SIZE.0 / 2, OUTPUT_SIZE.1 / 2, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
    wait_for("the click in the middle of the click-through panel to reach the background", || {
        count_text(&socket).as_deref() == Some("1")
    });
    // `over` counted none. The second click below is the control: it proves that `over` lies above the background.
    assert_eq!(node_text(&socket, "over-count").as_deref(), Some("0"), "the click-through panel took no click");

    // The prop turns false in place, because the background counted (`click_through = count == 0`). The same point now
    // reaches `over`, and the background does not count it.
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
    wait_for("the second click to reach the panel, which is no longer click-through", || {
        node_text(&socket, "over-count").as_deref() == Some("1")
    });
    assert_eq!(
        count_text(&socket).as_deref(),
        Some("1"),
        "the background does not count the click that the panel took"
    );

    drop(pointer);
    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

/// The text of the OSD label of the sample bar on `output`, when the OSD shows (ADR 0114, #290).
fn osd_text(socket: &Path, output: &str) -> Option<String> {
    let tree = try_surfaces(socket)?;
    let bar = tree.get(format!("bar-{output}").as_str())?;
    find_id(bar, "osd-label")?["props"]["text"].as_str().map(str::to_string)
}

/// The id of the sink named `name` in `wpctl status` (its line is `41. Headphones [vol: ...]`).
fn sink_id(setup: &NestedNiri, name: &str) -> Option<u32> {
    let out = setup.command("wpctl").args(["status"]).output().expect("wpctl runs");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let line = text.lines().find(|line| line.contains(name))?;
    line.split_whitespace().find_map(|word| word.strip_suffix('.')?.parse().ok())
}

/// The OSD of the sample bar on a nested niri with a private PipeWire (ADR 0114, #290): none at the start; a volume that
/// `wpctl` sets from outside shows with its label; it goes by itself; a mute says "Muted"; and the default output moved to
/// the headphones shows none.
#[test]
fn the_osd_shows_a_change_of_the_sound_on_a_nested_niri() {
    if !tools_present() || !pipewire_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("osd");
    let setup = NestedNiri::start_with_audio(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    let wpctl = |args: &[&str]| {
        let status = setup.command("wpctl").args(args).status().expect("wpctl runs");
        assert!(status.success(), "wpctl {args:?} succeeds");
    };

    // The default output at 50 % before the bar starts: no OSD for a value that is there at the start.
    wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", "0.5"]);
    let (socket, _bar) = run_bar(&setup, &app, &output);
    wait_for_text(&socket, "sound-label", |text| text == "50%");
    sleep(Duration::from_millis(500));
    assert_eq!(osd_text(&socket, &output), None, "no OSD at the start");

    // A volume that `wpctl` sets from outside shows the OSD with the new value.
    wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", "0.3"]);
    wait_for("the OSD to show 30 %", || osd_text(&socket, &output).as_deref() == Some("30%"));
    // It goes by itself, 1.5 s after the last change.
    wait_for("the OSD to go by itself", || osd_text(&socket, &output).is_none());

    // A mute from outside says "Muted" in the OSD.
    wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "1"]);
    wait_for("the OSD to say Muted", || osd_text(&socket, &output).as_deref() == Some("Muted"));
    wait_for("the OSD to go by itself after the mute", || osd_text(&socket, &output).is_none());
    wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "0"]);
    wait_for("the OSD to show the unmuted volume", || osd_text(&socket, &output).as_deref() == Some("30%"));
    wait_for("the OSD to go by itself after the unmute", || osd_text(&socket, &output).is_none());

    // The default output moves to the headphones, whose volume differs: no OSD at any moment, not only at the end.
    let headphones = sink_id(&setup, "Headphones").expect("wpctl status lists the headphones");
    wpctl(&["set-default", &headphones.to_string()]);
    for _ in 0..20 {
        assert_eq!(osd_text(&socket, &output), None, "a new default output shows no OSD");
        sleep(Duration::from_millis(100));
    }
    wait_for("the bar to show the volume of the headphones", || {
        let tree = try_surfaces(&socket).unwrap_or_default();
        let label = tree.get(format!("bar-{output}").as_str()).and_then(|bar| find_id(bar, "sound-label"));
        label.is_some_and(|node| node["props"]["text"] != "30%")
    });

    drop(_bar);
    drop(setup);
    remove_test_dir(&base);
}

/// A bar of 40 px with one band of a plain colour (`#ff0000`), 200 px wide and 40 px tall, and two offered functions that
/// move the bar between the edges (`kachel call bar to_bottom`, `to_top`, ADR 0111, ADR 0120). `output` is the output of
/// the nested niri.
fn edge_program(output: &str) -> String {
    format!(
        r#"import "kachel/calls"
import "kachel/shell"

component Band()
  Box {{ id = "band", width = 200px, height = 40px, paint = [Fill(#ff0000ff)] }}
end

fn to_bottom()
  shell.move_bar({{output = "{output}", from = Top, to = Bottom}})
end

fn to_top()
  shell.move_bar({{output = "{output}", from = Bottom, to = Top}})
end

pub fn main()
  calls.offer("bar", "to_bottom", to_bottom)
  calls.offer("bar", "to_top", to_top)
  shell.bar({{output = "{output}", anchor = Top, height = 40px}}, Band {{}})
end
"#
    )
}

/// Whether the screenshot of `output` shows the plain red of the band at the point (`x`, `y`) of the output.
fn red_at(setup: &NestedNiri, output: &str, shot: &Path, x: f64, y: f64) -> bool {
    screenshot(setup, output, shot);
    let bytes = fs::read(shot).expect("the screenshot is read");
    let (width, _, data) = read_ppm(&bytes);
    near(pixel(data, width, x as usize, y as usize), [255, 0, 0])
}

/// Waits until the screenshot of `output` shows the red of the band at (`x`, `y`) (ADR 0120). The bounds of a bar in the
/// inspector are in the bar's own surface, so the picture is what shows where it is.
fn wait_for_red_at(setup: &NestedNiri, output: &str, shot: &Path, x: f64, y: f64, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !red_at(setup, output, shot, x, y) {
        assert!(Instant::now() < deadline, "{what} within 10 s");
        sleep(Duration::from_millis(300));
    }
}

/// A bar moved by `kachel call` on a nested niri (ADR 0120): the band is at the top, then `to_bottom` puts it at the bottom
/// edge, where the screenshot shows the colour and not at the top; `to_top` puts it back at the top. The nested niri and
/// its outputs are the setup's own: nothing of the session is reached.
#[test]
fn a_call_moves_a_bar_between_the_edges_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("move");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    let source = base.join("source");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    fs::create_dir_all(&source).expect("the directory of the program is created");
    fs::write(source.join("main.kl"), edge_program(&output)).expect("the program is written");
    let (socket, bar) = run_program(&setup, &app, &source, &output);
    let height =
        setup.niri_json(&["outputs"])[output.as_str()]["logical"]["height"].as_f64().expect("the output height");
    let shot = base.join("shot.ppm");
    // The band is 200 px wide and 40 px tall at the left edge of the bar (scale 1): its middle is at y 20 of the top edge and
    // at y height - 20 of the bottom edge.
    let (x, top, bottom) = (2.0, 20.0, height - 20.0);

    assert!(red_at(&setup, &output, &shot, x, top), "the band is red at the top edge");
    assert!(!red_at(&setup, &output, &shot, x, bottom), "no red at the bottom edge before the move");

    let out = std::process::Command::new(KACHEL)
        .args(["call", "--socket"])
        .arg(&socket)
        .args(["bar", "to_bottom"])
        .output()
        .expect("kachel call runs");
    assert!(out.status.success(), "kachel call bar to_bottom: {}", String::from_utf8_lossy(&out.stderr));
    wait_for_red_at(&setup, &output, &shot, x, bottom, "the band is red at the bottom edge");
    assert!(!red_at(&setup, &output, &shot, x, top), "no red at the top edge after the move");

    let out = std::process::Command::new(KACHEL)
        .args(["call", "--socket"])
        .arg(&socket)
        .args(["bar", "to_top"])
        .output()
        .expect("kachel call runs");
    assert!(out.status.success(), "kachel call bar to_top: {}", String::from_utf8_lossy(&out.stderr));
    wait_for_red_at(&setup, &output, &shot, x, top, "the band is red at the top edge again");
    assert!(!red_at(&setup, &output, &shot, x, bottom), "no red at the bottom edge after moving back");

    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

/// The released `kachel lock` on a nested niri, without PAM's helper (`/run/wrappers/bin/unix_chkpwd`): the password cannot be
/// checked, so nothing is locked. It ends with 1 and E0519, and the window below stays on the screen (#307, ADR 0117).
#[test]
fn the_released_lock_on_a_nested_niri_refuses_with_e0519_and_locks_nothing() {
    if !tools_present() {
        return;
    }
    if Path::new("/run/wrappers/bin/unix_chkpwd").exists() {
        eprintln!(
            "skipped: /run/wrappers/bin/unix_chkpwd exists, so the password may be checked and the lock would hold"
        );
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-refused");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, KACHEL, &base.join("window"));
    let before = base.join("before.ppm");
    screenshot(&setup, &output, &before);

    let out = lock_command(&setup, KACHEL).arg("lock").output().expect("kachel lock runs");
    assert_eq!(out.status.code(), Some(1), "kachel lock ends with 1: {}", String::from_utf8_lossy(&out.stderr));
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("error[E0519]"), "kachel lock names E0519: {text}");

    let after = base.join("after.ppm");
    screenshot(&setup, &output, &after);
    for shot in [&before, &after] {
        let bytes = fs::read(shot).expect("the screenshot is read");
        let (width, _, data) = read_ppm(&bytes);
        assert!(near(pixel(data, width, OUTPUT_SIZE.0 as usize / 2, OUTPUT_SIZE.1 as usize / 2), [255, 0, 0]));
    }
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}
