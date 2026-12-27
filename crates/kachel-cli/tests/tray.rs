//! The tray of the shell on a private bus (ADR 0105, #271 part B). Each test starts a program of `kachel/tray` with
//! `kachel run --real dbus` on a `dbus-daemon` of its own. The items are offered by the test with zbus, the way a
//! program offers one: a connection that serves `org.kde.StatusNotifierItem` at `/StatusNotifierItem`. Another watcher
//! is a test double that serves `org.kde.StatusNotifierWatcher` with a list the test sets. The program serves a control
//! object (`Describe`, `Activate`) that the tests use to see the items and to act as the user does; the control is part
//! of the test program, not of the tray.

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::thread;
use std::time::{Duration, Instant};

use common::bus::{run_streaming, PrivateBus, Running};
use zbus::Connection;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";
const CONTROL: &str = "org.example.TrayControl";
const CONTROL_PATH: &str = "/org/example/Control";

/// The most a wait of a test takes on the real clock: an item that does not show by then has failed.
const LIMIT: Duration = Duration::from_secs(5);

/// The program. Its placeholder `EDITION` is in the answer of `Describe`, so that a reload is seen.
const PROGRAM: &str = r#"import "kachel/dbus"
import "kachel/tray"
BAR_IMPORT
import "std/array"
import "std/option"
import "std/str"

-- The items as the tests read them: "ID|TITLE|STATUS|ICON|TOOLTIP_LENGTH" of each, joined with ";" after the edition.
fn status_name(s: tray.Status): string
  match s
    tray.Passive => "passive"
    tray.Active => "active"
    tray.Attention => "attention"
  end
end

fn summary(): string
  let items = array.map(tray.items(), fn(it)
    "{it.id}|{it.title}|{status_name(it.status)}|{it.icon}|{str.len(it.tooltip_text)}"
  end)
  "edition=EDITION items=" .. str.join(items, ";")
end

fn words(call: dbus.Call): string
  option.unwrap_or(option.and_then(array.first(call.args), fn(v) dbus.as_string(v) end), "")
end

fn activate_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  tray.activate(words(call))
  Ok([])
end

fn describe_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  Ok([dbus.Str(summary())])
end

component Bar()
  Text { text = "bar" }
end

pub fn main()
  BAR_CALL
  dbus.own("org.example.TrayControl")
  tray.start()
  dbus.serve("/org/example/Control", {name = "org.example.TrayControl", methods = [
      {name = "Activate", takes = [("id", "s")], gives = [], handle = activate_call},
      {name = "Describe", takes = [], gives = [("text", "s")], handle = describe_call}],
    properties = [], signals = []})
end
"#;

/// The bar of the program: a reload is seen only in a run with a surface, so the headless run has one.
const BAR_IMPORT: &str = "import \"kachel/shell\"";
const BAR_CALL: &str = "shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 40px}, Bar {})";

/// The program of an edition.
fn program(edition: u32) -> String {
    PROGRAM.replace("EDITION", &edition.to_string()).replace("BAR_IMPORT", BAR_IMPORT).replace("BAR_CALL", BAR_CALL)
}

/// A directory of a test with its own name; the pid makes it unique to this run.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("tray_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    dir
}

/// A connection of the test to the private bus.
fn bus_client(address: &str) -> Connection {
    zbus::block_on(async { zbus::connection::Builder::address(address).build().await.expect("the test connects") })
}

/// Starts the program on `bus` and waits until its control answers. Returns the program, the test's connection to the
/// control and the directory of the program.
fn tray(bus: &PrivateBus, name: &str, edition: u32) -> (Running, Connection, PathBuf) {
    let dir = scratch(name);
    fs::write(dir.join("main.kl"), program(edition)).expect("the program is written");
    let (running, _lines) = run_streaming(&dir, &bus.address, &["--headless"]);
    let client = bus_client(&bus.address);
    wait_within("the tray answers its control", || describe_of(&client).is_some());
    (running, client, dir)
}

/// The answer of `Describe`, if the control answers.
fn describe_of(client: &Connection) -> Option<String> {
    let reply = zbus::block_on(client.call_method(Some(CONTROL), CONTROL_PATH, Some(CONTROL), "Describe", &())).ok()?;
    let (text,): (String,) = reply.body().deserialize().ok()?;
    Some(text)
}

/// The answer of `Describe`, which must come.
fn describe(client: &Connection) -> String {
    describe_of(client).expect("Describe answers")
}

/// Polls `condition` until it holds, for at most `LIMIT`. Panics with `what` when the time is up.
fn wait_within(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !condition() {
        assert!(Instant::now() < deadline, "{what} did not happen within {LIMIT:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// The item entries of an answer of `Describe`: one `ID|TITLE|STATUS|ICON|TOOLTIP_LENGTH` for each item.
fn items_of(text: &str) -> Vec<String> {
    let list = text.split_once("items=").map_or("", |(_, rest)| rest);
    list.split(';').filter(|item| !item.is_empty()).map(str::to_string).collect()
}

/// Whether the answer lists an item with this title.
fn has_title(text: &str, title: &str) -> bool {
    items_of(text).iter().any(|item| item.split('|').nth(1) == Some(title))
}

/// The length of the tooltip text of the item with this title, `None` when it is not listed.
fn tip_len_of(text: &str, title: &str) -> Option<String> {
    items_of(text)
        .iter()
        .find(|item| item.split('|').nth(1) == Some(title))
        .and_then(|item| item.split('|').nth(4).map(str::to_string))
}

/// The state of the item with this title, `None` when it is not listed.
fn status_of(text: &str, title: &str) -> Option<String> {
    items_of(text)
        .iter()
        .find(|item| item.split('|').nth(1) == Some(title))
        .and_then(|item| item.split('|').nth(2).map(str::to_string))
}

/// An item of the test: its title, and the calls that the program made to it, as the test records them.
#[derive(Clone)]
struct Item {
    title: Arc<Mutex<String>>,
    calls: Arc<Mutex<Vec<String>>>,
    /// The text of the tooltip, which the item sends with its properties.
    tooltip: Arc<Mutex<String>>,
    /// The number of reads of the properties: each `GetAll` reads `Title` once.
    reads: Arc<AtomicUsize>,
    /// The first read of the properties waits until `release` is set, when `hold` is set (and then `hold` is cleared).
    hold: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
}

impl Item {
    fn new(title: &str) -> Item {
        Item {
            title: Arc::new(Mutex::new(title.to_string())),
            calls: Arc::new(Mutex::new(Vec::new())),
            tooltip: Arc::new(Mutex::new(String::new())),
            reads: Arc::new(AtomicUsize::new(0)),
            hold: Arc::new(AtomicBool::new(false)),
            release: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// Waits until `release` is set. The wait does not block the connection of the item: a poll that is not ready asks
/// to be polled again after a short time.
async fn until_released(release: Arc<AtomicBool>) {
    std::future::poll_fn(move |cx| {
        if release.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        let waker = cx.waker().clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            waker.wake();
        });
        Poll::Pending
    })
    .await
}

/// The `ToolTip` of an item: its icon name, its pixmaps, its title and its text.
type ToolTip = (String, Vec<(i32, i32, Vec<u8>)>, String, String);

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn id(&self) -> String {
        "tray-test".to_string()
    }

    #[zbus(property)]
    async fn title(&self) -> zbus::fdo::Result<String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.hold.swap(false, Ordering::SeqCst) {
            until_released(self.release.clone()).await;
        }
        Ok(self.title.lock().expect("the title").clone())
    }

    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        (String::new(), Vec::new(), String::new(), self.tooltip.lock().expect("the tooltip").clone())
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "Active".to_string()
    }

    fn activate(&self, x: i32, y: i32) {
        self.calls.lock().expect("the calls").push(format!("Activate {x} {y}"));
    }
}

/// An item offered on the bus: its connection (which keeps it on the bus), and its handles. `name` is a well-known name
/// of the item, which the shell may find by its name alone.
fn offer(bus: &PrivateBus, name: Option<&str>, title: &str) -> (Connection, Item) {
    let item = Item::new(title);
    let client = zbus::block_on(async {
        let mut builder = zbus::connection::Builder::address(bus.address.as_str());
        if let Some(name) = name {
            builder = builder.name(name);
        }
        builder.serve_at("/StatusNotifierItem", item.clone()).build().await.expect("the item connects")
    });
    (client, item)
}

/// Registers the item of `client` at the watcher of the bus by its path, as a program does.
fn register(client: &Connection, path_or_name: &str) {
    zbus::block_on(client.call_method(
        Some(WATCHER),
        WATCHER_PATH,
        Some(WATCHER_IFACE),
        "RegisterStatusNotifierItem",
        &(path_or_name,),
    ))
    .expect("the registration is answered");
}

/// The shell's answer to a call that the test makes to the watcher name, if one answers.
fn register_if_answered(client: &Connection, path_or_name: &str) -> bool {
    zbus::block_on(client.call_method(
        Some(WATCHER),
        WATCHER_PATH,
        Some(WATCHER_IFACE),
        "RegisterStatusNotifierItem",
        &(path_or_name,),
    ))
    .is_ok()
}

/// The control's `Activate` of an item, by its id `OWNER PATH`.
fn activate(client: &Connection, id: &str) {
    zbus::block_on(client.call_method(Some(CONTROL), CONTROL_PATH, Some(CONTROL), "Activate", &(id,)))
        .expect("Activate is answered");
}

/// The other watcher of the test: it serves `org.kde.StatusNotifierWatcher` with the list of items that the test sets.
#[derive(Clone)]
struct Other {
    items: Arc<Mutex<Vec<String>>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Other {
    fn register_status_notifier_item(&self, _service: &str) {}

    fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().expect("the items").clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }
}

/// A watcher of the test that owns the name with `items` in its list. Drop the connection to let it go.
fn other_watcher(bus: &PrivateBus, items: &[String]) -> Connection {
    other_watcher_with_list(bus, items).0
}

/// The other watcher with the list that the test changes: the connection, and the list.
fn other_watcher_with_list(bus: &PrivateBus, items: &[String]) -> (Connection, Arc<Mutex<Vec<String>>>) {
    let list = Arc::new(Mutex::new(items.to_vec()));
    let other = Other { items: list.clone() };
    let client = zbus::block_on(async {
        zbus::connection::Builder::address(bus.address.as_str())
            .name(WATCHER)
            .serve_at(WATCHER_PATH, other)
            .build()
            .await
            .expect("the watcher connects")
    });
    (client, list)
}

/// Emits a signal of the other watcher, as a watcher does.
fn emit_from_watcher(client: &Connection, name: &str, entry: &str) {
    zbus::block_on(client.emit_signal(Option::<&str>::None, WATCHER_PATH, WATCHER_IFACE, name, &(entry,)))
        .expect("the signal is sent");
}

/// Emits `NewTitle` from an item, as a program does when its title changes.
fn emit_new_title(client: &Connection) {
    zbus::block_on(client.emit_signal(
        Option::<&str>::None,
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
        "NewTitle",
        &(),
    ))
    .expect("the signal is sent");
}

#[test]
fn an_item_offered_by_a_program_appears_changes_and_gets_its_activation() {
    let bus = PrivateBus::start();
    let (_tray, client, _dir) = tray(&bus, "offer", 1);
    let (item_client, item) = offer(&bus, None, "Alpha");
    register(&item_client, "/StatusNotifierItem");
    wait_within("the item is listed", || has_title(&describe(&client), "Alpha"));
    assert_eq!(status_of(&describe(&client), "Alpha").as_deref(), Some("active"), "{}", describe(&client));
    // The item changes its title and says so: the tray reads the properties again.
    *item.title.lock().expect("the title") = "Beta".to_string();
    zbus::block_on(item_client.emit_signal(
        Option::<&str>::None,
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
        "NewTitle",
        &(),
    ))
    .expect("the signal is sent");
    wait_within("the new title is listed", || has_title(&describe(&client), "Beta"));
    assert!(!has_title(&describe(&client), "Alpha"), "the old title is gone: {}", describe(&client));
    // A click on the item: the program makes the `Activate` call, which the item receives with the coordinates 0 and 0.
    let id = format!("{} /StatusNotifierItem", item_client.unique_name().expect("the item has a name"));
    activate(&client, &id);
    wait_within("the item gets its Activate", || {
        item.calls.lock().expect("the calls").iter().any(|c| c == "Activate 0 0")
    });
}

#[test]
fn an_item_whose_connection_drops_leaves_without_a_goodbye() {
    let bus = PrivateBus::start();
    let (_tray, client, _dir) = tray(&bus, "drop", 1);
    let (item_client, _item) = offer(&bus, None, "Gone");
    register(&item_client, "/StatusNotifierItem");
    wait_within("the item is listed", || has_title(&describe(&client), "Gone"));
    // Dropping the connection ends it without a message to the watcher, as a crash does.
    drop(item_client);
    wait_within("the item leaves", || !has_title(&describe(&client), "Gone"));
}

#[test]
fn a_restarted_shell_finds_an_item_by_its_name_alone_and_again_when_the_item_registers() {
    let bus = PrivateBus::start();
    // The item owns its well-known name and registers once, by its path.
    let (item_client, _item) = offer(&bus, Some("org.kde.StatusNotifierItem-tray-restart"), "Kept");
    let (tray_one, client_one, _dir_one) = tray(&bus, "restart_one", 1);
    register(&item_client, "/StatusNotifierItem");
    wait_within("the item is listed", || has_title(&describe(&client_one), "Kept"));
    // The shell is killed; the item stays on the bus. The next shell has the item by its name alone: nobody registers.
    drop(tray_one);
    drop(client_one);
    let (_tray_two, client_two, _dir_two) = tray(&bus, "restart_two", 1);
    wait_within("the item is found by its name", || has_title(&describe(&client_two), "Kept"));
}

#[test]
fn an_item_that_registers_again_after_a_restart_is_listed_once() {
    let bus = PrivateBus::start();
    let (item_client, _item) = offer(&bus, None, "Again");
    let (tray_one, client_one, _dir_one) = tray(&bus, "again_one", 1);
    register(&item_client, "/StatusNotifierItem");
    wait_within("the item is listed", || has_title(&describe(&client_one), "Again"));
    drop(tray_one);
    drop(client_one);
    let (_tray_two, client_two, _dir_two) = tray(&bus, "again_two", 1);
    // The item registers again, as it does when the watcher comes back: the same owner and path is one item.
    register(&item_client, "/StatusNotifierItem");
    wait_within("the item is listed", || has_title(&describe(&client_two), "Again"));
    assert_eq!(items_of(&describe(&client_two)).len(), 1, "{}", describe(&client_two));
}

#[test]
fn another_watcher_makes_the_shell_a_host_and_taking_over_keeps_the_items() {
    let bus = PrivateBus::start();
    let (item_client, _item) = offer(&bus, None, "Hosted");
    let entry = format!("{}/StatusNotifierItem", item_client.unique_name().expect("the name"));
    let other = other_watcher(&bus, &[entry]);
    let (_tray, client, _dir) = tray(&bus, "host", 1);
    // Host only: the item of the other watcher's list is listed, and the shell does not answer the registrations.
    wait_within("the item of the other watcher is listed", || has_title(&describe(&client), "Hosted"));
    // The other watcher goes away: the shell takes the name, and what it lists stays.
    drop(other);
    wait_within("the shell takes the name", || register_if_answered(&item_client, "/StatusNotifierItem"));
    assert!(has_title(&describe(&client), "Hosted"), "the item stays: {}", describe(&client));
}

#[test]
fn a_reload_keeps_the_items_and_reads_them_again() {
    let bus = PrivateBus::start();
    let (item_client, _item) = offer(&bus, None, "Kept on reload");
    let (_tray, client, dir) = tray(&bus, "reload", 1);
    register(&item_client, "/StatusNotifierItem");
    wait_within("the item is listed", || has_title(&describe(&client), "Kept on reload"));
    fs::write(dir.join("main.kl"), program(2)).expect("the edit is written");
    wait_within("the reload runs the second edition", || describe(&client).starts_with("edition=2 "));
    assert!(has_title(&describe(&client), "Kept on reload"), "the item stays after the reload: {}", describe(&client));
}

#[test]
fn a_read_that_a_reload_cuts_off_is_made_again() {
    let bus = PrivateBus::start();
    let (item_client, item) = offer(&bus, None, "Before");
    // The first read of the item's properties is held: its answer does not come before the reload.
    item.hold.store(true, Ordering::SeqCst);
    let (_tray, client, dir) = tray(&bus, "cut_off", 1);
    register(&item_client, "/StatusNotifierItem");
    wait_within("the first read is held", || item.reads.load(Ordering::SeqCst) == 1);
    fs::write(dir.join("main.kl"), program(2)).expect("the edit is written");
    wait_within("the reload runs the second edition", || describe(&client).starts_with("edition=2 "));
    // The item changes its title and says so: the tray reads the item again, as the reload has cut the held read off.
    *item.title.lock().expect("the title") = "After".to_string();
    emit_new_title(&item_client);
    wait_within("the new title is listed", || has_title(&describe(&client), "After"));
    item.release.store(true, Ordering::SeqCst);
}

#[test]
fn reads_asked_for_while_one_runs_are_joined_into_one_more() {
    let bus = PrivateBus::start();
    let (item_client, item) = offer(&bus, None, "Joined");
    item.hold.store(true, Ordering::SeqCst);
    let (_tray, client, _dir) = tray(&bus, "joined", 1);
    register(&item_client, "/StatusNotifierItem");
    wait_within("the first read is held", || item.reads.load(Ordering::SeqCst) == 1);
    // Three changes while the read runs: they are joined into one read after it.
    for _ in 0..3 {
        emit_new_title(&item_client);
    }
    thread::sleep(Duration::from_millis(300));
    item.release.store(true, Ordering::SeqCst);
    wait_within("the item is listed", || has_title(&describe(&client), "Joined"));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(item.reads.load(Ordering::SeqCst), 2, "the first read and one more for the three changes");
}

#[test]
fn a_read_that_fails_keeps_the_item_it_showed() {
    let bus = PrivateBus::start();
    let (item_client, _item) = offer(&bus, None, "Shown");
    let (_tray, client, _dir) = tray(&bus, "keep", 1);
    register(&item_client, "/StatusNotifierItem");
    wait_within("the item is listed", || has_title(&describe(&client), "Shown"));
    // The item stops serving its object, but its connection stays on the bus: the reads fail with `UnknownObject`,
    // which is not a sign that the owner is gone, so the three tries fail and the item stays.
    zbus::block_on(item_client.object_server().remove::<Item, _>("/StatusNotifierItem"))
        .expect("the object is removed");
    emit_new_title(&item_client);
    // The three tries are 500 ms apart: the last one has failed after about one second.
    thread::sleep(Duration::from_millis(2000));
    assert!(has_title(&describe(&client), "Shown"), "the item it showed stays: {}", describe(&client));
}

#[test]
fn another_watcher_takes_an_item_out_when_it_says_so() {
    let bus = PrivateBus::start();
    let (item_client, _item) = offer(&bus, None, "Removed");
    let entry = format!("{}/StatusNotifierItem", item_client.unique_name().expect("the name"));
    let (other, list) = other_watcher_with_list(&bus, std::slice::from_ref(&entry));
    let (_tray, client, _dir) = tray(&bus, "unregistered", 1);
    wait_within("the item of the other watcher is listed", || has_title(&describe(&client), "Removed"));
    // The other watcher takes the item out of its list and says so: the item is gone, and its list is not read in
    // again.
    list.lock().expect("the list").clear();
    emit_from_watcher(&other, "StatusNotifierItemUnregistered", &entry);
    wait_within("the item leaves", || !has_title(&describe(&client), "Removed"));
    thread::sleep(Duration::from_millis(300));
    assert!(!has_title(&describe(&client), "Removed"), "the item stays gone: {}", describe(&client));
    drop(other);
}

#[test]
fn the_tray_lists_at_most_one_hundred_items() {
    let bus = PrivateBus::start();
    let (_tray, client, _dir) = tray(&bus, "limit", 1);
    // One more item than the limit: its registration is not taken in.
    let offered: Vec<(Connection, Item)> = (1..=101).map(|n| offer(&bus, None, &format!("Many {n}"))).collect();
    for (item_client, _) in &offered {
        register(item_client, "/StatusNotifierItem");
    }
    wait_within("one hundred items are listed", || items_of(&describe(&client)).len() == 100);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(items_of(&describe(&client)).len(), 100, "{}", describe(&client));
    assert!(!has_title(&describe(&client), "Many 101"), "the item over the limit is not listed: {}", describe(&client));
}

#[test]
fn a_tooltip_text_is_cut_to_four_thousand_characters() {
    let bus = PrivateBus::start();
    let (item_client, item) = offer(&bus, None, "Long tip");
    *item.tooltip.lock().expect("the tooltip") = "t".repeat(4500);
    let (_tray, client, _dir) = tray(&bus, "tooltip", 1);
    register(&item_client, "/StatusNotifierItem");
    wait_within("the item is listed", || has_title(&describe(&client), "Long tip"));
    assert_eq!(tip_len_of(&describe(&client), "Long tip").as_deref(), Some("4000"), "{}", describe(&client));
}
