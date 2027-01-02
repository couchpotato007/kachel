//! The fuzzy search of `std/fuzzy` (ADR 0112, #284): the matching, scoring and ranking of entries by a query, on
//! plain Rust strings. `natives/fuzzy.rs` converts the runtime values to and from it.
//!
//! The rules of the match: folding of query and texts (NFKD, marks dropped, lowercase, then `ß` → `ss` and friends);
//! every word of the query must match one of the texts of an entry, each word taking the text where it scores best;
//! a word matches when its characters occur in order, and the best alignment counts (dynamic programming), with bonuses
//! for word starts and runs of characters; the texts after the first score 3/4; equal alignments keep the earliest
//! positions. Equal entry scores keep the order of the list. A text is searched in its first 1000 scalars (`MAX_TEXT`); a query
//! word longer than that matches nothing.

use unicode_normalization::char::{decompose_compatible, is_combining_mark};

/// The number of scalars of a text that a search reads. A text is searched in its first `MAX_TEXT` scalars, in the matching
/// and in the folding alike; a query word longer than that matches nothing. The positions are those of the whole text.
pub const MAX_TEXT: usize = 1000;

/// One entry that matches: its index in the list, its score and, per text, the scalar indices of the matched characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub score: i64,
    pub positions: Vec<Vec<usize>>,
}

/// Ranks `entries` by `query`: the entries that match, best score first, equal scores in the order of the list.
/// Each entry lists its texts, the most important first. An empty query matches every entry with score 0.
pub fn rank(query: &str, entries: &[Vec<&str>]) -> Vec<Hit> {
    let words: Vec<Vec<char>> = query
        .split(char::is_whitespace)
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut folded = Vec::new();
            fold_into(w, &mut folded);
            folded.iter().map(|f| f.ch).collect::<Vec<char>>()
        })
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().any(|w| w.len() > MAX_TEXT) {
        return Vec::new();
    }
    let mut scratch = Scratch::default();
    let mut folded: Vec<Vec<Folded>> = Vec::new();
    let mut ready: Vec<bool> = Vec::new();
    let mut found: Vec<Vec<usize>> = Vec::new();
    let mut hits = Vec::new();
    for (index, texts) in entries.iter().enumerate() {
        folded.resize_with(texts.len(), Vec::new);
        // A text is folded when a word may match it: most entries are rejected without that.
        ready.clear();
        ready.resize(texts.len(), false);
        let mut total = 0i64;
        found.clear();
        found.resize(texts.len(), Vec::new());
        let mut matched = true;
        for word in &words {
            let mut best: Option<(i64, usize, Vec<usize>)> = None;
            for (j, text) in texts.iter().enumerate() {
                if !may_match(word, text) {
                    continue;
                }
                if !ready[j] {
                    fold_into(searched(text), &mut folded[j]);
                    ready[j] = true;
                }
                if let Some((raw, positions)) = align(word, &folded[j], &mut scratch) {
                    let score = if j == 0 { raw } else { (raw * 3 / 4).max(1) };
                    if best.as_ref().is_none_or(|b| score > b.0) {
                        best = Some((score, j, positions));
                    }
                }
            }
            match best {
                Some((score, j, positions)) => {
                    total += score;
                    found[j].extend(positions);
                }
                None => {
                    matched = false;
                    break;
                }
            }
        }
        if !matched {
            continue;
        }
        let positions = found
            .iter()
            .enumerate()
            .map(|(j, ps)| {
                let mut scalars: Vec<usize> = ps.iter().map(|&p| folded[j][p].orig).collect();
                scalars.sort_unstable();
                scalars.dedup();
                scalars
            })
            .collect();
        hits.push(Hit { index, score: total, positions });
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.score));
    hits
}

/// Whether `word` may match `text`: false only when an ASCII text does not have the characters of the word in order. A text
/// that is not ASCII has to be folded first, so it always may.
fn may_match(word: &[char], text: &str) -> bool {
    let text = searched(text);
    if !text.is_ascii() {
        return true;
    }
    let mut bytes = text.bytes();
    word.iter().all(|&q| bytes.any(|b| char::from(b.to_ascii_lowercase()) == q))
}

/// The part of a text that a search reads: its first `MAX_TEXT` scalars.
fn searched(text: &str) -> &str {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// A character of a folded text: the folded character, the scalar index of its original and whether it starts a word
/// (only the first folded character of an original can start one).
#[derive(Debug, Clone, Copy)]
struct Folded {
    ch: char,
    orig: usize,
    start: bool,
}

/// Whether the character `c`, after `prev`, starts a word: the first one, after a character that is not alphanumeric,
/// or an uppercase letter after a lowercase one.
fn starts_word(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => !p.is_alphanumeric() || (c.is_uppercase() && p.is_lowercase()),
    }
}

/// Folds `text` into `out`: one entry per folded character, in order.
fn fold_into(text: &str, out: &mut Vec<Folded>) {
    out.clear();
    if text.is_ascii() {
        let mut prev = b' ';
        out.extend(text.bytes().enumerate().map(|(i, b)| {
            let start = !prev.is_ascii_alphanumeric() || (b.is_ascii_uppercase() && prev.is_ascii_lowercase());
            prev = b;
            Folded { ch: char::from(b.to_ascii_lowercase()), orig: i, start }
        }));
        return;
    }
    let mut prev = None;
    for (i, c) in text.chars().enumerate() {
        // A mark belongs to the letter before it: the next letter does not start a word because of it.
        if is_combining_mark(c) {
            continue;
        }
        let start = starts_word(prev, c);
        prev = Some(c);
        let mut first = true;
        fold_char(c, &mut |f| {
            out.push(Folded { ch: f, orig: i, start: start && first });
            first = false;
        });
    }
}

/// The folded characters of `c`: NFKD without marks, lowercase, then the letters that have no lowercase form of their own.
fn fold_char(c: char, out: &mut impl FnMut(char)) {
    fn emit(l: char, out: &mut impl FnMut(char)) {
        if is_combining_mark(l) {
            return;
        }
        match l {
            'ß' => {
                out('s');
                out('s');
            }
            'æ' => {
                out('a');
                out('e');
            }
            'œ' => {
                out('o');
                out('e');
            }
            'ø' => out('o'),
            'ł' => out('l'),
            'đ' => out('d'),
            'ı' => out('i'),
            other => out(other),
        }
    }
    if c.is_ascii() {
        emit(c.to_ascii_lowercase(), out);
        return;
    }
    decompose_compatible(c, |d| {
        if !is_combining_mark(d) {
            for l in d.to_lowercase() {
                emit(l, out);
            }
        }
    });
}

/// Marks a state that no alignment reaches.
const NONE: u32 = u32::MAX;
/// The score of a state that no alignment reaches: below every real score.
const NEG: i64 = i64::MIN / 4;

/// The buffers of the alignment, reused between words and texts.
#[derive(Default)]
struct Scratch {
    /// For each (query character, text character) state, the text position of the previous query character.
    back: Vec<u32>,
    prev: Vec<i64>,
    cur: Vec<i64>,
    chain_a: Vec<usize>,
    chain_b: Vec<usize>,
}

/// The positions of the alignment that ends at `end` on `layer`, one per query character, into `chain`.
fn fill_chain(back: &[u32], n: usize, layer: usize, end: usize, chain: &mut Vec<usize>) {
    chain.clear();
    chain.resize(layer + 1, 0);
    let mut p = end;
    for l in (0..=layer).rev() {
        chain[l] = p;
        if l > 0 {
            p = back[l * n + p] as usize;
        }
    }
}

/// Whether the alignment that ends at `a` on `layer` has smaller positions than the one that ends at `b`.
fn chain_less(s: &mut Scratch, n: usize, layer: usize, a: usize, b: usize) -> bool {
    fill_chain(&s.back, n, layer, a, &mut s.chain_a);
    fill_chain(&s.back, n, layer, b, &mut s.chain_b);
    s.chain_a < s.chain_b
}

/// The best alignment of `word` in `text`: its score (at least 1) and the folded positions. None if the word's
/// characters do not occur in order. Score: 16 per character; the start of a word gives 8 (16 for the first character
/// of the word); a character right after the previous one gives 8 (a character takes the larger of the two); a gap
/// costs 3 for its first skipped character and 1 for each further one; 8 if the word is the whole text.
fn align(word: &[char], text: &[Folded], s: &mut Scratch) -> Option<(i64, Vec<usize>)> {
    let (m, n) = (word.len(), text.len());
    if m == 0 || m > n {
        return None;
    }
    let mut j = 0;
    for &q in word {
        while j < n && text[j].ch != q {
            j += 1;
        }
        if j == n {
            return None;
        }
        j += 1;
    }
    s.back.clear();
    s.back.resize(m * n, NONE);
    s.prev.clear();
    s.prev.resize(n, NEG);
    for p in 0..n {
        if text[p].ch == word[0] {
            s.prev[p] = 16 + if text[p].start { 16 } else { 0 };
        }
    }
    for k in 1..m {
        s.cur.clear();
        s.cur.resize(n, NEG);
        // The best previous state at q <= p - 2: its score plus q, since a gap costs p - q + 1 from there.
        let mut run: Option<usize> = None;
        for p in 0..n {
            if p >= 2 {
                let q = p - 2;
                if s.prev[q] > NEG {
                    let better = match run {
                        None => true,
                        Some(r) => {
                            let (vq, vr) = (s.prev[q] + q as i64, s.prev[r] + r as i64);
                            vq > vr || (vq == vr && chain_less(s, n, k - 1, q, r))
                        }
                    };
                    if better {
                        run = Some(q);
                    }
                }
            }
            if text[p].ch != word[k] {
                continue;
            }
            let start = if text[p].start { 8 } else { 0 };
            let mut best: Option<(i64, usize)> = None;
            if p >= 1 && s.prev[p - 1] > NEG {
                best = Some((s.prev[p - 1] + 16 + 8, p - 1));
            }
            if let Some(r) = run {
                let v = s.prev[r] + r as i64 + 16 + start - p as i64 - 1;
                best = match best {
                    None => Some((v, r)),
                    Some((bv, bp)) => {
                        if v > bv || (v == bv && chain_less(s, n, k - 1, r, bp)) {
                            Some((v, r))
                        } else {
                            Some((bv, bp))
                        }
                    }
                };
            }
            if let Some((v, pred)) = best {
                s.cur[p] = v;
                s.back[k * n + p] = pred as u32;
            }
        }
        std::mem::swap(&mut s.prev, &mut s.cur);
    }
    let mut best: Option<(i64, usize)> = None;
    for p in 0..n {
        let v = s.prev[p];
        if v <= NEG {
            continue;
        }
        best = match best {
            None => Some((v, p)),
            Some((bv, bp)) => {
                if v > bv || (v == bv && chain_less(s, n, m - 1, p, bp)) {
                    Some((v, p))
                } else {
                    Some((bv, bp))
                }
            }
        };
    }
    let (value, end) = best?;
    let mut positions = Vec::with_capacity(m);
    fill_chain(&s.back, n, m - 1, end, &mut positions);
    // The whole text is the word exactly when both have the same length: then the one alignment is the whole text.
    let whole = if m == n { 8 } else { 0 };
    Some(((value + whole).max(1), positions))
}

#[cfg(test)]
mod tests {
    use super::{rank, Hit};

    /// The hit of the single entry `texts` for `query`, or None.
    fn one(query: &str, texts: &[&str]) -> Option<Hit> {
        rank(query, &[texts.to_vec()]).into_iter().next()
    }

    fn score(query: &str, texts: &[&str]) -> i64 {
        one(query, texts).expect("the entry matches").score
    }

    #[test]
    fn a_combining_mark_does_not_end_a_word() {
        let score = |text: &str| rank("s", &[vec![text]])[0].score;
        assert_eq!(
            score("cafe\u{301}s"),
            score("caf\u{e9}s"),
            "the letter after the mark is in the middle of the word"
        );
    }

    #[test]
    fn letters_left_out_match_but_letters_out_of_order_do_not() {
        assert!(one("fr", &["File Manager"]).is_some());
        assert!(one("xf", &["File"]).is_none());
        assert!(one("ba", &["a-b"]).is_none());
        assert!(one("ab", &["a-b"]).is_some());
    }

    #[test]
    fn case_is_ignored_in_both_directions() {
        assert_eq!(one("FIRE", &["fire"]).unwrap().positions, vec![vec![0, 1, 2, 3]]);
        assert_eq!(one("fire", &["FIRE"]).unwrap().positions, vec![vec![0, 1, 2, 3]]);
    }

    #[test]
    fn accents_match_without_them_both_ways() {
        assert_eq!(one("uber", &["Über"]).unwrap().positions, vec![vec![0, 1, 2, 3]]);
        assert_eq!(one("Über", &["uber"]).unwrap().positions, vec![vec![0, 1, 2, 3]]);
        assert_eq!(one("ex", &["e\u{301}x"]).unwrap().positions, vec![vec![0, 2]]);
        assert_eq!(one("e\u{301}x", &["éx"]).unwrap().positions, vec![vec![0, 1]]);
        assert_eq!(one("e", &["é"]).unwrap().positions, vec![vec![0]]);
    }

    #[test]
    fn strasse_matches_strasse_with_sharp_s_and_marks_its_scalars() {
        // `ß` folds to `ss`: the two `s` of the query both mark the one scalar `ß` (index 4).
        assert_eq!(one("strasse", &["Straße"]).unwrap().positions, vec![vec![0, 1, 2, 3, 4, 5]]);
        assert!(one("Straße", &["strasse"]).is_some());
    }

    #[test]
    fn a_word_start_beats_a_letter_in_the_middle() {
        let file = one("fm", &["File Manager"]).unwrap().score;
        let confirm = one("fm", &["Confirm"]).unwrap().score;
        assert!(file > confirm, "{file} > {confirm}");
        let ranked = rank("fm", &[vec!["Confirm"], vec!["File Manager"]]);
        assert_eq!(ranked[0].index, 1);
    }

    #[test]
    fn a_capital_after_a_lowercase_letter_starts_a_word() {
        assert_eq!(one("fM", &["fileManager"]).unwrap().positions, vec![vec![0, 4]]);
        assert!(score("fM", &["fileManager"]) > score("fM", &["filexmanager"]));
    }

    #[test]
    fn the_best_alignment_counts_not_the_first_one_found() {
        // The first `a` leads to a gap before `b`; the second `a` makes a run with the `b` and starts a word.
        assert_eq!(one("ab", &["a_ab"]).unwrap().positions, vec![vec![2, 3]]);
    }

    #[test]
    fn a_run_of_characters_beats_scattered_ones() {
        assert!(score("ab", &["xab"]) > score("ab", &["xa_b"]));
    }

    #[test]
    fn equal_alignments_take_the_earliest_positions() {
        assert_eq!(one("a", &["_a_a"]).unwrap().positions, vec![vec![1]]);
    }

    #[test]
    fn words_may_match_different_texts_and_mark_them_apart() {
        let hit = one("fire ed", &["Fire", "editor"]).unwrap();
        assert_eq!(hit.positions, vec![vec![0, 1, 2, 3], vec![0, 1]]);
    }

    #[test]
    fn two_words_that_mark_the_same_characters_merge_their_positions() {
        assert_eq!(one("fi fire", &["fire"]).unwrap().positions, vec![vec![0, 1, 2, 3]]);
    }

    #[test]
    fn a_word_that_matches_no_text_leaves_the_entry_out() {
        assert!(one("fire zzz", &["fire", "zzz"]).is_some());
        assert!(one("fire zzz", &["fire"]).is_none());
    }

    #[test]
    fn a_word_in_a_later_text_scores_three_quarters() {
        // "ab" as a whole text scores 16+32 for `a` at the start, 16+8 for the run, and 8 for the whole text: 64.
        assert_eq!(score("ab", &["ab"]), 64);
        assert_eq!(one("ab", &["xx", "ab"]).unwrap().score, 48);
        assert_eq!(one("ab", &["xx", "ab"]).unwrap().positions, vec![vec![], vec![0, 1]]);
    }

    #[test]
    fn the_whole_text_adds_a_bonus() {
        assert_eq!(score("fire", &["fire"]), 112);
        assert!(score("fire", &["fire"]) > score("fire", &["fire it"]));
    }

    #[test]
    fn positions_count_scalars_after_an_emoji() {
        assert_eq!(one("file", &["😀 file"]).unwrap().positions, vec![vec![2, 3, 4, 5]]);
    }

    #[test]
    fn positions_count_scalars_after_an_accent() {
        assert_eq!(one("x", &["é x"]).unwrap().positions, vec![vec![2]]);
    }

    #[test]
    fn an_empty_or_white_space_query_matches_every_entry_in_order() {
        for query in ["", "   ", " \t "] {
            let hits = rank(query, &[vec!["a"], vec!["b", "c"], vec![]]);
            assert_eq!(hits.len(), 3, "query {query:?}");
            assert!(hits.iter().enumerate().all(|(i, h)| h.index == i && h.score == 0));
            assert_eq!(hits[1].positions, vec![Vec::<usize>::new(), Vec::new()]);
            assert!(hits[2].positions.is_empty());
        }
    }

    #[test]
    fn a_query_longer_than_the_text_matches_nothing() {
        assert!(one("fires", &["fire"]).is_none());
    }

    #[test]
    fn empty_texts_no_texts_and_an_empty_list() {
        assert!(one("a", &[""]).is_none());
        assert!(rank("a", &[vec![]]).is_empty());
        assert!(rank("a", &[]).is_empty());
        assert!(rank("zz", &[]).is_empty());
    }

    #[test]
    fn equal_scores_keep_the_order_of_the_list() {
        let hits = rank("ab", &[vec!["ab"], vec!["ab"], vec!["ab"]]);
        assert_eq!(hits.iter().map(|h| h.index).collect::<Vec<_>>(), vec![0, 1, 2]);
    }

    #[test]
    fn long_texts_and_queries_neither_overflow_nor_panic() {
        let long = "x".repeat(10_000);
        // The second `a` is the last scalar that a search reads (see `MAX_TEXT`); the text is still 10,000 scalars long.
        let text = format!("a{}a{}", "x".repeat(998), "x".repeat(8_998));
        let hit = one("aa", &[text.as_str()]).unwrap();
        assert!(hit.score >= 1);
        assert_eq!(hit.positions, vec![vec![0, 999]]);
        let query = "x".repeat(100);
        assert!(one(&query, &[long.as_str()]).unwrap().score > 0);
        assert_eq!(one("x", &[long.as_str()]).unwrap().positions[0].len(), 1);
    }

    #[test]
    fn a_match_in_the_first_thousand_scalars_is_found_and_one_past_them_is_not() {
        let inside = format!("{}z", "a".repeat(999));
        let hit = rank("z", &[vec![inside.as_str()]]);
        assert_eq!(hit[0].positions, vec![vec![999]], "the scalar 999 is the last one searched");
        let outside = format!("{}z", "a".repeat(1000));
        assert!(rank("z", &[vec![outside.as_str()]]).is_empty(), "the scalar 1000 is not searched");
    }

    #[test]
    fn the_limit_counts_scalars_after_an_accent_and_positions_stay_the_original_ones() {
        let inside = format!("{}z", "\u{e9}".repeat(999));
        assert_eq!(rank("z", &[vec![inside.as_str()]])[0].positions, vec![vec![999]]);
        let outside = format!("{}z", "\u{e9}".repeat(1000));
        assert!(rank("z", &[vec![outside.as_str()]]).is_empty());
    }

    #[test]
    fn a_text_of_a_million_characters_is_searched_only_in_its_first_thousand() {
        let big = "a".repeat(1_000_000);
        let hits = rank(&"a".repeat(100), &[vec![big.as_str()]]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].positions, vec![(0..100).collect::<Vec<usize>>()]);
    }

    #[test]
    fn a_query_word_longer_than_the_limit_matches_nothing() {
        let long = "a".repeat(1001);
        assert!(rank(&long, &[vec![long.as_str()]]).is_empty());
    }
}
