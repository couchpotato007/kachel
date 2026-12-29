//! The run's side of `kachel/clipboard` (ADR 0115, #292 part A): which backend answers (the fake of `--fake clipboard=FILE`,
//! or none), the history, whether the program records (it uses the package and a backend answers), the actions, and the
//! cells that show the listing. A reloaded run takes the history over; the previews of its pictures are asked for again.

use std::sync::Arc;

use calloop::channel::Sender;
use serde_json::{json, Value as Json};

use super::fake::{FakeClipboard, FakeCopy, FakeEvent};
use super::hide::Hide;
use super::history::{Content, History, Item, Kind, Limits, Preview};
use super::preview::Previews;
use super::wayland::{Real, Report};
use crate::signal::NodeId;

/// Which backend answers the package in a run. Without one the listing is empty and the actions do nothing.
#[derive(Debug, Default)]
pub enum Backend {
    #[default]
    None,
    /// The real clipboard of the display: its thread runs while a program uses the package.
    Real(Real),
    Fake(FakeClipboard),
}

/// The package's service of one run: the backend, the history, the previews, and the cells that show the listing.
pub struct Service {
    backend: Backend,
    history: History,
    /// Whether the program uses the package (an operation of it is compiled into the program), set at the start of the run.
    uses: bool,
    previews: Previews,
    cells: Vec<NodeId>,
    /// Where the real clipboard's thread sends its reports: the copies it reads and the reason why it cannot record.
    reports: Sender<Report>,
    /// Whether the real clipboard's thread failed in this run (W0028): nothing is recorded then.
    failed: bool,
}

impl Service {
    /// A service with no backend and an empty history. The previews that the thread makes are sent to `done`, and the
    /// reports of the real clipboard to `reports`.
    pub fn new(done: Sender<(u64, Preview)>, reports: Sender<Report>) -> Service {
        Service {
            backend: Backend::None,
            history: History::new(),
            uses: false,
            previews: Previews::new(done),
            cells: Vec::new(),
            reports,
            failed: false,
        }
    }

    /// Chooses the backend of the run.
    pub fn set_backend(&mut self, backend: Backend) {
        self.backend = backend;
    }

    /// Starts the run (ADR 0115, point 1): `uses` says whether the program uses the package, and `carried` is the history of the
    /// last run. The limits go back to their defaults, and a program without the package drops the entries (the next id
    /// stays). The previews that a carried picture lacks are asked for again.
    pub fn start(&mut self, uses: bool, mut carried: History) {
        carried.reloaded();
        self.history = carried;
        if !uses {
            let before = self.snapshot();
            self.history.drop_entries();
            self.forget(before);
        }
        self.uses = uses;
        self.failed = false;
        let entry = self.history.limits().entry;
        if let Backend::Real(real) = &mut self.backend {
            if uses {
                real.start(self.reports.clone(), entry);
            } else {
                real.stop();
            }
        }
        if self.recording() {
            let pending: Vec<(u64, Arc<[u8]>)> = self
                .history
                .items()
                .filter(|item| item.preview.is_none())
                .filter_map(|item| match &item.content {
                    Content::Picture { bytes, .. } => Some((item.id, Arc::clone(bytes))),
                    Content::Text(_) => None,
                })
                .collect();
            for (id, bytes) in pending {
                self.previews.ask(id, bytes);
            }
        }
    }

    /// Whether copies are recorded now: the program uses the package and a backend answers.
    pub fn recording(&self) -> bool {
        self.uses && !self.failed && !matches!(self.backend, Backend::None)
    }

    /// A copy of the clipboard (a fake's entry or one of its events). Nothing is recorded when the run does not record, and a
    /// secret copy is never recorded. Returns true when the listing changed.
    pub fn copy(&mut self, copy: FakeCopy) -> bool {
        let before = self.snapshot();
        let changed = self.record_copy(copy);
        self.forget(before);
        changed
    }

    fn record_copy(&mut self, copy: FakeCopy) -> bool {
        if !self.recording() || copy.secret {
            return false;
        }
        let bytes = match &copy.content {
            Content::Picture { bytes, .. } => Some(Arc::clone(bytes)),
            Content::Text(_) => None,
        };
        let Some(id) = self.history.record(copy.content) else {
            return false;
        };
        if let Some(bytes) = bytes {
            if self.history.item(id).is_some_and(|item| item.preview.is_none()) {
                self.previews.ask(id, bytes);
            }
        }
        true
    }

    /// The action `put`: the entry `id` goes to the top and is put on the clipboard. Returns true when the listing changed.
    pub fn put(&mut self, id: u64) -> bool {
        if matches!(self.backend, Backend::None) {
            return false;
        }
        let Some(kind) = self.history.put(id) else {
            return false;
        };
        if let Backend::Real(real) = &self.backend {
            if let Some(item) = self.history.item(id) {
                real.put(item.content.clone());
            }
        }
        self.log(format!(r#"{{"Clipboard":{{"op":"put","id":{id},"kind":"{}"}}}}"#, kind_name(kind)));
        true
    }

    /// The action `remove`: the entry `id` is deleted from the history. Returns true when it was there.
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.snapshot();
        let changed = self.remove_entry(id);
        self.forget(before);
        changed
    }

    fn remove_entry(&mut self, id: u64) -> bool {
        if matches!(self.backend, Backend::None) || !self.history.remove(id) {
            return false;
        }
        self.log(format!(r#"{{"Clipboard":{{"op":"remove","id":{id}}}}}"#));
        true
    }

    /// The action `clear`: every entry is deleted from the history.
    pub fn clear(&mut self) -> bool {
        let before = self.snapshot();
        let changed = !matches!(self.backend, Backend::None);
        if changed {
            self.history.clear();
            self.log(r#"{"Clipboard":{"op":"clear"}}"#.to_string());
        }
        self.forget(before);
        changed
    }

    /// The action `set_limits`: the limits, trimmed at once. Returns true, as the listing may have changed.
    pub fn set_limits(&mut self, limits: Limits) -> bool {
        let before = self.snapshot();
        self.history.set_limits(limits);
        self.forget(before);
        if let Backend::Real(real) = &self.backend {
            real.limit(self.history.limits().entry);
        }
        true
    }

    /// A report of the real clipboard's thread: a copy is recorded like a fake's; a failure is the warning W0028, which a run
    /// gives once for each start of the thread. Returns true when the listing changed.
    pub fn report(&mut self, report: Report) -> bool {
        match report {
            Report::Copy(content) => self.copy(FakeCopy { content, secret: false }),
            Report::Failed(reason) => {
                self.failed = true;
                crate::logged_eprintln!("warning[W0028]: kachel/clipboard cannot record the clipboard: {reason}");
                false
            }
        }
    }

    /// A preview that the thread made for the entry `id`. Returns true when the listing changed; an answer for an entry that
    /// has left the history is dropped.
    pub fn preview(&mut self, id: u64, preview: Preview) -> bool {
        if !self.previews.answered(id) {
            return false;
        }
        self.history.set_preview(id, preview)
    }

    /// Whether a preview is still to come.
    pub fn busy(&self) -> bool {
        self.previews.busy()
    }

    /// The entries that the listing shows, newest first: none when the run does not record.
    pub fn entries(&self) -> Vec<&Item> {
        if self.recording() {
            self.history.items().collect()
        } else {
            Vec::new()
        }
    }

    /// The history, as the next run takes it over (see `start`).
    pub fn carried_history(&self) -> History {
        self.history.clone()
    }

    /// The backend for the next run, with the waiting events of the fake's script; the fake's state and log go on.
    pub fn carry(&mut self, waiting: Vec<FakeEvent>) -> Backend {
        if matches!(self.backend, Backend::Real(_)) {
            // The thread goes on in the next run: it is moved, and this service has none any more.
            return std::mem::take(&mut self.backend);
        }
        match &self.backend {
            Backend::None | Backend::Real(_) => Backend::None,
            Backend::Fake(fake) => Backend::Fake(FakeClipboard {
                entries: Vec::new(),
                events: waiting,
                log: fake.log.clone(),
                log_file: fake.log_file.clone(),
            }),
        }
    }

    /// The lines of the fake's log (`fake.log service=clipboard`), or None when no fake answers.
    pub fn fake_log(&self) -> Option<Vec<String>> {
        match &self.backend {
            Backend::Fake(fake) => Some(fake.log.clone()),
            Backend::None | Backend::Real(_) => None,
        }
    }

    /// The answer of `clipboard.history`: whether the run records, the bytes of the entries, and the entries, newest first.
    /// The text and the size are those a program sees; a text is in the answer only as the program sees it.
    pub fn inspect(&self) -> Json {
        let recording = self.recording();
        let real = matches!(self.backend, Backend::Real(_));
        let entries: Vec<Json> = self
            .entries()
            .into_iter()
            .map(|item| {
                let (width, height) = item.pixels();
                let kind = match item.content.kind() {
                    Kind::Text => "text",
                    Kind::Picture => "picture",
                };
                let mut entry = json!({"id": item.id, "kind": kind, "size": item.content.size()});
                // On a display the content is the user's: only the number, kind and size are answered (ADR 0115, point 7).
                if !real {
                    entry["text"] = json!(item.text());
                    entry["width"] = json!(width);
                    entry["height"] = json!(height);
                }
                entry
            })
            .collect();
        let total = if recording { self.history.total() } else { 0 };
        json!({"recording": recording, "total": total, "entries": entries})
    }

    /// What the inspector hides while the history of the real clipboard is not empty (ADR 0115, point 8): the comparison of
    /// the texts, and the content keys of the previews of the pictures (`Image` pixels, as the scene writes them).
    pub fn guard(&self) -> Option<(Hide, Vec<String>)> {
        // Also when the recording has failed: the history is kept, and the log may hold its texts.
        if !matches!(self.backend, Backend::Real(_)) {
            return None;
        }
        let items: Vec<&Item> = self.history.items().collect();
        if items.is_empty() {
            return None;
        }
        let texts: Vec<String> =
            items.iter().filter(|item| item.content.kind() == Kind::Text).map(|item| item.text()).collect();
        let keys: Vec<String> = items
            .iter()
            .filter_map(|item| item.preview.as_ref())
            .map(|preview| format!("{:016x}", kachel_image::content_key(&preview.value)))
            .collect();
        Some((Hide::new(texts.iter().map(String::as_str)), keys))
    }

    /// The texts of the real clipboard's entries, with their ids, before an operation that may take entries out.
    fn snapshot(&self) -> Vec<(u64, String)> {
        if !matches!(self.backend, Backend::Real(_)) {
            return Vec::new();
        }
        self.history
            .items()
            .filter(|item| item.content.kind() == Kind::Text)
            .map(|item| (item.id, item.text()))
            .collect()
    }

    /// Replaces, for good, the lines of the log that hold the text of an entry that left the history since `before` (ADR 0115,
    /// point 8).
    fn forget(&self, before: Vec<(u64, String)>) {
        let kept: Vec<u64> = self.history.items().map(|item| item.id).collect();
        let gone: Vec<&str> =
            before.iter().filter(|(id, _)| !kept.contains(id)).map(|(_, text)| text.as_str()).collect();
        let hide = Hide::new(gone);
        if !hide.is_empty() {
            crate::log::conceal(&hide);
        }
    }

    /// Remembers a source cell that shows the listing.
    pub fn subscribe(&mut self, cell: NodeId) {
        if !self.cells.contains(&cell) {
            self.cells.push(cell);
        }
    }

    /// The cells that show the listing.
    pub fn cells(&self) -> &[NodeId] {
        &self.cells
    }

    /// Forgets the cells that were released.
    pub fn release(&mut self, cells: &[NodeId]) {
        self.cells.retain(|cell| !cells.contains(cell));
    }

    /// Appends a line to the fake's log, and to its file when `--fake-log` gave one.
    fn log(&mut self, line: String) {
        if let Backend::Fake(fake) = &mut self.backend {
            if let Some(path) = &fake.log_file {
                crate::fs::append_log(path, &line);
            }
            fake.log.push(line);
        }
    }
}

/// The name of a kind in the log and the inspector.
fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Text => "text",
        Kind::Picture => "picture",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(uses: bool, fake: bool) -> Service {
        let (tx, _rx) = calloop::channel::channel::<(u64, Preview)>();
        let (reports, _received) = calloop::channel::channel::<Report>();
        let mut service = Service::new(tx, reports);
        if fake {
            service.set_backend(Backend::Fake(FakeClipboard::default()));
        }
        service.start(uses, History::new());
        service
    }

    fn text(s: &str) -> FakeCopy {
        FakeCopy { content: Content::Text(Arc::from(s)), secret: false }
    }

    fn texts(service: &Service) -> Vec<String> {
        service.entries().iter().map(|item| item.text()).collect()
    }

    #[test]
    fn nothing_is_recorded_without_the_package_or_without_a_backend() {
        let mut without_package = service(false, true);
        assert!(!without_package.copy(text("a")));
        assert!(!without_package.recording());
        let mut without_backend = service(true, false);
        assert!(!without_backend.copy(text("a")));
        assert!(without_backend.entries().is_empty());
        assert_eq!(without_backend.fake_log(), None, "no fake answers");
    }

    #[test]
    fn copies_are_listed_newest_first_and_a_secret_one_is_not_recorded() {
        let mut run = service(true, true);
        assert!(run.copy(text("one")));
        assert!(!run.copy(FakeCopy { content: Content::Text(Arc::from("pw")), secret: true }));
        assert!(run.copy(text("two")));
        assert_eq!(texts(&run), vec!["two", "one"]);
    }

    #[test]
    fn put_remove_and_clear_are_logged_and_an_unknown_id_logs_nothing() {
        let mut service = service(true, true);
        service.copy(text("a"));
        service.copy(text("b"));
        let a = service.entries()[1].id;
        assert!(service.put(a));
        assert!(!service.put(999));
        assert!(service.remove(a));
        assert!(!service.remove(a), "a second remove finds nothing");
        assert!(service.clear());
        assert_eq!(
            service.fake_log(),
            Some(vec![
                r#"{"Clipboard":{"op":"put","id":0,"kind":"text"}}"#.to_string(),
                r#"{"Clipboard":{"op":"remove","id":0}}"#.to_string(),
                r#"{"Clipboard":{"op":"clear"}}"#.to_string(),
            ])
        );
    }

    #[test]
    fn a_program_without_the_package_starts_empty_but_keeps_the_ids() {
        let (tx, _rx) = calloop::channel::channel::<(u64, Preview)>();
        let (reports, _received) = calloop::channel::channel::<Report>();
        let mut first = Service::new(tx.clone(), reports.clone());
        first.set_backend(Backend::Fake(FakeClipboard::default()));
        first.start(true, History::new());
        first.copy(text("a"));
        let carried = first.carried_history();
        let mut without = Service::new(tx.clone(), reports.clone());
        without.set_backend(Backend::Fake(FakeClipboard::default()));
        without.start(false, carried.clone());
        assert!(without.entries().is_empty());
        let mut back = Service::new(tx, reports);
        back.set_backend(Backend::Fake(FakeClipboard::default()));
        back.start(true, without.carried_history());
        assert!(back.entries().is_empty(), "a reload to a program without the package and back starts empty");
        back.copy(text("b"));
        let b = back.entries()[0].id;
        assert!(b > carried.items().next().expect("a").id, "the id is not given again");
    }

    /// A reload to a program without the package drops the entries of the real clipboard: the log lines that hold their texts are
    /// hidden for good, as after `remove` and `clear` (ADR 0115, point 8).
    #[test]
    fn a_reload_that_ends_the_package_hides_the_log_lines_of_the_dropped_entries() {
        let mut first = service(true, true);
        first.copy(text("dropped-by-the-reload-5521"));
        crate::log::stdout_line(&mut std::io::sink(), "printed dropped-by-the-reload-5521");
        let (tx, _rx) = calloop::channel::channel::<(u64, Preview)>();
        let (reports, _received) = calloop::channel::channel::<Report>();
        let mut without = Service::new(tx, reports);
        without.set_backend(Backend::Real(Real::new()));
        without.start(false, first.carried_history());
        assert!(without.guard().is_none(), "the history is empty");
        assert!(crate::log::entries_since(0).iter().all(|entry| !entry.text.contains("dropped-by-the-reload-5521")));
    }

    #[test]
    fn the_fake_log_and_the_waiting_events_go_on_in_the_next_run() {
        let mut run = service(true, true);
        run.copy(text("a"));
        run.clear();
        let waiting = vec![FakeEvent { after_ms: 10, copy: text("later") }];
        let next = run.carry(waiting.clone());
        let Backend::Fake(fake) = next else { panic!("the fake goes on") };
        assert_eq!(fake.events, waiting);
        assert_eq!(fake.log.len(), 1, "the log goes on");
    }

    #[test]
    fn inspect_says_whether_the_run_records_and_lists_the_entries() {
        let mut run = service(true, true);
        run.copy(text("hello"));
        let answer = run.inspect();
        assert_eq!(answer["recording"], json!(true));
        assert_eq!(answer["total"], json!(5));
        assert_eq!(answer["entries"][0]["kind"], json!("text"));
        assert_eq!(answer["entries"][0]["text"], json!("hello"));
        let without = service(false, true).inspect();
        assert_eq!(without, json!({"recording": false, "total": 0, "entries": []}));
    }
}
