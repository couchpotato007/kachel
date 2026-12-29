//! The rule that keeps the content of the real clipboard out of the inspector's answers (ADR 0115, #292 part C, point 8).
//! It is pure: the heads of the text entries go in, and `hides` says whether a text of an answer is one of them, or part
//! of one. Case is folded, a run of white space is one space, the text is trimmed, and a trailing `…` or `...` of the
//! asked text is ignored. Lengths count characters, not bytes.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

/// What a hidden text is replaced by in an answer of the inspector, and in the log.
pub const CONCEALED: &str = "<clipboard content>";

/// The fewest characters that a text must have to be hidden as part of an entry.
const MIN_PART: usize = 4;

/// The number of characters in a row that a text shares with an entry to be hidden.
const SHARED: usize = 12;

/// The heads of the text entries of the real clipboard, normalized, ready to answer `hides`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hide {
    heads: Vec<String>,
    /// The hash of every 12 characters in a row of the heads: a long text is looked up here instead of being searched in
    /// each head. Two texts with one hash hide too much, which is the safe side.
    shared: HashSet<u64>,
}

/// The hashes of every 12 characters in a row of a normalized text; none when it is shorter.
fn windows(text: &str) -> impl Iterator<Item = u64> + '_ {
    let ends = text.char_indices().map(|(i, _)| i).chain([text.len()]).skip(SHARED);
    text.char_indices().zip(ends).map(|((start, _), end)| {
        let mut hasher = DefaultHasher::new();
        text[start..end].hash(&mut hasher);
        hasher.finish()
    })
}

/// The form of a text that the comparison uses: case folded, white space collapsed and trimmed.
pub fn normalize(text: &str) -> String {
    text.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text without a trailing ellipsis (`…`, or three dots), normalized.
fn asked(text: &str) -> String {
    let text = normalize(text);
    let trimmed = text.strip_suffix('…').or_else(|| text.strip_suffix("...")).unwrap_or(&text);
    trimmed.trim_end().to_string()
}

impl Hide {
    /// The comparison of the given heads. An empty head is no entry.
    pub fn new<'a>(heads: impl IntoIterator<Item = &'a str>) -> Hide {
        let heads: Vec<String> = heads.into_iter().map(normalize).filter(|head| !head.is_empty()).collect();
        let shared = heads.iter().flat_map(|head| windows(head)).collect();
        Hide { heads, shared }
    }

    /// Whether nothing is compared, so that no answer is changed.
    pub fn is_empty(&self) -> bool {
        self.heads.is_empty()
    }

    /// Whether `text` is hidden: it is part of an entry (4 characters or more), it shares 12 characters in a row with an
    /// entry, it contains a whole entry of 4 characters or more, or it equals an entry shorter than 4 characters.
    pub fn hides(&self, text: &str) -> bool {
        let text = asked(text);
        if text.is_empty() {
            return false;
        }
        let length = text.chars().count();
        if windows(&text).any(|window| self.shared.contains(&window)) {
            return true;
        }
        self.heads.iter().any(|head| {
            let head_length = head.chars().count();
            (length >= MIN_PART && head.contains(text.as_str()))
                || (head_length >= MIN_PART && text.contains(head.as_str()))
                || (head_length < MIN_PART && *head == text)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(head: &str) -> Hide {
        Hide::new([head])
    }

    #[test]
    fn a_part_of_an_entry_of_four_characters_or_more_is_hidden() {
        let hide = one("the quick brown fox");
        assert!(hide.hides("quick"));
        assert!(hide.hides("quic"), "four characters are the fewest that hide");
        assert!(hide.hides("brown fox"));
    }

    #[test]
    fn a_part_of_three_characters_is_not_hidden_and_an_equal_entry_of_three_is() {
        let hide = one("the quick brown fox");
        assert!(!hide.hides("qui"));
        assert!(!hide.hides("fox"), "three characters, though part of the entry, are not hidden");
        assert!(one("abc").hides("abc"), "an entry shorter than 4 characters hides the same text");
        assert!(one("abc").hides("ABC"), "case is folded");
        assert!(!one("abc def").hides("abc"), "a text of 3 characters is not hidden by a longer entry");
    }

    #[test]
    fn a_text_of_four_characters_is_hidden_when_it_is_part_of_an_entry() {
        assert!(one("abcdef").hides("abcd"));
        assert!(!one("abcdef").hides("zzzz"));
    }

    #[test]
    fn an_entry_of_four_characters_or_more_contained_in_the_text_is_hidden() {
        assert!(one("secret").hides("my secret text that is long"), "the whole entry is inside the text");
        assert!(!one("sec").hides("my sec text"), "an entry of 3 characters inside the text does not hide it");
    }

    #[test]
    fn a_text_that_shares_twelve_characters_in_a_row_is_hidden_and_eleven_are_not() {
        let entry = "alpha beta gamma delta";
        assert!(one(entry).hides("zz alpha beta g zz"), "\"alpha beta g\" is 12 characters in a row");
        assert!(
            !one(entry).hides("xx alpha beta yy"),
            "\"alpha beta \" is 11 characters in a row, and no part of 4 or more is inside"
        );
    }

    #[test]
    fn white_space_runs_and_case_do_not_matter() {
        let hide = one("Hello   World\n  again");
        assert!(hide.hides("hello world"));
        assert!(hide.hides("  HELLO\tworld  "));
        assert!(!hide.hides("hello  there"));
    }

    #[test]
    fn a_trailing_ellipsis_of_the_asked_text_is_ignored() {
        let hide = one("the quick brown fox");
        assert!(hide.hides("quick…"));
        assert!(hide.hides("quick..."));
        assert!(hide.hides("quick …"));
        assert!(!hide.hides("quick!…"));
    }

    #[test]
    fn multi_byte_text_counts_characters() {
        let hide = one("äöüßé ok");
        assert!(hide.hides("äöüß"), "four characters of two bytes each are hidden");
        assert!(!hide.hides("äöü"), "three characters are not hidden as a part");
        assert!(hide.hides("ÄÖÜß"), "case is folded for multi-byte text");
    }

    #[test]
    fn an_empty_text_hides_nothing_and_an_empty_head_is_no_entry() {
        assert!(!one("abcd").hides(""));
        assert!(!one("abcd").hides("   "));
        assert!(Hide::new([""]).is_empty());
        assert!(!Hide::new([""]).hides(""));
    }
}
