//! The covers of `kachel/media` (ADR 0104, #274): the local file of the picture at an address. A `file://` address is
//! answered at once when its file exists. An `https` address is loaded by one thread, one address after the other, the
//! newest request first; its answer goes to the cells of that address, so a late answer never shows with a newer title.
//! A headless run loads nothing from the web: its fake D-Bus file may give pictures by address.
//!
//! The loader is given to `Covers` (the program gives `kachel_cover::load`; a test gives its own, so that it never
//! reaches the web). The thread ends with its owner: dropping `Covers` closes the wait list and wakes the thread, which
//! returns after the load it runs, if any.

use crate::signal::NodeId;
use calloop::channel::Sender;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

/// The addresses that wait for the thread at most; the newest are loaded first, and an older one is dropped.
pub(crate) const WAIT_LIMIT: usize = 16;

/// A failed address is asked for again no sooner than this, when a binding asks for it anew.
pub(crate) const RETRY_AFTER: Duration = Duration::from_secs(60);

/// The answer of the thread for one address: the path of the file, or the reason it failed.
#[derive(Clone)]
pub(crate) struct Answer {
    pub(crate) url: String,
    pub(crate) outcome: Result<String, String>,
}

/// Loads the picture of an address: the path of the file made, or the reason it is refused.
pub(crate) type Loader = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// What is known of an address that was asked for.
enum Known {
    Loading,
    Failed(Instant),
    /// Dropped from the wait list before it was loaded: asked for again when a binding asks.
    Dropped,
}

/// The wait list of the thread: the addresses, the newest first, and whether the owner has ended.
#[derive(Default)]
struct Wait {
    urls: VecDeque<String>,
    closed: bool,
}

type Queue = (Mutex<Wait>, Condvar);

/// What a new generation of a reloaded run takes over from the old one: the pictures loaded, the warnings shown, and
/// the failures with their times, so that the cells keep their pictures and a warning is not repeated (ADR 0053).
#[derive(Default)]
pub struct Carry {
    loaded: HashMap<String, String>,
    warned: HashSet<String>,
    failed: HashMap<String, Instant>,
}

pub(crate) struct Covers {
    known: HashMap<String, Known>,
    /// The cells that wait for each address; the answer writes all of them.
    waiting: HashMap<String, Vec<NodeId>>,
    /// The addresses whose warning was shown in this run: one warning per address.
    warned: HashSet<String>,
    /// The pictures that the fake D-Bus file gives, by address: a full path, or the reason of a failure.
    pub(crate) fake: BTreeMap<String, Result<PathBuf, String>>,
    /// The paths of the pictures that were loaded in this run: a cell that asks for one gets it at once.
    loaded: HashMap<String, String>,
    queue: Arc<Queue>,
    answers: Sender<Answer>,
    loader: Loader,
    started: bool,
}

impl Covers {
    /// The covers of the program: pictures from the web by `kachel_cover::load` with its defaults.
    pub(crate) fn new(answers: Sender<Answer>) -> Covers {
        Covers::with_loader(answers, Arc::new(load_web))
    }

    pub(crate) fn with_loader(answers: Sender<Answer>, loader: Loader) -> Covers {
        Covers {
            known: HashMap::new(),
            waiting: HashMap::new(),
            warned: HashSet::new(),
            fake: BTreeMap::new(),
            loaded: HashMap::new(),
            queue: Arc::new((Mutex::new(Wait::default()), Condvar::new())),
            answers,
            loader,
            started: false,
        }
    }

    /// What the next generation of a reloaded run takes over.
    pub(crate) fn carry(&self) -> Carry {
        let failed = self
            .known
            .iter()
            .filter_map(|(url, known)| match known {
                Known::Failed(at) => Some((url.clone(), *at)),
                _ => None,
            })
            .collect();
        Carry { loaded: self.loaded.clone(), warned: self.warned.clone(), failed }
    }

    /// Takes over what the old generation loaded, warned and failed on.
    pub(crate) fn carry_in(&mut self, carry: Carry) {
        self.loaded = carry.loaded;
        self.warned = carry.warned;
        for (url, at) in carry.failed {
            self.known.insert(url, Known::Failed(at));
        }
    }

    /// The answer at once for an address that needs no thread: a picture that was loaded in this run and its file still
    /// exists, a `file://` address whose file exists, or an answer of the fake file. `None` when the address has to be
    /// loaded (or is not a picture at all: then the answer is "", see `ask`).
    pub(crate) fn at_once(&self, url: &str) -> Option<Result<String, String>> {
        if let Some(answer) = self.fake.get(url) {
            return Some(answer.clone().map(|path| path.to_string_lossy().into_owned()));
        }
        if let Some(path) = self.loaded.get(url).filter(|path| Path::new(path).is_file()) {
            return Some(Ok(path.clone()));
        }
        file_path(url).filter(|path| path.is_file()).map(|path| Ok(path.to_string_lossy().into_owned()))
    }

    /// Asks for the picture of `url` for `cell`, which is new (`fresh`) or old. A new cell gets its value from the
    /// return value: the answer at once, or "" while it loads. An old cell is asked again only when its address failed
    /// long enough ago or was dropped; its value changes by `answered`.
    pub(crate) fn ask(&mut self, url: &str, cell: NodeId, fresh: bool, now: Instant) -> String {
        if fresh {
            self.waiting.entry(url.to_string()).or_default().push(cell);
            // A picture of this run whose file the cache has deleted is forgotten: it is loaded again.
            if self.loaded.get(url).is_some_and(|path| !Path::new(path).is_file()) {
                self.loaded.remove(url);
            }
            match self.at_once(url) {
                Some(Ok(path)) => return path,
                Some(Err(reason)) => {
                    self.fail(url, reason, now);
                    return String::new();
                }
                None => {}
            }
        }
        let asked_again = match self.known.get(url) {
            None => true,
            Some(Known::Dropped) => true,
            Some(Known::Failed(at)) => now.duration_since(*at) >= RETRY_AFTER,
            Some(Known::Loading) => false,
        };
        if asked_again && is_web(url) && !crate::icons::headless() {
            self.enqueue(url);
        }
        String::new()
    }

    /// Forgets the cells that are released: their answers are not written. An address without cells is forgotten too.
    pub(crate) fn release(&mut self, cells: &[NodeId]) {
        for list in self.waiting.values_mut() {
            list.retain(|cell| !cells.contains(cell));
        }
        self.waiting.retain(|_, list| !list.is_empty());
    }

    /// The answer of the thread: the cells of the address, with their new value. A failure is a warning, once per
    /// address in the run (W0024).
    pub(crate) fn answered(&mut self, answer: Answer, now: Instant) -> Vec<(NodeId, String)> {
        let Answer { url, outcome } = answer;
        let value = match outcome {
            Ok(path) => {
                self.known.remove(&url);
                self.loaded.insert(url.clone(), path.clone());
                path
            }
            Err(reason) => {
                self.fail(&url, reason, now);
                String::new()
            }
        };
        let cells = self.waiting.get(&url).cloned().unwrap_or_default();
        cells.into_iter().map(|cell| (cell, value.clone())).collect()
    }

    /// A load that failed: the warning, once for each address in the run, and the time for the next ask.
    fn fail(&mut self, url: &str, reason: String, now: Instant) {
        if self.warned.insert(url.to_string()) {
            crate::logged_eprintln!("{}", warning_text(url, &reason)); // warning[W0024]
        }
        self.known.insert(url.to_string(), Known::Failed(now));
    }

    /// Puts `url` first in the wait list; the oldest request goes when the list is full. Starts the thread at first
    /// use.
    fn enqueue(&mut self, url: &str) {
        if matches!(self.known.get(url), Some(Known::Loading)) {
            return;
        }
        self.known.insert(url.to_string(), Known::Loading);
        let (lock, wake) = &*self.queue;
        let mut wait = lock_wait(lock);
        if wait.urls.len() >= WAIT_LIMIT {
            if let Some(old) = wait.urls.pop_back() {
                self.known.insert(old, Known::Dropped);
            }
        }
        wait.urls.push_front(url.to_string());
        wake.notify_one();
        drop(wait);
        if !self.started {
            self.started = true;
            let queue = Arc::clone(&self.queue);
            let answers = self.answers.clone();
            let loader = Arc::clone(&self.loader);
            thread::spawn(move || load_forever(queue, answers, loader));
        }
    }
}

impl Drop for Covers {
    /// The thread ends with its owner: the wait list is closed and the thread woken. A load that runs is not waited
    /// for.
    fn drop(&mut self) {
        let (lock, wake) = &*self.queue;
        let mut wait = lock_wait(lock);
        wait.closed = true;
        wait.urls.clear();
        drop(wait);
        wake.notify_all();
    }
}

fn lock_wait(lock: &Mutex<Wait>) -> MutexGuard<'_, Wait> {
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The loop of the thread: the newest address of the wait list, loaded by the loader. A panic of the loader (a defect
/// in decoding a picture) is an answer, not the end of the thread.
fn load_forever(queue: Arc<Queue>, answers: Sender<Answer>, loader: Loader) {
    loop {
        let url = {
            let (lock, wake) = &*queue;
            let mut wait = lock_wait(lock);
            loop {
                if wait.closed {
                    return;
                }
                if let Some(url) = wait.urls.pop_front() {
                    break url;
                }
                wait = wake.wait(wait).unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        let outcome = match catch_unwind(AssertUnwindSafe(|| loader(&url))) {
            Ok(outcome) => outcome,
            Err(_) => Err("the picture cannot be read".to_string()),
        };
        if answers.send(Answer { url, outcome }).is_err() {
            return;
        }
    }
}

/// The loader of the program: `kachel_cover::load` with its defaults.
fn load_web(url: &str) -> Result<String, String> {
    kachel_cover::load(url, &kachel_cover::Config::default())
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
}

/// An address of the web: `https` (loaded) or `http` (refused by the loader, with a warning).
fn is_web(url: &str) -> bool {
    let is = |scheme: &str| url.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme));
    is("http://") || is("https://")
}

/// The local path of a `file://` address: absolute, with an empty host or `localhost`, percent-decoded. None for any
/// other address, or one that is not a path.
pub(crate) fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.get(..7)?.eq_ignore_ascii_case("file://").then(|| &url[7..])?;
    let path = if let Some(path) = rest.strip_prefix("localhost/") {
        format!("/{path}")
    } else if rest.starts_with('/') {
        rest.to_string()
    } else {
        return None;
    };
    let decoded = percent_decode(&path)?;
    let path = PathBuf::from(decoded);
    path.is_absolute().then_some(path)
}

/// The bytes of `text` with each `%XX` made into its byte; None when an escape is not two hex digits or the bytes are
/// not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            // Exactly two hex digits: `from_str_radix` also takes a sign before them.
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The text of W0024: the address as `shown`, so a password, a query and a fragment stay out of the log.
fn warning_text(url: &str, reason: &str) -> String {
    format!("warning[W0024]: media cover `{}` is not shown: {reason}", kachel_http::shown(url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// The covers with a loader given by the test, and the channel of their answers.
    fn covers_with(
        loader: impl Fn(&str) -> Result<String, String> + Send + Sync + 'static,
    ) -> (Covers, calloop::channel::Channel<Answer>) {
        let (answers, received) = calloop::channel::channel::<Answer>();
        (Covers::with_loader(answers, Arc::new(loader)), received)
    }

    /// A loader that must not run: the test asks for nothing that loads.
    fn no_load() -> impl Fn(&str) -> Result<String, String> + Send + Sync + 'static {
        |url: &str| panic!("the test loads nothing, but asked for {url}")
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < until, "timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// The answers of the thread, until `want` of them came (or five seconds passed).
    fn collect(channel: calloop::channel::Channel<Answer>, want: usize) -> Vec<Answer> {
        let mut event_loop: calloop::EventLoop<Vec<Answer>> = calloop::EventLoop::try_new().unwrap();
        let inserted = event_loop.handle().insert_source(channel, |event, _, out| {
            if let calloop::channel::Event::Msg(answer) = event {
                out.push(answer);
            }
        });
        inserted.unwrap();
        let mut out = Vec::new();
        let until = Instant::now() + Duration::from_secs(5);
        while out.len() < want && Instant::now() < until {
            event_loop.dispatch(Some(Duration::from_millis(20)), &mut out).unwrap();
        }
        out
    }

    #[test]
    fn a_file_address_is_a_decoded_absolute_path() {
        assert_eq!(file_path("file:///home/a/b%20c.png"), Some(PathBuf::from("/home/a/b c.png")));
        assert_eq!(file_path("file://localhost/x.png"), Some(PathBuf::from("/x.png")));
        assert_eq!(file_path("file://host/x.png"), None);
        assert_eq!(file_path("file:///bad%zz"), None);
        assert_eq!(file_path("file:///a%+4"), None, "a sign is no hex digit");
        assert_eq!(file_path("file:///a%-4"), None, "a sign is no hex digit");
        assert_eq!(file_path("https://example.org/x.png"), None);
    }

    #[test]
    fn a_late_answer_writes_only_the_cells_of_its_own_address() {
        // The title changed: the old address is still loading when the new one is asked for. The old answer must not
        // reach the cell of the new address (ADR 0104, #274).
        let (mut covers, _answers) = covers_with(no_load());
        let (old_url, new_url) = ("https://covers.example.org/old.png", "https://covers.example.org/new.png");
        let (old_cell, new_cell) = (NodeId::from_word(1), NodeId::from_word(2));
        covers.known.insert(old_url.to_string(), Known::Loading);
        covers.waiting.insert(old_url.to_string(), vec![old_cell]);
        covers.known.insert(new_url.to_string(), Known::Loading);
        covers.waiting.insert(new_url.to_string(), vec![new_cell]);
        let now = Instant::now();
        let late = covers.answered(Answer { url: old_url.to_string(), outcome: Ok("/cache/old.png".into()) }, now);
        assert_eq!(late, vec![(old_cell, "/cache/old.png".to_string())]);
        let fresh = covers.answered(Answer { url: new_url.to_string(), outcome: Ok("/cache/new.png".into()) }, now);
        assert_eq!(fresh, vec![(new_cell, "/cache/new.png".to_string())]);
    }

    #[test]
    fn the_warning_shows_the_address_without_its_password_query_or_fragment() {
        let text = warning_text("https://user:PWSECRET/ONE?TWO#THREE@cdn.example.org/a.png?key=KEY", "too large");
        assert_eq!(text, "warning[W0024]: media cover `https://cdn.example.org/a.png?...` is not shown: too large");
        for secret in ["PWSECRET", "ONE", "TWO", "THREE", "KEY"] {
            assert!(!text.contains(secret), "{secret} is in {text}");
        }
    }

    #[test]
    fn a_failure_is_shown_once_per_address_and_gives_no_picture() {
        let (mut covers, _answers) = covers_with(no_load());
        let url = "https://covers.example.org/big.png";
        let cell = NodeId::from_word(3);
        covers.waiting.insert(url.to_string(), vec![cell]);
        let now = Instant::now();
        let first = covers.answered(Answer { url: url.into(), outcome: Err("too large".into()) }, now);
        assert_eq!(first, vec![(cell, String::new())]);
        assert!(covers.warned.contains(url));
        let again = covers.answered(Answer { url: url.into(), outcome: Err("too large".into()) }, now);
        assert_eq!(again, vec![(cell, String::new())], "the cell is still answered, without another warning");
        assert_eq!(covers.warned.len(), 1);
    }

    #[test]
    fn a_failed_address_is_asked_again_only_after_a_minute() {
        let (loader, loads) = recording();
        let (mut covers, _answers) = covers_with(loader);
        let url = "https://covers.example.org/later.png";
        let now = Instant::now();
        covers.known.insert(url.to_string(), Known::Failed(now));
        let soon = now + Duration::from_secs(30);
        assert_eq!(covers.ask(url, NodeId::from_word(4), false, soon), "");
        assert!(matches!(covers.known.get(url), Some(Known::Failed(_))), "still failed: no load was started");
        let later = now + Duration::from_secs(61);
        assert_eq!(covers.ask(url, NodeId::from_word(4), false, later), "");
        assert!(matches!(covers.known.get(url), Some(Known::Loading)), "asked again after a minute");
        wait_until(|| loads.lock().unwrap().iter().any(|u| u == url));
    }

    #[test]
    fn a_file_address_whose_file_is_missing_gives_no_picture_at_once() {
        let (mut covers, _answers) = covers_with(no_load());
        let url = "file:///nonexistent-kachel-cover/missing%20cover.png";
        assert_eq!(covers.at_once(url), None, "a missing file is not a picture");
        assert_eq!(covers.ask(url, NodeId::from_word(10), true, Instant::now()), "", "and it is not loaded either");
        assert!(covers.known.is_empty(), "a file address never starts a load");
    }

    #[test]
    fn a_fake_picture_answers_a_new_cell_at_once() {
        let (mut covers, _answers) = covers_with(no_load());
        covers.fake.insert("https://covers.example.org/a.png".into(), Ok(PathBuf::from("/fake/a.png")));
        covers.fake.insert("https://covers.example.org/b.png".into(), Err("too large".into()));
        let cell = NodeId::from_word(5);
        assert_eq!(covers.ask("https://covers.example.org/a.png", cell, true, Instant::now()), "/fake/a.png");
        assert_eq!(covers.ask("https://covers.example.org/b.png", NodeId::from_word(6), true, Instant::now()), "");
        assert!(covers.warned.contains("https://covers.example.org/b.png"));
    }

    #[test]
    fn an_address_without_cells_is_removed_from_the_waiting_list() {
        let (mut covers, _answers) = covers_with(no_load());
        let url = "https://covers.example.org/gone.png";
        covers.waiting.insert(url.to_string(), vec![NodeId::from_word(7)]);
        covers.release(&[NodeId::from_word(7)]);
        assert!(!covers.waiting.contains_key(url), "no cell is left: the address is forgotten");
    }

    /// The addresses that a test's loader was asked for, in order.
    type Log = Arc<Mutex<Vec<String>>>;

    /// A loader that records the addresses it is asked for, and answers with a picture of this run.
    fn recording() -> (impl Fn(&str) -> Result<String, String> + Send + Sync + 'static, Log) {
        let loads = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&loads);
        let loader = move |url: &str| {
            seen.lock().unwrap().push(url.to_string());
            Ok("/cache/recorded.png".to_string())
        };
        (loader, loads)
    }

    #[test]
    fn the_wait_list_holds_sixteen_newest_first_and_the_seventeenth_drops_the_oldest() {
        // The first address is taken by the thread and held in its loader until the gate opens; the others wait.
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate_rx = Mutex::new(gate_rx);
        let loads = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = Arc::clone(&loads);
        let loader = move |url: &str| {
            seen.lock().unwrap().push(url.to_string());
            let _ = gate_rx.lock().unwrap().recv();
            Ok("/cache/held.png".to_string())
        };
        let (mut covers, answers) = covers_with(loader);
        let urls: Vec<String> = (0..18).map(|i| format!("https://covers.example.org/{i}.png")).collect();
        let now = Instant::now();
        covers.ask(&urls[0], NodeId::from_word(1), true, now);
        wait_until(|| loads.lock().unwrap().len() == 1);
        for (i, url) in urls.iter().enumerate().skip(1) {
            covers.ask(url, NodeId::from_word(i as u64 + 1), true, now);
        }
        assert!(matches!(covers.known.get(&urls[1]), Some(Known::Dropped)), "the oldest waiting address is dropped");
        assert!(matches!(covers.known.get(&urls[2]), Some(Known::Loading)));
        {
            let wait = lock_wait(&covers.queue.0);
            assert_eq!(wait.urls.len(), WAIT_LIMIT);
            assert_eq!(wait.urls.front(), Some(&urls[17]), "the newest request is first");
            assert_eq!(wait.urls.back(), Some(&urls[2]));
        }
        for _ in 0..17 {
            gate_tx.send(()).unwrap();
        }
        wait_until(|| loads.lock().unwrap().len() == 17);
        let order = loads.lock().unwrap().clone();
        let expected: Vec<String> =
            std::iter::once(urls[0].clone()).chain((2..18).rev().map(|i| urls[i].clone())).collect();
        assert_eq!(order, expected, "the thread loads the newest first, and never the dropped address");
        drop(answers);
    }

    #[test]
    fn the_thread_ends_after_the_drop_and_the_drop_does_not_wait_for_a_running_load() {
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate_rx = Mutex::new(gate_rx);
        // The loader owns `token`: when the thread has ended and `Covers` is gone, the loader is dropped and `alive`
        // ends.
        let token = Arc::new(());
        let alive = Arc::downgrade(&token);
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let loader = move |_: &str| {
            let _held = &token;
            let _ = entered_tx.send(());
            let _ = gate_rx.lock().unwrap().recv();
            Ok("/cache/late.png".to_string())
        };
        let (mut covers, _answers) = covers_with(loader);
        covers.ask("https://covers.example.org/running.png", NodeId::from_word(1), true, Instant::now());
        entered_rx.recv_timeout(Duration::from_secs(5)).expect("the load is running");
        let started = Instant::now();
        drop(covers);
        assert!(started.elapsed() < Duration::from_millis(500), "the drop does not wait for the load");
        gate_tx.send(()).unwrap();
        wait_until(|| alive.upgrade().is_none());
    }

    #[test]
    fn a_panic_while_a_picture_is_read_is_an_answer_and_the_thread_goes_on() {
        let loader = |url: &str| {
            if url.contains("bomb") {
                panic!("a defect of a decoder");
            }
            Ok("/cache/good.png".to_string())
        };
        let (mut covers, answers) = covers_with(loader);
        let (bomb, good) = ("https://covers.example.org/bomb.png", "https://covers.example.org/good.png");
        covers.ask(bomb, NodeId::from_word(1), true, Instant::now());
        covers.ask(good, NodeId::from_word(2), true, Instant::now());
        let got = collect(answers, 2);
        assert_eq!(got.len(), 2, "the thread answers the bomb and then the good picture");
        let outcome = |url: &str| got.iter().find(|a| a.url == url).map(|a| a.outcome.clone());
        assert_eq!(outcome(bomb), Some(Err("the picture cannot be read".to_string())));
        assert_eq!(outcome(good), Some(Ok("/cache/good.png".to_string())));
    }

    #[test]
    fn a_picture_of_this_run_whose_file_is_gone_is_loaded_again() {
        let (loader, loads) = recording();
        let (mut covers, _answers) = covers_with(loader);
        let url = "https://covers.example.org/deleted.png";
        covers.loaded.insert(url.to_string(), "/cache/surely-not-there.png".to_string());
        assert_eq!(covers.ask(url, NodeId::from_word(8), true, Instant::now()), "");
        assert!(!covers.loaded.contains_key(url), "the file is gone: the picture is forgotten");
        wait_until(|| loads.lock().unwrap().iter().any(|u| u == url));
    }

    #[test]
    fn a_new_generation_keeps_its_pictures_and_its_warnings() {
        let (old_loader, _) = recording();
        let (old, _answers) = covers_with(old_loader);
        let mut old = old;
        let kept = "https://covers.example.org/kept.png";
        let pill = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/pill.png");
        old.loaded.insert(kept.to_string(), pill.to_string());
        let broken = "https://covers.example.org/broken.png";
        old.fail(broken, "too large".to_string(), Instant::now());
        let (new_loader, loads) = recording();
        let (answers, _received) = calloop::channel::channel::<Answer>();
        let mut new = Covers::with_loader(answers, Arc::new(new_loader));
        new.carry_in(old.carry());
        assert_eq!(new.ask(kept, NodeId::from_word(9), true, Instant::now()), pill, "the cell keeps its picture");
        assert!(new.warned.contains(broken), "the warning is carried: it is not shown again");
        assert!(matches!(new.known.get(broken), Some(Known::Failed(_))));
        assert!(loads.lock().unwrap().is_empty(), "nothing is loaded for the kept picture");
    }
}
