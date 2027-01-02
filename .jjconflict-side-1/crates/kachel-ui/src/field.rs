//! The state of a `TextField` (ADR 0101, #254): the text its cursor belongs to, the cursor and the offset of the text.
//! The render side keeps it by identity, as it keeps the offset of a `Scroll`; an edit changes it here before the
//! program has answered (`pending`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use kachel_render::paint::caret_stops_in;
use kachel_render::FontSystem;
use unicode_segmentation::UnicodeSegmentation;

use crate::layout::computed;
use crate::message::KeyPress;
use crate::{Kind, Node};

/// The state of every `TextField` of a surface, by identity (ADR 0101, point 4).
pub(crate) type Fields = HashMap<Arc<str>, Field>;

/// The state of one `TextField` (ADR 0101, point 4).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Field {
    /// The text the cursor belongs to: the program's, or the edited one until the program has answered.
    pub(crate) text: Arc<str>,
    /// A byte place on a cluster boundary of `text`.
    pub(crate) cursor: usize,
    /// The other end of the selection, a byte place on a cluster boundary of `text`. Equal to `cursor` when nothing is
    /// selected (ADR 0101, #255).
    pub(crate) anchor: usize,
    /// The offset of the text in logical pixels (`field_offset`).
    pub(crate) offset: f32,
    /// An edit was sent and not answered yet: `text` is shown instead of the program's.
    pub(crate) pending: bool,
    /// The `secret` prop of the node, as `place` took it: the field shows a dot for each cluster of `text` (ADR 0119).
    /// It is not state: a change of the prop is taken at the next placement.
    pub(crate) secret: bool,
}

/// A change the keys make to the text of a field (ADR 0101, points 5 to 7).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FieldEdit {
    Insert(String),
    /// Deletes the cluster before the cursor, or with `word` the text back to the start of the word before.
    Backspace {
        word: bool,
    },
    /// Deletes the cluster after the cursor, or with `word` the text up to the end of the word after.
    Delete {
        word: bool,
    },
    /// Moves the cursor back by a cluster, or by a word with `word`. With `select` the anchor stays (Shift); without
    /// it the anchor goes with the cursor, and Left without `word` ends a selection at its start (ADR 0101, #255).
    Left {
        word: bool,
        select: bool,
    },
    Right {
        word: bool,
        select: bool,
    },
    Home {
        select: bool,
    },
    End {
        select: bool,
    },
    /// Selects the whole text: the anchor at its start, the cursor at its end (Ctrl+A).
    SelectAll,
}

impl Field {
    /// The state of a field that shows `text`: the cursor at the start, the text not moved, nothing pending.
    pub(crate) fn of(text: &str) -> Field {
        Field { text: Arc::from(text), cursor: 0, anchor: 0, offset: 0.0, pending: false, secret: false }
    }

    /// The selected bytes: what lies between the anchor and the cursor; `None` when they are equal.
    pub(crate) fn selection(&self) -> Option<Range<usize>> {
        (self.anchor != self.cursor).then(|| self.anchor.min(self.cursor)..self.anchor.max(self.cursor))
    }

    /// Takes the text of the program. While an edit is pending the program's text is not taken: the program has not
    /// answered it yet.
    pub(crate) fn follow(&mut self, text: &str) {
        if self.pending || *self.text == *text {
            return;
        }
        // The cursor stays before the text that stood behind it, when the new text still ends with that text.
        let behind = self.text.get(self.cursor..).unwrap_or("");
        let cursor = if text.ends_with(behind) { text.len() - behind.len() } else { self.cursor.min(text.len()) };
        self.cursor = floor(text, cursor);
        self.anchor = self.cursor;
        self.text = Arc::from(text);
    }

    /// The program answered the last edit with `text`: nothing is pending, and the text is taken (`follow`).
    pub(crate) fn answer(&mut self, text: &str) {
        self.pending = false;
        self.follow(text);
    }

    /// Puts the anchor and the cursor at these byte places. They come from the text that was drawn last, and an edit
    /// may have changed it since: each goes to the boundary of `text` at or before it. Returns whether one moved.
    pub(crate) fn select(&mut self, anchor: usize, cursor: usize) -> bool {
        let to = (floor(&self.text, anchor), floor(&self.text, cursor));
        let moved = to != (self.anchor, self.cursor);
        (self.anchor, self.cursor) = to;
        moved
    }

    /// Moves the cursor to the end of the text, and the anchor with it.
    pub(crate) fn move_to_end(&mut self) {
        self.cursor = self.text.len();
        self.anchor = self.cursor;
    }

    /// Moves the cursor to `to`; without `select` the anchor goes with it.
    fn move_cursor(&mut self, to: usize, select: bool) {
        self.cursor = to;
        if !select {
            self.anchor = to;
        }
    }

    /// Takes `new` as the text, with the cursor and the anchor at `cursor`. Returns whether the text changed; then it
    /// is pending. The same text only moves the cursor.
    fn replace(&mut self, new: String, cursor: usize) -> bool {
        self.cursor = cursor;
        self.anchor = cursor;
        if *self.text == *new {
            return false;
        }
        self.text = Arc::from(new);
        self.pending = true;
        true
    }

    /// Applies `edit` to the text and the cursor. Returns whether the text changed; then it is pending. An edit that
    /// changes nothing changes nothing. An insert, a Backspace or a Delete replaces or removes a selection (#255).
    pub(crate) fn apply(&mut self, edit: &FieldEdit) -> bool {
        let text = Arc::clone(&self.text);
        let cursor = self.cursor;
        let selection = self.selection();
        let (from, to) = match edit {
            FieldEdit::Insert(inserted) => {
                if inserted.is_empty() {
                    return false;
                }
                let (from, to) = selection.map_or((cursor, cursor), |range| (range.start, range.end));
                let mut new = String::with_capacity(text.len() + inserted.len());
                new.push_str(&text[..from]);
                new.push_str(inserted);
                new.push_str(&text[to..]);
                let at = ceil(&new, from + inserted.len());
                return self.replace(new, at);
            }
            FieldEdit::Backspace { word } => match selection {
                Some(range) => (range.start, range.end),
                None => {
                    let target =
                        if *word { word_left(&text, cursor, self.secret) } else { prev_boundary(&text, cursor) };
                    (target, cursor)
                }
            },
            FieldEdit::Delete { word } => match selection {
                Some(range) => (range.start, range.end),
                None => {
                    let target =
                        if *word { word_right(&text, cursor, self.secret) } else { next_boundary(&text, cursor) };
                    (cursor, target)
                }
            },
            FieldEdit::Left { word, select } => {
                let to = match selection {
                    Some(range) if !word && !select => range.start,
                    _ if *word => word_left(&text, cursor, self.secret),
                    _ => prev_boundary(&text, cursor),
                };
                self.move_cursor(to, *select);
                return false;
            }
            FieldEdit::Right { word, select } => {
                let to = match selection {
                    Some(range) if !word && !select => range.end,
                    _ if *word => word_right(&text, cursor, self.secret),
                    _ => next_boundary(&text, cursor),
                };
                self.move_cursor(to, *select);
                return false;
            }
            FieldEdit::Home { select } => {
                self.move_cursor(0, *select);
                return false;
            }
            FieldEdit::End { select } => {
                self.move_cursor(text.len(), *select);
                return false;
            }
            FieldEdit::SelectAll => {
                self.anchor = 0;
                self.cursor = text.len();
                return false;
            }
        };
        if from == to {
            return false;
        }
        let mut new = String::with_capacity(text.len());
        new.push_str(&text[..from]);
        new.push_str(&text[to..]);
        // The text around the cut may join to one cluster.
        let at = ceil(&new, from);
        self.replace(new, at)
    }
}

/// What a key does to a focused `TextField` (ADR 0101, point 6): an edit of its text, or its submit, and the clipboard
/// keys (ADR 0101, #255, points 9 and 10).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FieldKey {
    Edit(FieldEdit),
    Submit,
    /// Ctrl+C: the selection goes to the clipboard.
    Copy,
    /// Ctrl+X: the selection goes to the clipboard and is removed.
    Cut,
    /// Ctrl+V: the clipboard goes in at the cursor, as one line.
    Paste,
}

/// The key of a focused `TextField` that the field takes before any `on_key` (ADR 0101, point 6), if it takes this
/// press: the named edits, the text that is typed, and Return with an `on_submit` (`submits`). Keys with Alt or Super
/// are not taken, nor Return or Home or End with Ctrl; a Ctrl key that no edit names is not taken either. Ctrl+A,
/// Ctrl+C, Ctrl+X and Ctrl+V are taken without Shift too (ADR 0101, #255, point 9).
pub(crate) fn field_key(press: &KeyPress, submits: bool) -> Option<FieldKey> {
    if press.alt || press.logo {
        return None;
    }
    let ctrl = press.ctrl;
    let select = press.shift;
    let edit = |edit: FieldEdit| Some(FieldKey::Edit(edit));
    match press.name.as_str() {
        "a" | "A" if ctrl && !select => return edit(FieldEdit::SelectAll),
        "c" | "C" if ctrl && !select => return Some(FieldKey::Copy),
        "x" | "X" if ctrl && !select => return Some(FieldKey::Cut),
        "v" | "V" if ctrl && !select => return Some(FieldKey::Paste),
        "BackSpace" => return edit(FieldEdit::Backspace { word: ctrl }),
        "Delete" | "KP_Delete" => return edit(FieldEdit::Delete { word: ctrl }),
        "Left" | "KP_Left" => return edit(FieldEdit::Left { word: ctrl, select }),
        "Right" | "KP_Right" => return edit(FieldEdit::Right { word: ctrl, select }),
        "Home" | "KP_Home" if !ctrl => return edit(FieldEdit::Home { select }),
        "End" | "KP_End" if !ctrl => return edit(FieldEdit::End { select }),
        "Return" | "KP_Enter" if submits && !ctrl => return Some(FieldKey::Submit),
        _ => {}
    }
    let typed = !press.text.is_empty() && !ctrl && !press.text.chars().any(char::is_control);
    typed.then(|| FieldKey::Edit(FieldEdit::Insert(press.text.clone())))
}

/// The most characters (grapheme clusters) that a paste takes (#257). The whole line is shaped at each key, about 3 ms for
/// 1,000 characters, so a large text pasted by mistake would stop the shell for seconds.
const MAX_PASTE: usize = 10_000;

/// The text a paste makes of the clipboard's `text` (ADR 0101, #255, point 11): one line. A line break at the end goes;
/// each other line break (`\r\n`, `\n` or `\r`) and each tab is a space, and the other control characters go. It ends after
/// `MAX_PASTE` characters (#257).
pub(crate) fn one_line(text: &str) -> String {
    let text = text.trim_end_matches(['\r', '\n']);
    let mut line = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                line.push(' ');
            }
            '\r' | '\n' | '\t' => line.push(' '),
            c if c.is_control() => {}
            c => line.push(c),
        }
    }
    if let Some((end, _)) = line.grapheme_indices(true).nth(MAX_PASTE) {
        line.truncate(end);
    }
    line
}

/// The byte places that are boundaries of a grapheme cluster of `text`, the end of the text included, in order.
fn boundaries(text: &str) -> Vec<usize> {
    let mut places: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
    places.push(text.len());
    places
}

/// The largest boundary of `text` that is at most `at`.
fn floor(text: &str, at: usize) -> usize {
    let places = boundaries(text);
    places[places.partition_point(|&place| place <= at).saturating_sub(1)]
}

/// The smallest boundary of `text` that is at least `at`; the end of the text when there is none.
fn ceil(text: &str, at: usize) -> usize {
    let places = boundaries(text);
    places.get(places.partition_point(|&place| place < at)).copied().unwrap_or(text.len())
}

/// The number of clusters of `text` before the byte place `at`, a boundary of `text`. The scene counts in clusters
/// (#255).
pub(crate) fn clusters_before(text: &str, at: usize) -> usize {
    text.get(..at).map_or(0, |before| before.graphemes(true).count())
}

/// The character that a secret field shows for each cluster of its text (ADR 0119, point 2).
pub(crate) const DOT: &str = "\u{2022}";

/// The text a field shows: `text` itself, or one dot for each of its clusters when `secret` (ADR 0119). Layout, paint
/// and the caret stops all shape this text, and their byte places are the places of this text (`shown_at`).
pub(crate) fn shown(text: &str, secret: bool) -> Cow<'_, str> {
    if secret {
        Cow::Owned(DOT.repeat(clusters_before(text, text.len())))
    } else {
        Cow::Borrowed(text)
    }
}

/// The byte place in `shown(text, secret)` of the boundary `at` of `text` (ADR 0119).
pub(crate) fn shown_at(text: &str, secret: bool, at: usize) -> usize {
    if secret {
        clusters_before(text, at) * DOT.len()
    } else {
        at
    }
}

/// The boundary of `text` of the byte place `at` in `shown(text, secret)`: the inverse of `shown_at` (ADR 0119).
pub(crate) fn real_at(text: &str, secret: bool, at: usize) -> usize {
    if secret {
        boundaries(text).get(at / DOT.len()).copied().unwrap_or(text.len())
    } else {
        at
    }
}

/// The boundary before `at`, which is a boundary of `text`; 0 at the start.
fn prev_boundary(text: &str, at: usize) -> usize {
    let places = boundaries(text);
    places[places.partition_point(|&place| place < at).saturating_sub(1)]
}

/// The boundary after `at`, which is a boundary of `text`; the end of the text when there is none.
fn next_boundary(text: &str, at: usize) -> usize {
    ceil(text, at + 1)
}

/// The start of the last word of `text` that starts before `at`, else 0 (Ctrl+Left). A secret text is one word (ADR 0119).
fn word_left(text: &str, at: usize, secret: bool) -> usize {
    if secret {
        return 0;
    }
    text.unicode_word_indices().map(|(start, _)| start).take_while(|&start| start < at).last().unwrap_or(0)
}

/// The end of the first word of `text` that ends after `at`, else the end of the text (Ctrl+Right). A secret text is one
/// word (ADR 0119).
fn word_right(text: &str, at: usize, secret: bool) -> usize {
    if secret {
        return text.len();
    }
    text.unicode_word_indices().map(|(start, word)| start + word.len()).find(|&end| end > at).unwrap_or(text.len())
}

/// The caret stops of the text `text` of `node`, shaped in the face of the node (`shifted`, `cursor_at`).
fn stops_of(node: &Node, text: &str, fonts: &mut FontSystem) -> Vec<(usize, f32)> {
    let c = computed(node);
    let face = node.data.look.fonts.face(c.font, c.font_weight);
    let system = node.data.look.fonts.system();
    caret_stops_in(fonts, face, system, text, c.text_size, c.font_weight)
}

/// The cursor of `node`'s field for a press at `x` on the surface (ADR 0101, point 3, #254): the cluster boundary nearest
/// to the place of `x` in the shown text. The place is `x` less the box's place, divided by the scale of the node, less
/// the left padding, plus the offset of the text. 0 for a node without a state or an empty text.
pub(crate) fn cursor_at(node: &Node, x: f32, fonts: &mut FontSystem) -> usize {
    let Some(field) = node.field.as_ref().filter(|field| !field.text.is_empty()) else {
        return 0;
    };
    let shown = shown(&field.text, field.secret);
    real_at(&field.text, field.secret, nearest(&stops_of(node, &shown, fonts), in_text(node, x)))
}

/// The place in the shown text of `node` under the point `x` on the surface: the box's place, divided by the scale of
/// the node, less the left padding, plus the offset of the text.
fn in_text(node: &Node, x: f32) -> f32 {
    let c = computed(node);
    let scale = if node.bounds.w > 0.0 { node.painted.w / node.bounds.w } else { 1.0 };
    let offset = node.field.as_ref().map_or(0.0, |field| field.offset);
    (x - node.painted.x) / scale - c.padding[3] + offset
}

/// The word that a double click at `x` on the surface selects (ADR 0101, #255, point 6): the segment of the word
/// boundaries that holds the cluster under the point. The cluster is the one whose two caret stops lie around the
/// point: before the start the first cluster, behind the end the last one. An empty text gives 0..0.
pub(crate) fn segment_at(node: &Node, x: f32, fonts: &mut FontSystem) -> Range<usize> {
    let Some(field) = node.field.as_ref().filter(|field| !field.text.is_empty()) else {
        return 0..0;
    };
    if field.secret {
        return 0..field.text.len();
    }
    let stops = stops_of(node, &shown(&field.text, field.secret), fonts);
    let at = in_text(node, x);
    let Some(index) = stops.windows(2).position(|pair| at < pair[1].1).or(stops.len().checked_sub(2)) else {
        return 0..0;
    };
    let byte = stops[index].0;
    field
        .text
        .split_word_bound_indices()
        .map(|(start, word)| start..start + word.len())
        .find(|range| range.contains(&byte))
        .unwrap_or(0..0)
}

/// The byte place of the stop nearest to `x`; the first of two equally near. 0 when there is no stop.
fn nearest(stops: &[(usize, f32)], x: f32) -> usize {
    let mut best: Option<(usize, f32)> = None;
    for &(byte, at) in stops {
        let distance = (at - x).abs();
        match best {
            Some((_, nearest)) if distance >= nearest => {}
            _ => best = Some((byte, distance)),
        }
    }
    best.map_or(0, |(byte, _)| byte)
}

/// Places the state of every `TextField` of `node` after its layout (ADR 0101, points 3 and 4): the state the render
/// side kept for its identity, else a new one. It takes the program's text, and its offset is what `field_offset`
/// computes for the cursor. The cursor of the field `autofocus`, which takes the focus with this frame, goes to the end.
pub(crate) fn place(node: &mut Node, fields: &Fields, autofocus: Option<&str>, fonts: &mut FontSystem) {
    if let Kind::TextField { text, secret, .. } = &node.data.kind {
        let mut field = fields.get(&node.ident).cloned().unwrap_or_else(|| Field::of(text));
        field.follow(text);
        field.secret = *secret;
        if autofocus == Some(&*node.ident) {
            field.move_to_end();
        }
        let placed = shifted(node, field, fonts);
        node.field = Some(placed);
    }
    for child in &mut node.children {
        place(child, fields, autofocus, fonts);
    }
}

/// The offset of the text of `field`, which is shown in the box of `node` (laid out): the text is shaped in the face of
/// the node, and its cursor's x and the width of the text give the least move that keeps the cursor in the box.
fn shifted(node: &Node, mut field: Field, fonts: &mut FontSystem) -> Field {
    let c = computed(node);
    let visible = (node.bounds.w - (c.padding[1] + c.padding[3])).max(0.0);
    let (at, width) = if field.text.is_empty() {
        (0.0, 0.0)
    } else {
        let stops = stops_of(node, &shown(&field.text, field.secret), fonts);
        let cursor = shown_at(&field.text, field.secret, field.cursor);
        let at = stops.iter().find(|(byte, _)| *byte == cursor).or(stops.last()).map_or(0.0, |&(_, x)| x);
        (at, stops.last().map_or(0.0, |&(_, x)| x))
    };
    field.offset = field_offset(field.offset, at, width, visible);
    field
}

/// The offset of the text of a `TextField` (ADR 0101, point 3, #254), in logical pixels: the least move from `offset`
/// that keeps the cursor's 1 px inside the `visible` box, given the cursor at `cursor` and the text `text_w` wide, and
/// never empty space after the text while text is hidden at the start. Zero when the text and the cursor fit.
pub(crate) fn field_offset(offset: f32, cursor: f32, text_w: f32, visible: f32) -> f32 {
    let least = (cursor + 1.0 - visible).max(0.0);
    let most = cursor.max(0.0).max(least);
    let end = (text_w + 1.0 - visible).max(0.0);
    offset.max(least).min(most).min(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::Look;
    use crate::style;
    use crate::{Bounds, Handlers, NodeData};

    /// A text and its cursor that fit the box: nothing moves, and a text that fits is shown from its start (ADR 0101,
    /// point 3, #254).
    #[test]
    fn a_text_that_fits_with_its_cursor_does_not_move() {
        assert_eq!(field_offset(0.0, 3.0, 20.0, 100.0), 0.0);
        assert_eq!(field_offset(5.0, 3.0, 20.0, 100.0), 0.0, "a text that fits is shown from its start");
        assert_eq!(field_offset(0.0, 0.0, 0.0, 100.0), 0.0, "an empty text does not move");
    }

    /// A cursor past the right edge moves the text by the least amount that keeps its 1 px inside the box; a cursor
    /// that is inside the box leaves the offset as it is.
    #[test]
    fn a_cursor_past_the_right_edge_moves_the_text_the_least_way() {
        assert_eq!(field_offset(0.0, 150.0, 200.0, 100.0), 51.0, "150 + 1 px - 100 px");
        assert_eq!(field_offset(60.0, 150.0, 200.0, 100.0), 60.0, "a cursor already inside the box keeps the offset");
    }

    /// A cursor before the start of the box moves the text back until the cursor is at its left edge.
    #[test]
    fn a_cursor_before_the_box_moves_the_text_back() {
        assert_eq!(field_offset(40.0, 10.0, 200.0, 100.0), 10.0);
    }

    /// Text hidden at the start is never followed by empty space at the end: the offset is at most the text's end
    /// plus the cursor's 1 px, less the box.
    #[test]
    fn no_empty_space_follows_the_text_while_text_is_hidden() {
        assert_eq!(field_offset(80.0, 100.0, 100.0, 50.0), 51.0, "the cursor at the end: 100 + 1 px - 50 px");
        assert_eq!(field_offset(80.0, 10.0, 100.0, 50.0), 10.0, "a cursor near the start moves the text back");
    }

    /// The text of the edit tests: a umlaut, a sharp s, a space, a family emoji (one cluster of 18 bytes), a space, an
    /// `e` with a combining acute accent (one cluster of 3 bytes) and an `x`.
    const MIXED: &str = "h\u{e4}\u{df} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} e\u{301}x";

    /// A field that shows `text` with the cursor at `cursor`.
    fn at(text: &str, cursor: usize) -> Field {
        Field { cursor, anchor: cursor, ..Field::of(text) }
    }

    /// The byte place after `prefix` in `MIXED`.
    fn after(prefix: &str) -> usize {
        MIXED.find(prefix).expect("the prefix is in the text") + prefix.len()
    }

    #[test]
    fn a_new_field_shows_its_text_with_the_cursor_at_the_start() {
        assert_eq!(
            Field::of("ab"),
            Field { text: Arc::from("ab"), cursor: 0, anchor: 0, offset: 0.0, pending: false, secret: false }
        );
    }

    /// Backspace removes one cluster before the cursor: the family emoji and the `e` with its mark are one step each.
    #[test]
    fn backspace_removes_one_cluster_before_the_cursor() {
        let mut field = at(MIXED, MIXED.len());
        assert!(field.apply(&FieldEdit::Backspace { word: false }));
        assert_eq!(&*field.text, "h\u{e4}\u{df} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} e\u{301}");
        assert_eq!(field.cursor, field.text.len());
        let mut field = at(MIXED, after("e\u{301}"));
        assert!(field.apply(&FieldEdit::Backspace { word: false }));
        assert_eq!(&*field.text, "h\u{e4}\u{df} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} x", "the mark goes with e");
        let mut field = at(MIXED, after("\u{1F467}"));
        assert!(field.apply(&FieldEdit::Backspace { word: false }));
        assert_eq!(&*field.text, "h\u{e4}\u{df}  e\u{301}x", "the emoji is one step");
        assert_eq!(field.cursor, after("h\u{e4}\u{df} "));
    }

    #[test]
    fn backspace_at_the_start_changes_nothing() {
        let mut field = at(MIXED, 0);
        assert!(!field.apply(&FieldEdit::Backspace { word: false }));
        assert_eq!(field, at(MIXED, 0), "nothing is pending either");
    }

    /// Delete removes the cluster after the cursor, the family emoji as one.
    #[test]
    fn delete_removes_one_cluster_after_the_cursor() {
        let mut field = at(MIXED, after("h\u{e4}\u{df} "));
        assert!(field.apply(&FieldEdit::Delete { word: false }));
        assert_eq!(&*field.text, "h\u{e4}\u{df}  e\u{301}x");
        assert_eq!(field.cursor, after("h\u{e4}\u{df} "));
        let mut field = at(MIXED, MIXED.len());
        assert!(!field.apply(&FieldEdit::Delete { word: false }), "at the end nothing follows");
    }

    /// What a deletion brings together may be one cluster, as the two halves of a flag are: the cursor goes behind it.
    #[test]
    fn a_deletion_that_joins_its_neighbours_puts_the_cursor_behind_the_new_cluster() {
        for (edit, cursor) in [(FieldEdit::Backspace { word: false }, 5), (FieldEdit::Delete { word: false }, 4)] {
            let mut field = at("\u{1F1E9}a\u{1F1EA}", cursor);
            assert!(field.apply(&edit));
            assert_eq!((&*field.text, field.cursor), ("\u{1F1E9}\u{1F1EA}", 8), "{edit:?}");
        }
    }

    /// Left and Right move over one cluster: the family emoji and the `e` with its mark are one step each.
    #[test]
    fn left_and_right_step_over_one_cluster() {
        let start = after("h\u{e4}\u{df} ");
        let mut field = at(MIXED, start);
        assert!(!field.apply(&FieldEdit::Right { word: false, select: false }), "a move changes no text");
        assert_eq!(field.cursor, after("h\u{e4}\u{df} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"));
        assert!(!field.pending);
        assert!(!field.apply(&FieldEdit::Left { word: false, select: false }));
        assert_eq!(field.cursor, start);
        assert!(!field.apply(&FieldEdit::Left { word: false, select: false }));
        assert_eq!(field.cursor, after("h\u{e4}\u{df}"), "the space is one step");
        assert!(!field.apply(&FieldEdit::Left { word: false, select: false }));
        assert_eq!(field.cursor, after("h\u{e4}"), "the sharp s is one step");
        assert!(!at(MIXED, 0).apply(&FieldEdit::Left { word: false, select: false }), "at the start Left stays");
    }

    #[test]
    fn home_and_end_move_to_the_ends() {
        let mut field = at(MIXED, after("e\u{301}"));
        assert!(!field.apply(&FieldEdit::Home { select: false }));
        assert_eq!(field.cursor, 0);
        assert!(!field.apply(&FieldEdit::End { select: false }));
        assert_eq!(field.cursor, MIXED.len());
    }

    /// Insert puts the text at the cursor, and the cursor goes behind it.
    #[test]
    fn insert_puts_the_text_at_the_cursor() {
        let mut field = at("ac", 1);
        assert!(field.apply(&FieldEdit::Insert("b".into())));
        assert_eq!((&*field.text, field.cursor), ("abc", 2));
        assert!(field.pending, "an edit is pending until the program answers");
        let mut field = at("ab", 1);
        assert!(!field.apply(&FieldEdit::Insert(String::new())), "an empty insert changes nothing");
        assert!(!field.pending);
    }

    /// A combining mark that joins the text before the cursor makes the cursor go up to the next boundary, so that it
    /// never sits inside a cluster.
    #[test]
    fn a_mark_inserted_at_the_cursor_joins_and_the_cursor_goes_past_it() {
        let mut field = at("ex", 1);
        assert!(field.apply(&FieldEdit::Insert("\u{301}".into())));
        assert_eq!(&*field.text, "e\u{301}x");
        assert_eq!(field.cursor, 3, "after the joined cluster, not inside it");
    }

    /// Words of "foo  bar-baz, qux": Left goes to the start of the word before, Right to the end of the word after.
    #[test]
    fn words_are_what_ctrl_moves_and_deletes_over() {
        let text = "foo  bar-baz, qux";
        let mut field = at(text, 0);
        field.apply(&FieldEdit::Right { word: true, select: false });
        assert_eq!(field.cursor, 3, "the end of foo");
        field.apply(&FieldEdit::Right { word: true, select: false });
        assert_eq!(field.cursor, 8, "the end of bar");
        field.apply(&FieldEdit::Right { word: true, select: false });
        assert_eq!(field.cursor, 12, "the end of baz");
        field.apply(&FieldEdit::Left { word: true, select: false });
        assert_eq!(field.cursor, 9, "the start of baz");
        field.apply(&FieldEdit::Left { word: true, select: false });
        assert_eq!(field.cursor, 5, "the start of bar");
        field.apply(&FieldEdit::Left { word: true, select: false });
        assert_eq!(field.cursor, 0);
        let mut field = at(text, 5);
        assert!(field.apply(&FieldEdit::Backspace { word: true }));
        assert_eq!(&*field.text, "bar-baz, qux", "back to the start of foo");
        let mut field = at(text, 0);
        assert!(field.apply(&FieldEdit::Delete { word: true }));
        assert_eq!(&*field.text, "  bar-baz, qux", "the end of foo goes");
    }

    /// A text the program sets without an edit is taken, and the cursor stays where it was when the text around it is
    /// the same (`follow`).
    #[test]
    fn follow_takes_appended_text_and_keeps_the_cursor_before_what_stood_behind_it() {
        let mut field = at("abc", 1);
        field.follow("xabc");
        assert_eq!((&*field.text, field.cursor), ("xabc", 2), "the text behind the cursor is still there");
        let mut field = at("abc", 3);
        field.follow("abcd");
        assert_eq!((&*field.text, field.cursor), ("abcd", 4), "the cursor at the end stays at the end");
    }

    #[test]
    fn follow_limits_the_cursor_to_a_cut_text() {
        let mut field = at("abcdef", 6);
        field.follow("abc");
        assert_eq!(field.cursor, 3);
        let mut field = at("abcdef", 2);
        field.follow("abc");
        assert_eq!(field.cursor, 2, "the text behind the cursor is gone, the cursor stays in the text");
    }

    #[test]
    fn follow_keeps_the_cursor_where_an_upper_cased_text_has_it() {
        let mut field = at("abc", 1);
        field.follow("ABC");
        assert_eq!((&*field.text, field.cursor), ("ABC", 1), "nothing behind the cursor matches, so it stays");
    }

    #[test]
    fn follow_of_an_emptied_text_puts_the_cursor_at_its_start() {
        let mut field = at("abc", 2);
        field.follow("");
        assert_eq!((&*field.text, field.cursor), ("", 0));
    }

    #[test]
    fn follow_of_a_wholly_different_text_keeps_the_cursor_in_it() {
        let mut field = at("abc", 2);
        field.follow("xy");
        assert_eq!((&*field.text, field.cursor), ("xy", 2));
        let mut field = at("abc", 2);
        field.follow("z");
        assert_eq!(field.cursor, 1, "the cursor is limited to the text");
    }

    /// A cursor that would land inside a cluster of the new text goes down to the boundary before it.
    #[test]
    fn follow_puts_the_cursor_on_a_cluster_boundary() {
        let mut field = at("abc", 2);
        field.follow("ab\u{301}");
        assert_eq!(field.cursor, 1, "byte 2 is inside b\u{301}, so the cursor goes to the start of that cluster");
    }

    /// While an edit is pending the program's text is not taken; the answer takes the program's text.
    #[test]
    fn follow_does_nothing_while_an_edit_is_pending_and_answer_ends_it() {
        let mut field = at("ab", 2);
        field.apply(&FieldEdit::Insert("c".into()));
        field.follow("zz");
        assert_eq!((&*field.text, field.cursor, field.pending), ("abc", 3, true));
        field.answer("abc");
        assert_eq!((&*field.text, field.cursor, field.pending), ("abc", 3, false), "the same text keeps the cursor");
        field.answer("abc!");
        assert_eq!(&*field.text, "abc!");
        assert_eq!(field.cursor, 4, "the cursor was at the end, and the text appended goes behind it");
    }

    /// A field of `text` with its cursor at `cursor`, and `secret` set.
    fn hidden(text: &str, cursor: usize) -> Field {
        Field { secret: true, ..at(text, cursor) }
    }

    /// A secret field shows one dot for each cluster of its text, and the dots are what the layout and the paint shape
    /// (ADR 0119, point 2).
    #[test]
    fn a_secret_text_shows_one_dot_per_cluster() {
        assert_eq!(shown(MIXED, true), DOT.repeat(8), "h, a umlaut, sharp s, space, the family, space, e with mark, x");
        assert_eq!(shown(MIXED, false), MIXED);
        assert_eq!(shown("", true), "");
    }

    /// The places of a secret text and of its dots agree at every cluster boundary (ADR 0119, point 2): the cursor of
    /// the text is found among the dots, and back.
    #[test]
    fn a_place_of_a_secret_text_is_the_place_of_its_dots() {
        for place in boundaries(MIXED) {
            assert_eq!(real_at(MIXED, true, shown_at(MIXED, true, place)), place, "the boundary at {place}");
        }
        assert_eq!(shown_at(MIXED, true, after("h\u{e4}\u{df} ")), 4 * DOT.len(), "four clusters before the family");
        assert_eq!(shown_at(MIXED, false, after("e\u{301}")), after("e\u{301}"), "an open text keeps its places");
    }

    /// A secret text is one word for the word keys (ADR 0119, point 3): Ctrl+Left goes to its start, Ctrl+Right to its
    /// end, and Ctrl+Backspace and Ctrl+Delete remove up to the cursor and from it.
    #[test]
    fn a_secret_text_is_one_word_for_the_word_keys() {
        let text = "foo  bar-baz, qux";
        let mut field = hidden(text, 5);
        field.apply(&FieldEdit::Left { word: true, select: false });
        assert_eq!(field.cursor, 0);
        let mut field = hidden(text, 5);
        field.apply(&FieldEdit::Right { word: true, select: false });
        assert_eq!(field.cursor, text.len());
        let mut field = hidden(text, 5);
        assert!(field.apply(&FieldEdit::Backspace { word: true }));
        assert_eq!((&*field.text, field.cursor), ("bar-baz, qux", 0));
        let mut field = hidden(text, 5);
        assert!(field.apply(&FieldEdit::Delete { word: true }));
        assert_eq!((&*field.text, field.cursor), ("foo  ", 5));
    }

    /// A secret prop that is switched on while the field has its text keeps the text and the cursor; only the word keys
    /// change (ADR 0119, point 8).
    #[test]
    fn a_secret_switched_on_while_the_text_is_there_keeps_it() {
        let mut field = at("foo bar", 7);
        field.secret = true;
        assert!(!field.apply(&FieldEdit::Left { word: true, select: false }));
        assert_eq!((&*field.text, field.cursor), ("foo bar", 0));
    }

    /// Shift with Right selects over the clusters of a secret text as over any other: the selection is in the places of
    /// the text, and its ends are the places of the dots (ADR 0119, point 2).
    #[test]
    fn a_selection_of_a_secret_text_is_a_range_of_its_clusters() {
        let mut field = hidden(MIXED, after("h\u{e4}\u{df} "));
        field.apply(&FieldEdit::Right { word: false, select: true });
        field.apply(&FieldEdit::Right { word: false, select: true });
        let range = field.selection().expect("two clusters are selected");
        assert_eq!(range, after("h\u{e4}\u{df} ")..after("\u{1F467} "), "the family and the space");
        assert_eq!(shown_at(MIXED, true, range.start), 4 * DOT.len());
        assert_eq!(shown_at(MIXED, true, range.end), 6 * DOT.len());
        assert!(!field.pending, "a selection changes no text");
    }

    /// A double click on a secret text selects all of it, since the text is one word (ADR 0119, point 3).
    #[test]
    fn a_double_click_on_a_secret_text_selects_all_of_it() {
        let mut fonts = kachel_render::font_system();
        let bounds = Bounds { x: 0.0, y: 0.0, w: 300.0, h: 30.0 };
        let node = field_node_with("ab cd", 0.0, bounds, bounds, true);
        assert_eq!(segment_at(&node, 5.0, &mut fonts), 0..5, "on the first dot");
        assert_eq!(segment_at(&node, 4.0 + 10_000.0, &mut fonts), 0..5, "behind the end");
    }

    /// A press on a secret text puts the cursor at a cluster boundary of the text, found by the dots' places (ADR 0119,
    /// point 2): the left half of a dot is the boundary before its cluster, the right half the one after it.
    #[test]
    fn a_press_on_a_secret_text_puts_the_cursor_at_a_boundary_of_the_text() {
        let mut fonts = kachel_render::font_system();
        let text = "a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}e\u{301}x";
        let bounds = Bounds { x: 0.0, y: 0.0, w: 300.0, h: 30.0 };
        let node = field_node_with(text, 0.0, bounds, bounds, true);
        let stops = stops_of(&node, &DOT.repeat(4), &mut fonts);
        let places = boundaries(text);
        assert_eq!(stops.len(), places.len(), "one dot stop per cluster boundary");
        for (k, pair) in stops.windows(2).enumerate() {
            let (x0, x1) = (pair[0].1, pair[1].1);
            let left = x0 + (x1 - x0) / 4.0;
            let right = x0 + 3.0 * (x1 - x0) / 4.0;
            assert_eq!(cursor_at(&node, 4.0 + left, &mut fonts), places[k], "the left half of dot {k}");
            assert_eq!(cursor_at(&node, 4.0 + right, &mut fonts), places[k + 1], "the right half of dot {k}");
        }
    }

    /// The key press `name` with `text` and the modifiers `mods` (`c` Ctrl, `a` Alt, `s` Shift, `l` Super).
    fn key(name: &str, text: &str, mods: &str) -> KeyPress {
        KeyPress {
            name: name.into(),
            text: text.into(),
            ctrl: mods.contains('c'),
            alt: mods.contains('a'),
            shift: mods.contains('s'),
            logo: mods.contains('l'),
            repeat: false,
        }
    }

    /// Which keys the field takes (ADR 0101, point 6): the named keys and the text, not those with Alt or Super, nor
    /// the control keys and Ctrl keys that no edit names; Return only with an `on_submit`.
    #[test]
    fn the_keys_a_field_takes() {
        use FieldEdit::*;
        let edit = |edit: FieldEdit| Some(FieldKey::Edit(edit));
        let cases = [
            (key("BackSpace", "\u{8}", ""), false, edit(Backspace { word: false })),
            (key("BackSpace", "\u{8}", "c"), false, edit(Backspace { word: true })),
            (key("Delete", "", ""), false, edit(Delete { word: false })),
            (key("KP_Delete", "", "c"), false, edit(Delete { word: true })),
            (key("Left", "", "c"), false, edit(Left { word: true, select: false })),
            (key("KP_Right", "", ""), false, edit(Right { word: false, select: false })),
            (key("Left", "", "s"), false, edit(Left { word: false, select: true })),
            (key("KP_Left", "", "cs"), false, edit(Left { word: true, select: true })),
            (key("Home", "", ""), false, edit(Home { select: false })),
            (key("KP_End", "", "s"), false, edit(End { select: true })),
            (key("a", "", "c"), false, edit(SelectAll)),
            (key("A", "", "c"), false, edit(SelectAll)),
            (key("a", "", "cs"), false, None),
            (key("a", "a", ""), false, edit(Insert("a".into()))),
            (key("a", "A", "s"), false, edit(Insert("A".into()))),
            (key("KP_1", "1", ""), false, edit(Insert("1".into()))),
            (key("space", " ", ""), false, edit(Insert(" ".into()))),
            (key("Return", "\r", ""), true, Some(FieldKey::Submit)),
            (key("KP_Enter", "\r", ""), true, Some(FieldKey::Submit)),
            (key("Return", "\r", ""), false, None),
            (key("KP_Enter", "\r", ""), false, None),
            (key("Return", "\r", "c"), true, None),
            (key("Home", "", "c"), false, None),
            (key("End", "", "c"), false, None),
            (key("a", "", "s"), false, None),
            (key("Tab", "\t", ""), false, None),
            (key("Escape", "\u{1b}", ""), false, None),
            (key("Up", "", ""), false, None),
            (key("Page_Up", "", ""), false, None),
            (key("k", "\u{b}", "c"), false, None),
            (key("a", "a", "a"), false, None),
            (key("a", "a", "l"), false, None),
            (key("Left", "", "a"), false, None),
            (key("BackSpace", "\u{8}", "l"), false, None),
            (key("a", "", ""), false, None),
            (key("c", "\u{3}", "c"), false, Some(FieldKey::Copy)),
            (key("C", "", "c"), false, Some(FieldKey::Copy)),
            (key("x", "\u{18}", "c"), false, Some(FieldKey::Cut)),
            (key("X", "", "c"), false, Some(FieldKey::Cut)),
            (key("v", "\u{16}", "c"), false, Some(FieldKey::Paste)),
            (key("V", "", "c"), false, Some(FieldKey::Paste)),
            (key("c", "", "cs"), false, None),
            (key("x", "", "ca"), false, None),
            (key("v", "", "cl"), false, None),
            (key("v", "", "a"), false, None),
            (key("c", "c", "l"), false, None),
            (key("V", "V", "s"), false, edit(Insert("V".into()))),
        ];
        for (press, submits, expected) in cases {
            assert_eq!(field_key(&press, submits), expected, "{press:?} with on_submit: {submits}");
        }
    }

    /// A pasted text is one line (ADR 0101, #255, point 11): each line break and tab is a space, a break at the end
    /// goes, other control characters go; a text of breaks alone is empty.
    #[test]
    fn a_pasted_text_becomes_one_line() {
        let cases = [
            ("a\r\nb", "a b"),
            ("a\nb", "a b"),
            ("a\rb", "a b"),
            ("a\n\nb", "a  b"),
            ("a\tb", "a b"),
            ("a\n", "a"),
            ("a\r\n\n", "a"),
            ("\n\r\n", ""),
            ("", ""),
            ("a\u{7}b", "ab"),
            ("\u{1b}\u{7f}\u{0}", ""),
            ("\u{e4}\u{1b}\u{f6} \u{df}", "\u{e4}\u{f6} \u{df}"),
            ("Gru\u{308}\u{df}e", "Gru\u{308}\u{df}e"),
        ];
        for (text, line) in cases {
            assert_eq!(one_line(text), line, "the text {text:?}");
        }
    }

    /// A pasted text ends after 10,000 characters, between two clusters (ADR 0101, #257).
    #[test]
    fn a_long_pasted_text_is_cut_between_two_characters() {
        assert_eq!(one_line(&"u\u{308}".repeat(MAX_PASTE + 5)), "u\u{308}".repeat(MAX_PASTE));
        assert_eq!(one_line(&"a".repeat(MAX_PASTE)).len(), MAX_PASTE);
    }

    /// A selected text is replaced by a pasted text at the cursor, and the cut or copied text is the selection.
    #[test]
    fn a_text_that_is_pasted_joins_the_text_at_the_cursor() {
        let mut field = selected("abcd", 1, 3);
        assert!(field.apply(&FieldEdit::Insert(one_line("x\ny"))));
        assert_eq!((&*field.text, field.cursor, field.anchor), ("ax yd", 4, 4));
    }

    #[test]
    fn move_to_end_moves_the_cursor_to_the_end() {
        let mut field = at("abc", 0);
        field.move_to_end();
        assert_eq!(field.cursor, 3);
    }

    /// A field that shows `text` with the cursor at `cursor` and the anchor at `anchor`: a selection when they differ.
    fn selected(text: &str, anchor: usize, cursor: usize) -> Field {
        Field { cursor, anchor, ..Field::of(text) }
    }

    /// Shift with Left and Right moves the cursor by clusters and keeps the anchor, so the selection grows over the
    /// family emoji and over the `e` with its mark as one step each; Right to left the selection grows the same way.
    #[test]
    fn shift_selects_over_clusters_from_either_side() {
        let emoji = after("h\u{e4}\u{df} ");
        let mut field = at(MIXED, emoji);
        field.apply(&FieldEdit::Right { word: false, select: true });
        assert_eq!(field.selection(), Some(emoji..after("\u{1F467}")), "the emoji is one step");
        assert!(!field.pending, "a selection changes no text");
        field.apply(&FieldEdit::Right { word: false, select: true });
        assert_eq!(field.selection(), Some(emoji..after("\u{1F467} ")), "the space is one step");
        field.apply(&FieldEdit::Right { word: false, select: true });
        assert_eq!(field.selection(), Some(emoji..after("e\u{301}")), "the letter with its mark is one step");
        let mut field = at(MIXED, MIXED.len());
        field.apply(&FieldEdit::Left { word: false, select: true });
        assert_eq!(field.selection(), Some(MIXED.len() - 1..MIXED.len()), "the x is selected");
        field.apply(&FieldEdit::Left { word: false, select: true });
        assert_eq!(field.selection(), Some(MIXED.find("e\u{301}").unwrap()..MIXED.len()), "the mark goes with e");
    }

    /// Shift with Ctrl selects by words, Shift with Home and End to the ends; the anchor stays where the selection
    /// began.
    #[test]
    fn shift_selects_by_word_and_to_the_ends() {
        let mut field = at("foo  bar", 0);
        field.apply(&FieldEdit::Right { word: true, select: true });
        assert_eq!(field.selection(), Some(0..3), "the word foo");
        let mut field = at(MIXED, after("e\u{301}"));
        field.apply(&FieldEdit::Home { select: true });
        assert_eq!(field.selection(), Some(0..after("e\u{301}")), "Home selects back to the start");
        let mut field = at(MIXED, after("e\u{301}"));
        field.apply(&FieldEdit::End { select: true });
        assert_eq!(field.selection(), Some(after("e\u{301}")..MIXED.len()), "End selects to the end");
        assert_eq!(field.anchor, after("e\u{301}"), "the anchor stays where the selection began");
    }

    /// Typing replaces the selection with one edit, and the cursor goes behind the letter; nothing else is removed.
    #[test]
    fn typing_replaces_the_selection() {
        let mut field = selected("abcdef", 1, 4);
        assert!(field.apply(&FieldEdit::Insert("X".into())));
        assert_eq!((&*field.text, field.cursor, field.anchor), ("aXef", 2, 2));
        assert!(field.pending);
        assert_eq!(field.selection(), None);
        let mut field = selected(MIXED, after("h\u{e4}"), after("\u{1F467}"));
        assert!(field.apply(&FieldEdit::Insert("y".into())));
        assert_eq!(&*field.text, "h\u{e4}y e\u{301}x", "the emoji between the two places is replaced");
    }

    /// Typing the selection's own text gives the same text: nothing is pending, but the cursor goes behind the letter.
    #[test]
    fn typing_the_selected_text_changes_nothing_but_the_cursor() {
        let mut field = selected("abc", 0, 2);
        assert!(!field.apply(&FieldEdit::Insert("ab".into())), "the same text is no change");
        assert_eq!((&*field.text, field.cursor, field.anchor, field.pending), ("abc", 2, 2, false));
    }

    /// Backspace and Delete remove the selection, and Ctrl with them too; nothing else goes.
    #[test]
    fn backspace_and_delete_remove_only_the_selection() {
        for edit in [
            FieldEdit::Backspace { word: false },
            FieldEdit::Backspace { word: true },
            FieldEdit::Delete { word: true },
        ] {
            let mut field = selected("abcdef", 1, 4);
            assert!(field.apply(&edit), "{edit:?}");
            assert_eq!((&*field.text, field.cursor, field.anchor), ("aef", 1, 1), "{edit:?}");
        }
    }

    /// Left and Right without Ctrl end a selection at its start or its end and move no further; with Ctrl they move
    /// from the cursor as they do without a selection.
    #[test]
    fn left_and_right_end_a_selection() {
        let mut field = selected("abcdef", 1, 4);
        assert!(!field.apply(&FieldEdit::Left { word: false, select: false }));
        assert_eq!((field.cursor, field.anchor), (1, 1), "Left goes to the start, not one step further");
        let mut field = selected("abcdef", 4, 1);
        assert!(!field.apply(&FieldEdit::Right { word: false, select: false }));
        assert_eq!((field.cursor, field.anchor), (4, 4), "Right goes to the end, not one step further");
        let mut field = selected("abc def", 0, 3);
        assert!(!field.apply(&FieldEdit::Right { word: true, select: false }));
        assert_eq!((field.cursor, field.anchor), (7, 7), "Ctrl+Right moves from the cursor to the end of the word");
    }

    /// Ctrl+A selects the whole text, and in an empty text there is nothing to select.
    #[test]
    fn select_all_selects_the_whole_text() {
        let mut field = at("abc", 1);
        assert!(!field.apply(&FieldEdit::SelectAll));
        assert_eq!((field.anchor, field.cursor, field.selection()), (0, 3, Some(0..3)));
        assert!(!field.pending, "a selection changes no text");
        let mut field = Field::of("");
        assert!(!field.apply(&FieldEdit::SelectAll));
        assert_eq!(field.selection(), None, "an empty text has no selection");
    }

    /// The program's text that is the same as the shown one keeps the selection; another text ends it, with the anchor
    /// on the cursor.
    #[test]
    fn follow_keeps_a_selection_of_the_same_text_and_ends_it_for_another() {
        let mut field = selected("abc", 0, 3);
        field.follow("abc");
        assert_eq!(field.selection(), Some(0..3), "the same text keeps the selection");
        field.follow("abcd");
        assert_eq!((field.anchor, field.cursor, field.selection()), (4, 4, None), "another text ends the selection");
    }

    /// A `TextField` node of `text` in the box `painted` (of `bounds` wide), with a left padding of 4 px and the text
    /// offset `offset` (ADR 0101, point 3): the shown text and offset as `place` leaves them.
    fn field_node(text: &str, offset: f32, bounds: Bounds, painted: Bounds) -> Node {
        field_node_with(text, offset, bounds, painted, false)
    }

    /// `field_node` with the `secret` prop of the field given (ADR 0119).
    fn field_node_with(text: &str, offset: f32, bounds: Bounds, painted: Bounds, secret: bool) -> Node {
        let data = Arc::new(NodeData {
            kind: Kind::TextField { text: text.to_string(), placeholder: String::new(), autofocus: false, secret },
            look: Look::default(),
            id: None,
            handlers: Handlers::default(),
        });
        let mut node = Node::new(Arc::from("f"), data, Vec::new());
        let c = style::Computed { text_size: 16.0, font_weight: 400, padding: [0.0, 0.0, 0.0, 4.0], ..style::NONE };
        node.folded = Some(style::Folded { computed: c, inherited: Vec::new(), inherit: style::Inherit::default() });
        node.bounds = bounds;
        node.painted = painted;
        node.field = Some(Field { text: Arc::from(text), cursor: 0, anchor: 0, offset, pending: false, secret });
        node
    }

    /// A press places the cursor at the nearest cluster boundary of the text (ADR 0101, point 3): in the left half of a
    /// cluster the cursor goes before it, in the right half after it, before the start the start and behind the end the
    /// end; an empty text gives 0. The text is the `a`, the family emoji, the `e` with its mark and an `x`, at a scale of
    /// 2 and an offset of 5 px, which the points take into account.
    #[test]
    fn a_press_puts_the_cursor_at_the_nearest_cluster_boundary() {
        let text = "a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}e\u{301}x";
        let mut fonts = kachel_render::font_system();
        let bounds = Bounds { x: 0.0, y: 0.0, w: 200.0, h: 30.0 };
        let painted = Bounds { x: 10.0, y: 20.0, w: 400.0, h: 60.0 };
        let node = field_node(text, 5.0, bounds, painted);
        let stops = stops_of(&node, text, &mut fonts);
        // A surface x of the text x, under the scale, the padding and the offset.
        let on_surface = |x_text: f32| painted.x + (x_text + 4.0 - 5.0) * 2.0;
        for pair in stops.windows(2) {
            let ((start, x0), (end, x1)) = (pair[0], pair[1]);
            let quarter = x0 + (x1 - x0) / 4.0;
            let three_quarters = x0 + 3.0 * (x1 - x0) / 4.0;
            assert_eq!(
                cursor_at(&node, on_surface(quarter), &mut fonts),
                start,
                "the left half of the cluster at {start}"
            );
            assert_eq!(cursor_at(&node, on_surface(three_quarters), &mut fonts), end, "the right half at {end}");
        }
        assert_eq!(cursor_at(&node, painted.x - 50.0, &mut fonts), 0, "before the start is the start");
        assert_eq!(cursor_at(&node, painted.x + 10_000.0, &mut fonts), text.len(), "behind the end is the end");
        let empty = field_node("", 0.0, bounds, painted);
        assert_eq!(cursor_at(&empty, painted.x + 40.0, &mut fonts), 0, "an empty text gives 0");
    }

    /// The point is taken without the scale and the offset when both are 1 and 0: the place in the box is the place in
    /// the text plus the left padding (ADR 0101, point 3).
    #[test]
    fn a_press_without_scale_or_offset_maps_the_box_to_the_text() {
        let mut fonts = kachel_render::font_system();
        let bounds = Bounds { x: 0.0, y: 0.0, w: 200.0, h: 30.0 };
        let node = field_node("abc", 0.0, bounds, bounds);
        let stops = stops_of(&node, "abc", &mut fonts);
        let (_, x_end) = stops[stops.len() - 1];
        assert_eq!(cursor_at(&node, x_end + 4.0 - 0.5, &mut fonts), 3, "the end of the text is found at its place");
        assert_eq!(cursor_at(&node, 4.0 + stops[2].1 + 0.5, &mut fonts), 2, "the boundary after 'b' is at its place");
    }

    /// A double click selects the word under the pointer (ADR 0101, #255, point 6): the segment of the word boundaries
    /// that holds the cluster the pointer is on, so a press on a space selects the space. Before the start the first
    /// cluster, behind the end the last one; an empty text gives 0..0. The scale and the offset are 1 and 0 here.
    #[test]
    fn a_double_click_selects_the_segment_under_the_pointer() {
        let mut fonts = kachel_render::font_system();
        let text = "ab cd a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}x";
        let bounds = Bounds { x: 0.0, y: 0.0, w: 300.0, h: 30.0 };
        let node = field_node(text, 0.0, bounds, bounds);
        let stops = stops_of(&node, text, &mut fonts);
        // The point in the middle of the cluster that starts at `byte`, on the surface (a scale of 1, no offset).
        let middle = |byte: usize| {
            let i = stops.iter().position(|&(at, _)| at == byte).expect("a cluster boundary");
            4.0 + (stops[i].1 + stops[i + 1].1) / 2.0
        };
        let emoji = 7;
        let x = text.find('x').expect("the x");
        assert_eq!(segment_at(&node, middle(1), &mut fonts), 0..2, "the b selects the word ab");
        assert_eq!(segment_at(&node, middle(2), &mut fonts), 2..3, "the space selects the space");
        assert_eq!(segment_at(&node, middle(3), &mut fonts), 3..5, "the c selects the word cd");
        assert_eq!(segment_at(&node, middle(emoji), &mut fonts), emoji..x, "the emoji is one segment");
        assert_eq!(segment_at(&node, 4.0 - 50.0, &mut fonts), 0..2, "before the start the first cluster");
        assert_eq!(segment_at(&node, 4.0 + 10_000.0, &mut fonts), x..x + 1, "behind the end the last cluster");
        let empty = field_node("", 0.0, bounds, bounds);
        assert_eq!(segment_at(&empty, 40.0, &mut fonts), 0..0, "an empty text gives 0..0");
    }
}
