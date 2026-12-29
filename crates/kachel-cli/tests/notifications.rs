//! The notification service of the shell on a private bus, with the real `notify-send` (ADR 0103, #267 part B). Each
//! test starts a program of `kachel/notifications` with `kachel run --real dbus` on a `dbus-daemon` of its own, and
//! checks it with `notify-send` and with calls on the bus. The program also serves a control object (`Describe`,
//! `Invoke`, `Hold`, `Release`, `Dismiss`, `Dnd`) that the tests use to see what the service keeps and to act as the
//! user does; the control is part of the test program, not of the service.

mod common;

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::bus::{run_streaming, run_streaming_mode, PrivateBus, Running};
use common::NO_BUS;
use zbus::Connection;
use zbus::Variant as Value;

const SERVICE: &str = "org.freedesktop.Notifications";
const OBJECT: &str = "/org/freedesktop/Notifications";
const CONTROL: &str = "/org/example/Control";
const CONTROL_IFACE: &str = "org.example.Control";

/// The most a wait of a test takes on the real clock: a notification or a call that takes longer has failed.
const LIMIT: Duration = Duration::from_secs(5);

/// The options of most tests: a notification without a time of its own stays for a minute.
const LONG: &str = "{time = 60s, critical_time = 0ms, history = 100, rule = decide}";

/// The program. Its placeholders: `EDITION` (in the control's answer, so that a reload is seen), `OPTIONS` (the options
/// of the service), and `BAR_IMPORT`, `BAR_DEFS`, `BAR_CALL`, which give the headless run a bar (for the reload tests).
const PROGRAM: &str = r#"import "kachel/dbus"
import "kachel/notifications"
BAR_IMPORT
import "std/array"
import "std/option"
import "std/str"
import "std/time"

-- "drop me" is dropped by the rule; any other notification is shown for the time it asked for.
fn decide(n: notifications.Notification, asked: Duration): notifications.Verdict
  if n.title == "drop me" then notifications.Drop else notifications.Show(asked) end
end

fn urgency_name(u: notifications.Urgency): string
  match u
    notifications.Low => "low"
    notifications.Normal => "normal"
    notifications.Critical => "critical"
  end
end

-- One line of the history: "ID APP URGENCY TITLE | TEXT", with the line breaks of the text shown as "/".
fn line(n: notifications.Notification): string
  let t = str.replace(n.text, "\n", "/")
  "{n.id} {n.app} {urgency_name(n.urgency)} {n.title} | {t}"
end

-- The length of the picture of a notification, `-` for none.
fn picture_len(p: Option[Bytes]): string
  match p
    Some(b) => "{dbus.bytes_len(b)}"
    None => "-"
  end
end

-- The first line: the edition, the shown ids and do not disturb, and the pictures of the shown ones as `id:bytes`; then
-- the history, newest first.
fn describe(): string
  let shown = array.map(notifications.shown(), fn(n) "{n.id}" end)
  let joined = str.join(shown, ",")
  let pictures = array.map(notifications.shown(), fn(n) "{n.id}:{picture_len(n.picture)}" end)
  let dnd = if notifications.do_not_disturb() then "true" else "false" end
  let head = "edition=EDITION shown={joined} dnd={dnd} pictures={str.join(pictures, ",")}"
  str.join(array.concat([head], array.map(notifications.history(), fn(n) line(n) end)), "\n")
end

fn number(call: dbus.Call, i: int): int
  option.unwrap_or(dbus.as_int(call.args[i]), 0)
end

fn words(call: dbus.Call, i: int): string
  option.unwrap_or(dbus.as_string(call.args[i]), "")
end

fn flag(call: dbus.Call, i: int): bool
  option.unwrap_or(dbus.as_bool(call.args[i]), false)
end

fn invoke_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  notifications.invoke(number(call, 0), words(call, 1))
  Ok([])
end

fn hold_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  notifications.hold(number(call, 0))
  Ok([])
end

fn release_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  notifications.release(number(call, 0))
  Ok([])
end

fn dismiss_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  notifications.dismiss(number(call, 0))
  Ok([])
end

fn dnd_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  notifications.set_do_not_disturb(flag(call, 0))
  Ok([])
end

fn describe_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  Ok([dbus.Str(describe())])
end
BAR_DEFS
pub fn main()
  BAR_CALL
  notifications.start(OPTIONS)
  dbus.serve("/org/example/Control", {name = "org.example.Control", methods = [
      {name = "Invoke", takes = [("id", "u"), ("key", "s")], gives = [], handle = invoke_call},
      {name = "Hold", takes = [("id", "u")], gives = [], handle = hold_call},
      {name = "Release", takes = [("id", "u")], gives = [], handle = release_call},
      {name = "Dismiss", takes = [("id", "u")], gives = [], handle = dismiss_call},
      {name = "Dnd", takes = [("on", "b")], gives = [], handle = dnd_call},
      {name = "Describe", takes = [], gives = [("text", "s")], handle = describe_call}],
    properties = [], signals = []})
end
"#;

const BAR_IMPORT: &str = "import \"kachel/shell\"";
const BAR_DEFS: &str = "\ncomponent Bar()\n  Text { text = \"bar\" }\nend\n";
const BAR_CALL: &str = "shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 40px}, Bar {})";

/// The program with `options` for the service and `edition`; `bar` gives it a bar on the headless output.
fn program(options: &str, edition: u32, bar: bool) -> String {
    let (import, defs, call) = if bar { (BAR_IMPORT, BAR_DEFS, BAR_CALL) } else { ("", "", "") };
    PROGRAM
        .replace("BAR_IMPORT", import)
        .replace("BAR_DEFS", defs)
        .replace("BAR_CALL", call)
        .replace("OPTIONS", options)
        .replace("EDITION", &edition.to_string())
}

/// A directory of a test with its own name; the pid makes it unique to this run.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("notifications_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    dir
}

/// A connection of the test to the private bus.
fn bus_client(address: &str) -> Connection {
    zbus::block_on(async { zbus::connection::Builder::address(address).build().await.expect("the test connects") })
}

/// Calls a member of the control object of the program.
fn control<B: serde::Serialize + zbus::DynamicType>(
    client: &Connection,
    member: &str,
    body: &B,
) -> zbus::Result<zbus::Message> {
    zbus::block_on(client.call_method(Some(SERVICE), CONTROL, Some(CONTROL_IFACE), member, body))
}

/// The answer of `Describe`: the first line is the head, the others are the history.
fn describe(client: &Connection) -> String {
    let reply = control(client, "Describe", &()).expect("Describe answers");
    let (text,): (String,) = reply.body().deserialize().expect("the text is read");
    text
}

/// The value of the token `key=` in the head of a `Describe` answer.
fn head_value<'a>(text: &'a str, key: &str) -> &'a str {
    let head = text.lines().next().unwrap_or("");
    head.split_whitespace().find_map(|token| token.strip_prefix(key)).unwrap_or("")
}

/// The length of the picture of notification `id` in the head of a `Describe` answer (`pictures=id:bytes,...`).
fn picture_bytes(text: &str, id: u32) -> Option<usize> {
    let prefix = format!("{id}:");
    head_value(text, "pictures=").split(',').find_map(|entry| entry.strip_prefix(&prefix)?.parse().ok())
}

/// The ids on the screen, in the head of a `Describe` answer.
fn shown_ids(text: &str) -> Vec<u32> {
    head_value(text, "shown=").split(',').filter_map(|id| id.parse().ok()).collect()
}

/// The ids of the history lines whose title is `title`.
fn ids_titled(text: &str, title: &str) -> Vec<u32> {
    let needle = format!(" {title} | ");
    text.lines()
        .skip(1)
        .filter(|line| line.contains(&needle))
        .filter_map(|line| line.split(' ').next()?.parse().ok())
        .collect()
}

/// Polls `condition` until it holds, for at most `LIMIT`. Panics with `what` when the time is up.
fn wait_within(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !condition() {
        assert!(Instant::now() < deadline, "{what} did not happen within {LIMIT:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// The id of the notification with `title`, once the service has it.
fn id_of(client: &Connection, title: &str) -> u32 {
    wait_within(&format!("the notification `{title}` is kept"), || !ids_titled(&describe(client), title).is_empty());
    ids_titled(&describe(client), title)[0]
}

/// Starts the program with `options` on `bus` (with `--headless` when `bar` is set), waits until its control answers,
/// and returns the program, the test's connection and the directory of the program.
/// `mode` is the mode of `BACKENDS` the shell runs in (`with_backend`), or None for the default run of a program without a shell.
fn service(
    bus: &PrivateBus,
    name: &str,
    options: &str,
    edition: u32,
    bar: bool,
    mode: Option<&str>,
) -> (Running, Connection, PathBuf) {
    let dir = scratch(&format!("{name}_{}", mode.unwrap_or("plain")));
    fs::write(dir.join("main.kl"), program(options, edition, bar)).expect("the program is written");
    let args: &[&str] = if bar { &["--headless"] } else { &[] };
    let (running, _lines) = match mode {
        Some(mode) => run_streaming_mode(&dir, &bus.address, NO_BUS, mode, args),
        None => run_streaming(&dir, &bus.address, args),
    };
    let client = bus_client(&bus.address);
    wait_within("the service answers its control", || control(&client, "Describe", &()).is_ok());
    (running, client, dir)
}

/// `notify-send` with `args`, on the bus of the test. Its stdout is piped, so the id it prints is read at its end.
fn notify_send(bus: &PrivateBus, args: &[&str]) -> Child {
    Command::new("notify-send")
        .args(args)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("DBUS_SYSTEM_BUS_ADDRESS", NO_BUS)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("NIRI_SOCKET")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("notify-send runs (the devshell has libnotify)")
}

/// Waits for `child` to end, for at most `within`: its status and its stdout. A child that is still running after the
/// time is killed and gives `None`.
fn finish(child: &mut Child, within: Duration) -> Option<(ExitStatus, String)> {
    let deadline = Instant::now() + within;
    loop {
        if let Some(status) = child.try_wait().expect("the child is polled") {
            let mut out = String::new();
            if let Some(mut stdout) = child.stdout.take() {
                stdout.read_to_string(&mut out).expect("the stdout is read");
            }
            return Some((status, out));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Sends `Notify` with the raw arguments of the specification and returns the id the service answers.
#[allow(clippy::too_many_arguments)]
fn notify(
    client: &Connection,
    app: &str,
    replaces: u32,
    summary: &str,
    body: &str,
    actions: &[String],
    hints: HashMap<&str, Value<'_>>,
    expire: i32,
) -> u32 {
    let reply = zbus::block_on(client.call_method(
        Some(SERVICE),
        OBJECT,
        Some(SERVICE),
        "Notify",
        &(app, replaces, "", summary, body, actions, hints, expire),
    ))
    .expect("Notify is answered");
    let id: u32 = reply.body().deserialize().expect("the id is read");
    id
}

/// The bus's `CloseNotification` by the test (the program's own method, sent as a client would).
fn close_notification(client: &Connection, id: u32) {
    zbus::block_on(client.call_method(Some(SERVICE), OBJECT, Some(SERVICE), "CloseNotification", &(id,)))
        .expect("CloseNotification is answered");
}

#[test]
fn a_notification_gets_an_id_and_is_shown() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "plain", LONG, 1, false, None);
    let mut sent = notify_send(&bus, &["-p", "hello", "world"]);
    let (status, out) = finish(&mut sent, LIMIT).expect("notify-send ends after it sent the notification");
    assert!(status.success(), "notify-send exits with {status}");
    assert_eq!(out.trim(), "1", "the first notification gets id 1");
    let text = describe(&client);
    assert_eq!(shown_ids(&text), vec![1], "{text}");
    assert_eq!(ids_titled(&text, "hello"), vec![1], "{text}");
    assert!(text.contains("1 notify-send normal hello | world"), "{text}");
}

#[test]
fn capabilities_and_server_information_are_answered_as_the_specification_says() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "info", LONG, 1, false, None);
    let reply = zbus::block_on(client.call_method(Some(SERVICE), OBJECT, Some(SERVICE), "GetCapabilities", &()))
        .expect("GetCapabilities is answered");
    let caps: Vec<String> = reply.body().deserialize().expect("the list is read");
    assert_eq!(caps, ["body", "actions", "persistence"]);
    let reply = zbus::block_on(client.call_method(Some(SERVICE), OBJECT, Some(SERVICE), "GetServerInformation", &()))
        .expect("GetServerInformation is answered");
    let info: (String, String, String, String) = reply.body().deserialize().expect("the information is read");
    assert_eq!(info, ("kachel".into(), "kachel".into(), "0.1.0".into(), "1.2".into()));
}

#[test]
fn an_action_is_printed_when_the_program_invokes_it_and_the_notification_leaves() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "action", LONG, 1, false, None);
    let mut sent = notify_send(&bus, &["-w", "-A", "go=Go", "act", "body"]);
    let id = id_of(&client, "act");
    control(&client, "Invoke", &(id, "go")).expect("Invoke is answered");
    let (status, out) = finish(&mut sent, LIMIT).expect("notify-send ends after the action");
    assert!(status.success(), "notify-send exits with {status}");
    assert_eq!(out.trim(), "go", "the action key comes back to the sender");
    let text = describe(&client);
    assert!(ids_titled(&text, "act").is_empty(), "an invoked notification is closed: {text}");
    assert!(shown_ids(&text).is_empty(), "{text}");
}

#[test]
fn a_critical_one_stays_while_a_normal_one_expires_at_the_default_time() {
    let bus = PrivateBus::start();
    let options = "{time = 300ms, critical_time = 0ms, history = 100, rule = decide}";
    let (_program, client, _dir) = service(&bus, "critical", options, 1, false, None);
    let mut critical = notify_send(&bus, &["-w", "-u", "critical", "crit", "stays"]);
    let critical_id = id_of(&client, "crit");
    // The normal one comes after the critical one: were the critical one given the default time, it would have ended
    // first.
    let mut normal = notify_send(&bus, &["-w", "normal", "ends"]);
    let (status, _) = finish(&mut normal, LIMIT).expect("the normal one ends at its default time");
    assert!(status.success());
    assert!(matches!(critical.try_wait(), Ok(None)), "the critical one is still waiting");
    assert_eq!(shown_ids(&describe(&client)), vec![critical_id], "the critical one is still on the screen");
    control(&client, "Dismiss", &(critical_id,)).expect("Dismiss is answered");
    let (status, _) = finish(&mut critical, LIMIT).expect("the critical one ends when the user dismisses it");
    assert!(status.success());
}

#[test]
fn an_expiring_one_ends_its_wait_and_stays_in_the_history() {
    let bus = PrivateBus::start();
    let options = "{time = 300ms, critical_time = 0ms, history = 100, rule = decide}";
    let (_program, client, _dir) = service(&bus, "expiry", options, 1, false, None);
    let mut sent = notify_send(&bus, &["-w", "expires", "soon"]);
    let (status, _) = finish(&mut sent, LIMIT).expect("notify-send ends when the notification expires");
    assert!(status.success());
    let text = describe(&client);
    assert!(shown_ids(&text).is_empty(), "an expired one is off the screen: {text}");
    assert_eq!(ids_titled(&text, "expires").len(), 1, "an expired one stays in the history: {text}");
}

#[test]
fn a_held_one_keeps_its_time_until_it_is_released() {
    let bus = PrivateBus::start();
    let options = "{time = 1s, critical_time = 0ms, history = 100, rule = decide}";
    let (_program, client, _dir) = service(&bus, "hold", options, 1, false, None);
    let mut sent = notify_send(&bus, &["-w", "held", "one"]);
    let id = id_of(&client, "held");
    control(&client, "Hold", &(id,)).expect("Hold is answered");
    // Its time (1 s) is over twice before the release; a held one does not end.
    thread::sleep(Duration::from_millis(2000));
    assert!(matches!(sent.try_wait(), Ok(None)), "a held notification does not end");
    assert_eq!(shown_ids(&describe(&client)), vec![id], "a held notification stays on the screen");
    control(&client, "Release", &(id,)).expect("Release is answered");
    let (status, _) = finish(&mut sent, LIMIT).expect("the released notification ends");
    assert!(status.success());
}

#[test]
fn closing_by_the_program_ends_the_wait_and_removes_the_notification() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "close", LONG, 1, false, None);
    let mut sent = notify_send(&bus, &["-w", "closed", "by the program"]);
    let id = id_of(&client, "closed");
    close_notification(&client, id);
    let (status, _) = finish(&mut sent, LIMIT).expect("the sender is told that it closed");
    assert!(status.success());
    let text = describe(&client);
    assert!(ids_titled(&text, "closed").is_empty(), "a closed one is gone from the history: {text}");
    // An unknown id is no error and no signal (rule 6).
    close_notification(&client, 999_999);
}

#[test]
fn a_replaced_notification_keeps_its_id_and_its_place() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "replace", LONG, 1, false, None);
    let mut first = notify_send(&bus, &["-p", "first", "a"]);
    let (_, out) = finish(&mut first, LIMIT).expect("the first one is sent");
    let id: u32 = out.trim().parse().expect("the id is printed");
    let mut second = notify_send(&bus, &["-p", "-r", &id.to_string(), "second", "b"]);
    let (_, out) = finish(&mut second, LIMIT).expect("the replacement is sent");
    assert_eq!(out.trim(), id.to_string(), "the replacement keeps the id");
    let text = describe(&client);
    assert!(ids_titled(&text, "first").is_empty(), "the old text is gone: {text}");
    assert_eq!(ids_titled(&text, "second"), vec![id], "{text}");
    assert_eq!(shown_ids(&text), vec![id], "{text}");
}

#[test]
fn a_rule_that_drops_ends_the_wait_after_the_id_is_answered() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "drop", LONG, 1, false, None);
    let mut sent = notify_send(&bus, &["-w", "drop me", "now"]);
    let (status, _) = finish(&mut sent, LIMIT).expect("a dropped one is closed at once");
    assert!(status.success());
    let text = describe(&client);
    assert!(ids_titled(&text, "drop me").is_empty(), "a dropped one is nowhere: {text}");
    assert!(shown_ids(&text).is_empty(), "{text}");
}

/// The shape of the notification interface in an introspection document: its method, signal and argument elements, in
/// order, with their attributes sorted. The interfaces of the bus itself (`Introspectable`, `Peer`, `Properties`) are
/// not the service's and are left out.
fn shape(xml: &str) -> Vec<String> {
    let start = xml.find("<interface name=\"org.freedesktop.Notifications\"").expect("the interface is there");
    let end = start + xml[start..].find("</interface>").expect("the interface ends");
    xml[start..end]
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("<method ") || line.starts_with("<signal ") || line.starts_with("<arg "))
        .map(|line| {
            let inner = line.trim_start_matches('<').trim_end_matches("/>").trim_end_matches('>').trim();
            let mut parts = inner.split_whitespace();
            let tag = parts.next().unwrap_or_default().to_string();
            let mut attrs: Vec<String> = parts.map(|p| p.replace('"', "")).collect();
            attrs.sort();
            format!("{tag} {}", attrs.join(" "))
        })
        .collect()
}

#[test]
fn the_served_interface_has_the_methods_arguments_and_signals_of_the_golden_xml() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "introspect", LONG, 1, false, None);
    let reply = zbus::block_on(client.call_method(
        Some(SERVICE),
        OBJECT,
        Some("org.freedesktop.DBus.Introspectable"),
        "Introspect",
        &(),
    ))
    .expect("Introspect is answered");
    let xml: String = reply.body().deserialize().expect("the document is read");
    let golden_path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/run/dbus_generated/xml/notifications.xml");
    let golden = fs::read_to_string(golden_path).expect("the golden document is there");
    assert_eq!(shape(&xml), shape(&golden), "served:\n{xml}");
}

#[test]
fn hostile_input_is_answered_and_the_shell_lives() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "hostile", LONG, 1, false, None);
    let mut worst = Duration::ZERO;
    let mut timed = |label: &str, call: &mut dyn FnMut() -> u32| -> u32 {
        let start = Instant::now();
        let id = call();
        let took = start.elapsed();
        println!("{label}: {took:?}");
        worst = worst.max(took);
        assert!(took < LIMIT, "{label} took {took:?}");
        id
    };
    // A text of one megabyte: it is kept at 4000 characters.
    let big = "x".repeat(1 << 20);
    timed("1 MB text", &mut || notify(&client, "big", 0, "big", &big, &[], HashMap::new(), -1));
    // Markup and entities: `<` that is not a tag stays, tags go, and `&amp;` is decoded last.
    let markup = "a < b & <b>bold</b> &amp; &lt;i&gt; <br>x";
    timed("markup", &mut || notify(&client, "markup", 0, "markup", markup, &[], HashMap::new(), -1));
    // Control characters, a tab, and an empty title; a title with a line break is shown in one line.
    timed("control characters", &mut || notify(&client, "ctl", 0, "", "a\u{1}b\tc\u{7f}", &[], HashMap::new(), -1));
    timed("line break in title", &mut || notify(&client, "lines", 0, "line\nbreak", "", &[], HashMap::new(), -1));
    // Hints of the wrong type are as if they were not there: the urgency is normal, and there is no progress.
    let mut wrong = HashMap::new();
    wrong.insert("urgency", Value::from("high"));
    wrong.insert("value", Value::from("50"));
    timed("wrong hint types", &mut || notify(&client, "wrong", 0, "wrong", "", &[], wrong.clone(), -1));
    let text = describe(&client);
    let big_line = text.lines().find(|l| l.contains(" big | ")).expect("the big one is kept");
    assert_eq!(big_line.split(" | ").nth(1).map(str::len), Some(4000), "the text is cut to 4000 characters");
    assert!(text.contains("markup normal markup | a < b & bold & <i> /x"), "{text}");
    assert!(text.contains("line break | "), "a line break in the title is a space: {text}");
    assert!(text.contains(" normal wrong | "), "a wrong hint is as if absent: {text}");
    assert!(text.contains("a\u{1}b\tc\u{7f}"), "control characters are not removed by the service: {text}");
    // The shell answers after all of them.
    assert!(describe(&client).starts_with("edition=1"));
    println!("worst single call: {worst:?}");
}

/// The hint `image-data` of rex-rune: a `(iiibiiay)` struct of the width, height, rowstride, alpha, 8 bits a sample,
/// 4 channels and the bytes. The rowstride is what the sender computes; the numbers may be hostile.
fn image_data(width: i32, height: i32, data: Vec<u8>) -> Value<'static> {
    Value::new((width, height, width.saturating_mul(4), true, 8i32, 4i32, data))
}

#[test]
fn pixels_as_rex_rune_sends_them_are_answered_and_the_shell_lives() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "pixels", LONG, 1, false, None);
    // A 256 x 256 RGBA picture, urgency critical, a `default` action: the first call.
    let actions = vec!["default".to_string(), "Open".to_string()];
    let mut hints = HashMap::new();
    hints.insert("image-data", image_data(256, 256, vec![7u8; 256 * 256 * 4]));
    hints.insert("urgency", Value::from(2u8));
    let id = notify(&client, "rex-rune", 0, "pixels", "a picture", &actions, hints, -1);
    // The same id again, with a picture of its own: the id is kept.
    let mut again = HashMap::new();
    again.insert("image-data", image_data(256, 256, vec![9u8; 256 * 256 * 4]));
    let replaced = notify(&client, "rex-rune", id, "pixels again", "", &[], again, -1);
    assert_eq!(replaced, id, "a replacement keeps the id");
    assert!(describe(&client).contains("pixels again"), "the replacement is shown");
    // The sender closes it.
    close_notification(&client, id);
    assert!(!shown_ids(&describe(&client)).contains(&id), "a closed notification is not shown");
    // Hostile sizes: negative, the largest i32, and no data at all. Each is answered, and the shell lives.
    for (width, height, data) in [(-5, 256, vec![0u8; 16]), (i32::MAX, i32::MAX, Vec::new()), (256, 256, Vec::new())] {
        let mut hostile = HashMap::new();
        hostile.insert("image-data", image_data(width, height, data));
        let label = format!("pixels {width} x {height}");
        let start = Instant::now();
        notify(&client, "rex-rune", 0, &label, "", &[], hostile, -1);
        assert!(start.elapsed() < LIMIT, "{label} took {:?}", start.elapsed());
    }
    let text = describe(&client);
    assert!(text.starts_with("edition=1"), "the shell answers after the hostile sizes: {text}");
    assert_eq!(ids_titled(&text, "pixels 2147483647 x 2147483647").len(), 1, "{text}");
}

#[test]
fn a_thousand_notifications_in_a_row_keep_both_limits() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "thousand", LONG, 1, false, None);
    let start = Instant::now();
    let mut worst = Duration::ZERO;
    for i in 0..1000 {
        let t = Instant::now();
        notify(&client, "many", 0, &format!("n{i}"), "", &[], HashMap::new(), -1);
        worst = worst.max(t.elapsed());
    }
    println!("1000 notifications: {:?} in all, the slowest call {worst:?}", start.elapsed());
    assert!(worst < LIMIT, "a call took {worst:?}");
    let text = describe(&client);
    // The shown limit is 100: the oldest shown one expires; the history keeps 100 of them.
    assert_eq!(shown_ids(&text).len(), 100, "{}", head_value(&text, "shown="));
    assert_eq!(text.lines().count(), 101, "the history keeps 100 notifications: {}", text.lines().count());
    // The history is newest first: the newest one is the first line after the head.
    assert!(text.lines().nth(1).is_some_and(|l| l.contains(" n999 | ")), "the newest is first: {text}");
}

#[test]
fn a_hundred_thousand_strings_of_actions_in_one_call_are_answered() {
    let bus = PrivateBus::start();
    let (_program, client, _dir) = service(&bus, "strings", LONG, 1, false, None);
    let actions: Vec<String> = (0..100_000).map(|i| format!("k{i}")).collect();
    let start = Instant::now();
    let id = notify(&client, "wide", 0, "wide", "", &actions, HashMap::new(), -1);
    let took = start.elapsed();
    println!("100000 strings of actions: {took:?}");
    assert!(took < LIMIT, "the call took {took:?}");
    assert!(id >= 1);
    assert!(describe(&client).contains(" wide | "), "the notification is kept");
}

#[test]
fn a_reload_keeps_the_shown_and_the_kept_ones_and_a_held_one_goes_on() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let options = "{time = 3s, critical_time = 0ms, history = 100, rule = decide}";
        let (_program, client, dir) = service(&bus, "reload", options, 1, true, Some(backend));
        let held = notify(&client, "r", 0, "held", "", &[], HashMap::new(), -1);
        control(&client, "Hold", &(held,)).expect("Hold is answered");
        control(&client, "Dnd", &(true,)).expect("Dnd is answered");
        notify(&client, "r", 0, "kept", "", &[], HashMap::new(), -1);
        let before = describe(&client);
        assert!(before.contains(" kept | ") && before.contains(" held | "), "{before}");
        fs::write(dir.join("main.kl"), program(options, 2, true)).expect("the edit is written");
        wait_within("the reload runs the second edition", || head_value(&describe(&client), "edition=") == "2");
        let after = describe(&client);
        assert_eq!(shown_ids(&after), vec![held], "the held one is still on the screen: {after}");
        assert_eq!(head_value(&after, "dnd="), "true", "do not disturb survives the reload: {after}");
        assert_eq!(ids_titled(&after, "kept"), vec![ids_titled(&before, "kept")[0]], "the kept one survives: {after}");
        // Its held time was given back: with what was left (3 s), it ends after the reload.
        wait_within("the held one ends with the time that was left", || shown_ids(&describe(&client)).is_empty());
        assert_eq!(ids_titled(&describe(&client), "held"), vec![held], "an ended one stays in the history");
    }
}

#[test]
fn a_reload_keeps_a_shown_notification_with_a_picture() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let options = "{time = 3s, critical_time = 0ms, history = 100, rule = decide}";
        let (_program, client, dir) = service(&bus, "reload_picture", options, 1, true, Some(backend));
        // A critical notification with a picture is shown: its picture is pixels, a `Bytes` in the record.
        let mut hints = HashMap::new();
        hints.insert("image-data", image_data(4, 4, vec![5u8; 64]));
        hints.insert("urgency", Value::from(2u8));
        let id = notify(&client, "r", 0, "pictured", "", &[], hints, -1);
        let before = describe(&client);
        assert_eq!(shown_ids(&before), vec![id], "{before}");
        let bytes = picture_bytes(&before, id);
        assert!(bytes.is_some_and(|n| n > 0), "the picture is kept before the reload: {before}");
        fs::write(dir.join("main.kl"), program(options, 2, true)).expect("the edit is written");
        wait_within("the reload runs the second edition", || head_value(&describe(&client), "edition=") == "2");
        let after = describe(&client);
        assert_eq!(shown_ids(&after), vec![id], "the shown picture survives the reload: {after}");
        assert_eq!(ids_titled(&after, "pictured"), vec![id], "{after}");
        assert_eq!(picture_bytes(&after, id), bytes, "the picture has the same length after the reload: {after}");
    }
}

#[test]
fn a_reload_with_a_smaller_history_trims_the_history() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, dir) = service(&bus, "trim", LONG, 1, true, Some(backend));
        control(&client, "Dnd", &(true,)).expect("Dnd is answered");
        let first = notify(&client, "t", 0, "one", "", &[], HashMap::new(), -1);
        let second = notify(&client, "t", 0, "two", "", &[], HashMap::new(), -1);
        let third = notify(&client, "t", 0, "three", "", &[], HashMap::new(), -1);
        assert!(shown_ids(&describe(&client)).is_empty(), "do not disturb keeps them off the screen");
        let smaller = "{time = 60s, critical_time = 0ms, history = 2, rule = decide}";
        fs::write(dir.join("main.kl"), program(smaller, 2, true)).expect("the edit is written");
        wait_within("the reload runs the second edition", || head_value(&describe(&client), "edition=") == "2");
        let text = describe(&client);
        assert_eq!(text.lines().count(), 3, "the head and the two newest: {text}");
        assert!(ids_titled(&text, "one").is_empty(), "the oldest one is trimmed (id {first}): {text}");
        assert_eq!(ids_titled(&text, "two"), vec![second], "{text}");
        assert_eq!(ids_titled(&text, "three"), vec![third], "{text}");
    }
}

/// (c): a notification with an action is shown before the change, and its action is pressed after it: the sender gets the key
/// back, and the notification leaves (ADR 0110, #277, part C2).
#[test]
fn a_notification_shown_before_the_change_has_its_action_pressed_after_it() {
    let bus = PrivateBus::start();
    let dir = scratch("action_change");
    let live = common::live::Live::start_on_bus(&dir, &program(LONG, 1, true), Some("ask"), &bus.address);
    let client = bus_client(&bus.address);
    wait_within("the service answers its control", || control(&client, "Describe", &()).is_ok());
    let mut sent = notify_send(&bus, &["-w", "-A", "go=Go", "act", "body"]);
    let id = id_of(&client, "act");
    live.change_now();
    control(&client, "Invoke", &(id, "go")).expect("Invoke is answered");
    let (status, out) = finish(&mut sent, LIMIT).expect("notify-send ends after the action");
    assert!(status.success(), "notify-send exits with {status}");
    assert_eq!(out.trim(), "go", "the action key comes back to the sender");
    let text = describe(&client);
    assert!(ids_titled(&text, "act").is_empty(), "an invoked notification is closed: {text}");
}
