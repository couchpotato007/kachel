//! The history of `kachel/clipboard` (ADR 0115, #292 part A): the texts and pictures that were on the clipboard, newest
//! first, in memory only. It is pure: no Wayland, no threads. The service records copies here, and the previews of
//! pictures are set when a worker has made them.

use std::collections::VecDeque;
use std::sync::Arc;

/// The number of characters of a text that a program gets (`Entry.text`).
pub const TEXT_CHARS: usize = 1000;

/// The limits of the history: how many entries, how many bytes in all, and how many bytes one entry may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub entries: usize,
    pub total: usize,
    pub entry: usize,
}

/// The limits of a new run and of a reloaded one: 100 entries, 32 MiB in all, 8 MiB for one entry.
pub const DEFAULT_LIMITS: Limits = Limits { entries: 100, total: 32 * 1024 * 1024, entry: 8 * 1024 * 1024 };

impl Limits {
    /// Limits from the numbers of a program: a negative number counts as zero.
    pub fn from_ints(entries: i64, total: i64, entry: i64) -> Limits {
        let clamp = |n: i64| usize::try_from(n.max(0)).unwrap_or(usize::MAX);
        Limits { entries: clamp(entries), total: clamp(total), entry: clamp(entry) }
    }
}

/// The kind of an entry: a text or a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Picture,
}

/// What was copied: a text, or a picture in the bytes it came in, with its mime type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(Arc<str>),
    Picture { mime: Arc<str>, bytes: Arc<[u8]> },
}

impl Content {
    /// The kind of the content.
    pub fn kind(&self) -> Kind {
        match self {
            Content::Text(_) => Kind::Text,
            Content::Picture { .. } => Kind::Picture,
        }
    }

    /// The size in bytes, which the limits count.
    pub fn size(&self) -> usize {
        match self {
            Content::Text(text) => text.len(),
            Content::Picture { bytes, .. } => bytes.len(),
        }
    }
}

/// The preview of a picture: its value for `Image` (`kachel-image`'s pixels, at most 256 pixels a side), and the size of
/// the picture in pixels. A picture that is broken has a broken value and the size 0 x 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub value: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// One entry: its id (never given twice in a run of the shell) and its content, and its preview when it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: u64,
    pub content: Content,
    pub preview: Option<Preview>,
}

impl Item {
    /// The text of the entry as a program sees it: the first 1000 characters of a text, `""` for a picture.
    pub fn text(&self) -> String {
        match &self.content {
            Content::Text(text) => text.chars().take(TEXT_CHARS).collect(),
            Content::Picture { .. } => String::new(),
        }
    }

    /// The pixel size of the entry: that of its preview, 0 x 0 for a text or before the preview is made.
    pub fn pixels(&self) -> (u32, u32) {
        self.preview.as_ref().map_or((0, 0), |p| (p.width, p.height))
    }
}

/// The bytes that an entry counts: its content and its preview.
fn weight(item: &Item) -> usize {
    item.content.size() + item.preview.as_ref().map_or(0, |p| p.value.len())
}

/// The history: the entries, newest first, the limits, and the next id. The id goes on across a reload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History {
    items: VecDeque<Item>,
    total: usize,
    limits: Limits,
    next_id: u64,
}

impl Default for History {
    fn default() -> History {
        History { items: VecDeque::new(), total: 0, limits: DEFAULT_LIMITS, next_id: 0 }
    }
}

impl History {
    /// An empty history with the default limits.
    pub fn new() -> History {
        History::default()
    }

    /// The entries, newest first.
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.items.iter()
    }

    /// The entry with `id`, if it is there.
    pub fn item(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }

    /// The bytes that the entries count together: their contents and their previews.
    pub fn total(&self) -> usize {
        self.total
    }

    /// The limits in force.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Records a copy. An empty text is not recorded, nor a content over the entry limit. A content that is already there
    /// moves to the top with its id and its preview. Otherwise it is listed with a new id, and the oldest entries go until the
    /// limits hold. Returns the id when the content is in the history afterwards.
    pub fn record(&mut self, content: Content) -> Option<u64> {
        if matches!(&content, Content::Text(text) if text.is_empty()) {
            return None;
        }
        if content.size() > self.limits.entry {
            return None;
        }
        if let Some(position) = self.items.iter().position(|item| item.content == content) {
            let item = self.items.remove(position).expect("the position is in the history");
            let id = item.id;
            self.items.push_front(item);
            // The limits can be lower than the history since a reload (`reloaded`).
            self.trim();
            return self.item(id).map(|item| item.id);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.total += content.size();
        self.items.push_front(Item { id, content, preview: None });
        self.trim();
        self.items.iter().any(|item| item.id == id).then_some(id)
    }

    /// Puts the entry `id` on the top, as a paste does. Returns its kind, or None for an id that is not there.
    pub fn put(&mut self, id: u64) -> Option<Kind> {
        let position = self.items.iter().position(|item| item.id == id)?;
        let item = self.items.remove(position).expect("the position is in the history");
        let kind = item.content.kind();
        self.items.push_front(item);
        Some(kind)
    }

    /// Deletes the entry `id`. Returns false for an id that is not there.
    pub fn remove(&mut self, id: u64) -> bool {
        match self.items.iter().position(|item| item.id == id) {
            Some(position) => {
                let item = self.items.remove(position).expect("the position is in the history");
                self.total -= weight(&item);
                true
            }
            None => false,
        }
    }

    /// Deletes every entry. The ids that were given are not given again.
    pub fn clear(&mut self) {
        self.items.clear();
        self.total = 0;
    }

    /// Sets the limits and trims the history at once.
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
        self.trim();
    }

    /// Sets the preview of the entry `id`. Returns false when the entry has left the history meanwhile: the preview is dropped.
    pub fn set_preview(&mut self, id: u64, preview: Preview) -> bool {
        let Some(position) = self.items.iter().position(|item| item.id == id) else {
            return false;
        };
        let before = self.items[position].preview.as_ref().map_or(0, |p| p.value.len());
        self.total = self.total - before + preview.value.len();
        self.items[position].preview = Some(preview);
        self.trim_keeping(Some(id));
        true
    }

    /// A reloaded run: the limits go back to the defaults, and nothing is dropped until the next record or `set_limits`.
    pub fn reloaded(&mut self) {
        self.limits = DEFAULT_LIMITS;
    }

    /// Drops every entry but keeps the next id, for a program that does not use the package.
    pub fn drop_entries(&mut self) {
        self.clear();
    }

    /// The oldest entries go until the number of entries and the bytes in all are within the limits.
    fn trim(&mut self) {
        self.trim_keeping(None);
    }

    /// As `trim`, but the entry `keep` stays when it is the newest one: a preview that is set never drops its own entry.
    fn trim_keeping(&mut self, keep: Option<u64>) {
        while self.items.len() > self.limits.entries || self.total > self.limits.total {
            if self.items.len() == 1 && keep == self.items.front().map(|item| item.id) {
                break;
            }
            let oldest = self.items.pop_back().expect("a history over its limit has an entry");
            self.total -= weight(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_content_again_trims_a_history_that_is_over_its_limits_since_a_reload() {
        let mut history = History::new();
        history.set_limits(Limits { entries: 200, ..DEFAULT_LIMITS });
        for n in 0..150 {
            history.record(Content::Text(n.to_string().into()));
        }
        history.reloaded();
        assert_eq!(history.items().count(), 150, "a reload alone drops nothing");
        assert_eq!(history.record(Content::Text("0".into())), Some(0));
        assert_eq!(history.items().count(), 100);
        assert_eq!(history.items().next().map(|item| item.id), Some(0));
    }

    fn text(s: &str) -> Content {
        Content::Text(Arc::from(s))
    }

    fn picture(bytes: &[u8]) -> Content {
        Content::Picture { mime: Arc::from("image/png"), bytes: Arc::from(bytes) }
    }

    fn texts(history: &History) -> Vec<String> {
        history.items().map(|item| item.text()).collect()
    }

    fn with_limits(entries: i64, total: i64, entry: i64) -> History {
        let mut history = History::new();
        history.set_limits(Limits::from_ints(entries, total, entry));
        history
    }

    #[test]
    fn the_defaults_are_a_hundred_entries_32_mib_and_8_mib_for_one_entry() {
        let history = History::new();
        assert_eq!(history.limits(), Limits { entries: 100, total: 33_554_432, entry: 8_388_608 });
    }

    #[test]
    fn an_empty_text_is_not_recorded() {
        let mut history = History::new();
        assert_eq!(history.record(text("")), None);
        assert_eq!(history.items().count(), 0);
        assert_eq!(history.total(), 0);
    }

    #[test]
    fn a_text_counts_its_bytes_and_a_picture_its_bytes() {
        let mut history = History::new();
        history.record(text("é")).expect("recorded");
        assert_eq!(history.total(), 2, "é is two bytes in UTF-8");
        history.record(picture(&[1, 2, 3])).expect("recorded");
        assert_eq!(history.total(), 5);
    }

    #[test]
    fn an_entry_over_the_entry_limit_is_not_recorded_and_one_of_exactly_the_limit_is() {
        let mut history = with_limits(100, 1000, 4);
        assert_eq!(history.record(text("12345")), None, "5 bytes is over 4");
        assert!(history.record(text("1234")).is_some(), "4 bytes is the limit");
        assert_eq!(history.total(), 4);
    }

    #[test]
    fn the_oldest_entries_go_first_when_there_are_too_many() {
        let mut history = with_limits(2, 1000, 100);
        history.record(text("a"));
        history.record(text("b"));
        history.record(text("c"));
        assert_eq!(texts(&history), vec!["c", "b"], "two entries are kept, the oldest goes");
    }

    #[test]
    fn the_total_may_be_exactly_the_limit_and_one_byte_more_drops_the_oldest() {
        let mut history = with_limits(100, 6, 100);
        history.record(text("aaa"));
        history.record(text("bbb"));
        assert_eq!(history.total(), 6, "exactly the limit is kept");
        history.record(text("c"));
        assert_eq!(texts(&history), vec!["c", "bbb"], "one byte more drops the oldest");
        assert_eq!(history.total(), 4);
    }

    #[test]
    fn a_copy_that_is_already_there_moves_to_the_top_and_keeps_its_id() {
        let mut history = History::new();
        let first = history.record(text("one")).expect("recorded");
        history.record(text("two"));
        let again = history.record(text("one")).expect("recorded again");
        assert_eq!(again, first, "the id is kept");
        assert_eq!(texts(&history), vec!["one", "two"]);
        assert_eq!(history.items().count(), 2, "no second entry");
    }

    #[test]
    fn a_picture_that_is_already_there_keeps_its_preview() {
        let mut history = History::new();
        let id = history.record(picture(&[9, 9])).expect("recorded");
        history.set_preview(id, Preview { value: vec![7], width: 2, height: 1 });
        history.record(text("other"));
        assert_eq!(history.record(picture(&[9, 9])), Some(id));
        assert_eq!(history.item(id).and_then(|i| i.preview.clone()).map(|p| p.value), Some(vec![7]));
    }

    #[test]
    fn ids_are_never_given_twice_after_a_removal_or_a_clear() {
        let mut history = History::new();
        let first = history.record(text("a")).expect("recorded");
        assert!(history.remove(first));
        let second = history.record(text("b")).expect("recorded");
        history.clear();
        let third = history.record(text("c")).expect("recorded");
        assert!(first < second && second < third, "{first} {second} {third}");
    }

    #[test]
    fn put_moves_the_entry_to_the_top_and_names_its_kind() {
        let mut history = History::new();
        let old = history.record(text("old")).expect("recorded");
        history.record(picture(&[1]));
        assert_eq!(history.put(old), Some(Kind::Text));
        assert_eq!(history.items().next().map(|item| item.id), Some(old));
    }

    #[test]
    fn put_remove_and_clear_of_an_unknown_id_do_nothing() {
        let mut history = History::new();
        history.record(text("a"));
        let before = history.clone();
        assert_eq!(history.put(999), None);
        assert!(!history.remove(999));
        assert_eq!(history, before);
    }

    #[test]
    fn remove_deletes_one_entry_and_its_bytes() {
        let mut history = History::new();
        let a = history.record(text("aa")).expect("recorded");
        history.record(text("b"));
        assert!(history.remove(a));
        assert_eq!(texts(&history), vec!["b"]);
        assert_eq!(history.total(), 1);
    }

    #[test]
    fn clear_deletes_every_entry() {
        let mut history = History::new();
        history.record(text("a"));
        history.record(text("b"));
        history.clear();
        assert_eq!(history.items().count(), 0);
        assert_eq!(history.total(), 0);
    }

    #[test]
    fn set_limits_trims_at_once() {
        let mut history = History::new();
        history.record(text("a"));
        history.record(text("b"));
        history.record(text("c"));
        history.set_limits(Limits::from_ints(1, 1000, 1000));
        assert_eq!(texts(&history), vec!["c"]);
        assert_eq!(history.total(), 1);
    }

    #[test]
    fn a_negative_limit_counts_as_zero() {
        let mut history = with_limits(-1, 1000, 1000);
        assert_eq!(history.limits().entries, 0);
        assert_eq!(history.record(text("a")), None, "no entries are kept");
        let mut history = with_limits(100, 1000, -5);
        assert_eq!(history.record(text("a")), None, "no entry may be bigger than 0 bytes");
    }

    #[test]
    fn a_text_is_cut_to_1000_characters_and_never_inside_a_character() {
        let long = "ä".repeat(1500);
        let mut history = History::new();
        let id = history.record(text(&long)).expect("recorded");
        let shown = history.item(id).expect("listed").text();
        assert_eq!(shown.chars().count(), 1000);
        assert!(shown.chars().all(|c| c == 'ä'));
        assert_eq!(history.item(id).map(|i| i.content.size()), Some(3000), "the size is the whole text in bytes");
    }

    #[test]
    fn a_preview_is_set_once_and_a_gone_entry_gets_none() {
        let mut history = History::new();
        let id = history.record(picture(&[1])).expect("recorded");
        assert!(history.set_preview(id, Preview { value: vec![2], width: 3, height: 4 }));
        assert_eq!(history.item(id).map(|i| i.pixels()), Some((3, 4)));
        history.remove(id);
        assert!(!history.set_preview(id, Preview { value: vec![], width: 0, height: 0 }));
    }

    #[test]
    fn a_reloaded_history_has_the_defaults_but_trims_nothing_until_a_record() {
        let mut history = with_limits(1, 1000, 1000);
        history.record(text("a"));
        history.record(text("b"));
        assert_eq!(texts(&history), vec!["b"]);
        let mut history = with_limits(1, 1000, 1000);
        history.record(text("a"));
        history.reloaded();
        assert_eq!(history.limits(), DEFAULT_LIMITS);
        assert_eq!(texts(&history), vec!["a"], "nothing is dropped at the reload");
        history.record(text("b"));
        assert_eq!(texts(&history), vec!["b", "a"], "the default of 100 keeps both");
    }

    #[test]
    fn dropping_the_entries_keeps_the_next_id() {
        let mut history = History::new();
        let a = history.record(text("a")).expect("recorded");
        history.drop_entries();
        assert_eq!(history.items().count(), 0);
        let b = history.record(text("b")).expect("recorded");
        assert!(b > a);
    }

    fn preview(bytes: usize) -> Preview {
        Preview { value: vec![0; bytes], width: 1, height: 1 }
    }

    #[test]
    fn a_preview_counts_its_bytes_in_the_total_and_a_replaced_one_counts_only_the_new_bytes() {
        let mut history = History::new();
        let id = history.record(picture(&[0; 10])).expect("recorded");
        assert!(history.set_preview(id, preview(4)));
        assert_eq!(history.total(), 14);
        assert!(history.set_preview(id, preview(6)));
        assert_eq!(history.total(), 16, "the old preview's 4 bytes are taken out");
    }

    #[test]
    fn removing_an_entry_takes_its_preview_out_of_the_total() {
        let mut history = History::new();
        let id = history.record(picture(&[0; 10])).expect("recorded");
        history.set_preview(id, preview(4));
        assert!(history.remove(id));
        assert_eq!(history.total(), 0);
    }

    #[test]
    fn clear_takes_the_previews_out_of_the_total() {
        let mut history = History::new();
        let id = history.record(picture(&[0; 10])).expect("recorded");
        history.set_preview(id, preview(4));
        history.clear();
        assert_eq!(history.total(), 0);
    }

    #[test]
    fn a_preview_over_the_limit_drops_the_oldest_entry() {
        let mut history = with_limits(10, 20, 100);
        let old = history.record(text("aaaaaaaaaa")).expect("recorded");
        let new = history.record(picture(&[1; 8])).expect("recorded");
        assert!(history.set_preview(new, preview(5)));
        assert!(history.item(old).is_none(), "the oldest entry goes");
        assert!(history.item(new).is_some());
        assert_eq!(history.total(), 13);
    }

    #[test]
    fn a_preview_over_the_limit_keeps_its_entry_when_it_is_the_newest() {
        let mut history = with_limits(10, 10, 100);
        let new = history.record(picture(&[1; 8])).expect("recorded");
        assert!(history.set_preview(new, preview(5)));
        assert!(history.item(new).is_some(), "the newest entry is never dropped by its own preview");
    }
}
