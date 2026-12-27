//! A StatusNotifierItem that a test offers on a bus (ADR 0105, #271): a connection that serves
//! `org.kde.StatusNotifierItem` at `/StatusNotifierItem`, the way a program offers one. The item records the calls that
//! the shell makes to it, as the test reads them, and its properties and status can be changed by the test.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::thread;
use std::time::Duration;

use zbus::Connection;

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
        }
    }

    fn record(&self, call: String) {
        self.calls.lock().expect("the calls").push(call);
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
        builder.serve_at("/StatusNotifierItem", item.clone()).build().await.expect("the item connects")
    });
    (client, item)
}
