//! A StatusNotifierItem that a test offers on a bus (ADR 0105, #271): a connection that serves
//! `org.kde.StatusNotifierItem` at `/StatusNotifierItem`, the way a program offers one. The item records the calls that
//! the shell makes to it, as the test reads them, and its properties and status can be changed by the test.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::thread;
use std::time::Duration;

use zbus::{Connection, OwnedVariant, Variant};

/// The path of the menu of an item that has one (ADR 0105, #272), served on the same connection as the item.
pub const MENU_PATH: &str = "/MenuBar";
/// The `Menu` of an item without a menu, the value the programs use for it.
pub const NO_MENU: &str = "/NO_DBUSMENU";

/// The `ToolTip` of an item: its icon name, its pixmaps, its title and its text.
pub type ToolTip = (String, Vec<(i32, i32, Vec<u8>)>, String, String);

/// An item of a test: its title, its status and the calls that the shell made to it, as the test records them
/// (`Activate x y`, `SecondaryActivate x y`, `ContextMenu x y`, `Scroll delta orientation`, and `Token TEXT` for each
/// `ProvideXdgActivationToken`).
#[derive(Clone)]
pub struct Item {
    pub title: Arc<Mutex<String>>,
    pub status: Arc<Mutex<String>>,
    pub calls: Arc<Mutex<Vec<String>>>,
    /// The text of the tooltip, which the item sends with its properties.
    pub tooltip: Arc<Mutex<String>>,
    /// The number of reads of the properties: each `GetAll` reads `Title` once.
    pub reads: Arc<AtomicUsize>,
    /// The first read of the properties waits until `release` is set, when `hold` is set (and then `hold` is cleared).
    pub hold: Arc<AtomicBool>,
    pub release: Arc<AtomicBool>,
    /// The `Menu` property: `NO_MENU`, or `MENU_PATH` once `give_menu` is called.
    pub menu_path: Arc<Mutex<String>>,
    /// The `ItemIsMenu` property: an item with only its menu opens it on a left click.
    pub item_is_menu: Arc<AtomicBool>,
    /// The menu of the item, served at `MENU_PATH` by the same connection (it is used only once `give_menu` is called).
    pub menu: Menu,
}

impl Item {
    /// An active item with `title`, no tooltip and no calls.
    pub fn new(title: &str) -> Item {
        Item {
            title: Arc::new(Mutex::new(title.to_string())),
            status: Arc::new(Mutex::new("Active".to_string())),
            calls: Arc::new(Mutex::new(Vec::new())),
            tooltip: Arc::new(Mutex::new(String::new())),
            reads: Arc::new(AtomicUsize::new(0)),
            hold: Arc::new(AtomicBool::new(false)),
            release: Arc::new(AtomicBool::new(false)),
            menu_path: Arc::new(Mutex::new(NO_MENU.to_string())),
            item_is_menu: Arc::new(AtomicBool::new(false)),
            menu: Menu::new(),
        }
    }

    /// The item has the menu of `entries` (`(id, Some(label))`, or `(id, None)` for a separator), and only it when
    /// `item_is_menu` is set.
    pub fn give_menu(&self, entries: &[(i32, Option<&str>)], item_is_menu: bool) {
        *self.menu.entries.lock().expect("the entries") =
            entries.iter().map(|(id, label)| (*id, label.map(str::to_string))).collect();
        *self.menu_path.lock().expect("the menu path") = MENU_PATH.to_string();
        self.item_is_menu.store(item_is_menu, Ordering::SeqCst);
    }

    /// The entries of the submenu of the entry `parent` of the menu (`(id, label)`): the entry is a submenu, and its
    /// children are these (ADR 0105, #272). The entry must be one of `give_menu`'s, with a label.
    pub fn give_submenu(&self, parent: i32, entries: &[(i32, &str)]) {
        let kids = entries.iter().map(|(id, label)| (*id, Some(label.to_string()))).collect();
        self.menu.children.lock().expect("the children").push((parent, kids));
    }

    fn record(&self, call: String) {
        self.calls.lock().expect("the calls").push(call);
    }
}

/// The entries of a menu: `(id, Some(label))`, or `(id, None)` for a separator.
pub type MenuEntries = Vec<(i32, Option<String>)>;

/// The menu of an item, as dbusmenu (`com.canonical.dbusmenu`) gives it. Its root has the entries that the test sets:
/// `(id, Some(label))`, or `(id, None)` for a separator. The calls are recorded in `calls` as `AboutToShow ID` (which
/// answers false, so that a read is not asked for again), `Event ID EVENT` and `GetLayout`.
#[derive(Clone)]
pub struct Menu {
    pub entries: Arc<Mutex<MenuEntries>>,
    pub calls: Arc<Mutex<Vec<String>>>,
    /// The number of `GetLayout` calls.
    pub reads: Arc<AtomicUsize>,
    /// The first `GetLayout` waits until `release` is set, when `hold` is set (and then `hold` is cleared).
    pub hold: Arc<AtomicBool>,
    pub release: Arc<AtomicBool>,
    /// While set, `GetLayout` fails with `Failed`.
    pub fail: Arc<AtomicBool>,
    /// The submenus: the entry `parent` (of the root) has these children, by `give_submenu`.
    pub children: Arc<Mutex<Vec<(i32, MenuEntries)>>>,
}

impl Menu {
    fn new() -> Menu {
        Menu {
            entries: Arc::new(Mutex::new(Vec::new())),
            calls: Arc::new(Mutex::new(Vec::new())),
            reads: Arc::new(AtomicUsize::new(0)),
            hold: Arc::new(AtomicBool::new(false)),
            release: Arc::new(AtomicBool::new(false)),
            fail: Arc::new(AtomicBool::new(false)),
            children: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn record(&self, call: String) {
        self.calls.lock().expect("the calls").push(call);
    }
}

/// A node of a layout: its id, its properties and its children, each child a variant of a node.
type Node = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

/// The entry `id` with `label` as a submenu, whose children are `kids`.
fn submenu_node(id: i32, label: &Option<String>, kids: &MenuEntries) -> OwnedVariant {
    let mut props = HashMap::new();
    if let Some(label) = label {
        props.insert("label".to_string(), owned(Variant::from(label.clone())));
    }
    props.insert("children-display".to_string(), owned(Variant::from("submenu")));
    let kids = kids.iter().map(|(id, label)| entry_node(*id, label)).collect();
    let node: Node = (id, props, kids);
    owned(Variant::from(node))
}

/// The entry `id` with `label` as a node: a separator when `label` is `None`.
fn entry_node(id: i32, label: &Option<String>) -> OwnedVariant {
    let mut props = HashMap::new();
    match label {
        Some(label) => {
            props.insert("label".to_string(), owned(Variant::from(label.clone())));
        }
        None => {
            props.insert("type".to_string(), owned(Variant::from("separator")));
        }
    }
    let node: Node = (id, props, Vec::new());
    owned(Variant::from(node))
}

fn owned(value: Variant<'_>) -> OwnedVariant {
    OwnedVariant::try_from(value).expect("a value of a layout is not a file descriptor")
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "normal".to_string()
    }

    async fn get_layout(&self, _parent: i32, _depth: i32, _names: Vec<String>) -> zbus::fdo::Result<(u32, Node)> {
        self.record("GetLayout".to_string());
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.hold.swap(false, Ordering::SeqCst) {
            until_released(self.release.clone()).await;
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err(zbus::fdo::Error::Failed("the layout is not there".to_string()));
        }
        let children = self.children.lock().expect("the children").clone();
        let kids = self
            .entries
            .lock()
            .expect("the entries")
            .iter()
            .map(|(id, label)| match children.iter().find(|(parent, _)| parent == id) {
                Some((_, sub)) => submenu_node(*id, label, sub),
                None => entry_node(*id, label),
            })
            .collect();
        Ok((1, (0, HashMap::new(), kids)))
    }

    fn about_to_show(&self, id: i32) -> bool {
        self.record(format!("AboutToShow {id}"));
        false
    }

    fn event(&self, id: i32, event_id: &str, _data: Variant<'_>, _timestamp: u32) {
        self.record(format!("Event {id} {event_id}"));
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
        self.status.lock().expect("the status").clone()
    }

    #[zbus(property)]
    fn menu(&self) -> String {
        self.menu_path.lock().expect("the menu path").clone()
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        self.item_is_menu.load(Ordering::SeqCst)
    }

    fn activate(&self, x: i32, y: i32) {
        self.record(format!("Activate {x} {y}"));
    }

    fn secondary_activate(&self, x: i32, y: i32) {
        self.record(format!("SecondaryActivate {x} {y}"));
    }

    fn context_menu(&self, x: i32, y: i32) {
        self.record(format!("ContextMenu {x} {y}"));
    }

    fn scroll(&self, delta: i32, orientation: &str) {
        self.record(format!("Scroll {delta} {orientation}"));
    }

    fn provide_xdg_activation_token(&self, token: &str) {
        self.record(format!("Token {token}"));
    }
}

/// An item offered on the bus at `address`: its connection (which keeps it on the bus), and its handles. `name` is a
/// well-known name of the item, which the shell may find by its name alone.
pub fn offer_at(address: &str, name: Option<&str>, title: &str) -> (Connection, Item) {
    let item = Item::new(title);
    let client = zbus::block_on(async {
        let mut builder = zbus::connection::Builder::address(address);
        if let Some(name) = name {
            builder = builder.name(name);
        }
        builder
            .serve_at("/StatusNotifierItem", item.clone())
            .serve_at(MENU_PATH, item.menu.clone())
            .build()
            .await
            .expect("the item connects")
    });
    (client, item)
}
