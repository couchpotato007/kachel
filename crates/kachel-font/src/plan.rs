//! Which face draws each part of a text (M7-14, ADR 0079): the primary face where it has the characters, else a system
//! face. Pure: it takes the coverage of the faces, so the same text, face and catalogue always give the same plan.

use std::collections::BTreeMap;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use crate::coverage::Coverage;
use crate::{Face, System};

/// The plan of a text: runs `(end, face)` in order, where `end` is the byte after the run, and `face` is `None` for the
/// primary face or `Some(i)` for the system face `i` (in the order of the candidates). Runs of one face are merged. With
/// `outline`, the primary face draws emoji only as outlines, and an emoji goes to a colour face that has it.
pub fn plan(
    text: &str,
    len: usize,
    primary: &Coverage,
    outline: bool,
    colour: &mut dyn FnMut() -> Vec<bool>,
    candidate: &mut dyn FnMut(usize) -> Option<Arc<Coverage>>,
) -> Vec<(usize, Option<usize>)> {
    if text.is_empty() {
        return vec![(len, None)];
    }
    let clusters = clusters(text);
    let missing: Vec<bool> = clusters.iter().map(|&(start, end)| !covered(&text[start..end], primary)).collect();
    let emoji: Vec<bool> = clusters.iter().map(|&(start, end)| is_emoji(&text[start..end])).collect();
    // The candidates are read only when a cluster is missing, one at a time, and each at most once. Their colour flags
    // are asked for at the same time.
    let mut faces = Faces::new(candidate);
    let mut flags: Option<(Vec<usize>, Vec<usize>, usize)> = None;
    let mut picks: Vec<Option<usize>> = vec![None; clusters.len()];
    let mut i = 0;
    while i < clusters.len() {
        // An emoji that the primary face has as an outline looks for a colour face only, and stays where it is without one.
        let recolour = !missing[i] && emoji[i] && outline;
        if !missing[i] && !recolour {
            i += 1;
            continue;
        }
        let (colour_first, plain_first, colours) = flags.get_or_insert_with(|| {
            let colour = colour();
            let (colour_first, plain_first) = colour_orders(&colour);
            (colour_first, plain_first, colour.iter().filter(|&&colour| colour).count())
        });
        if recolour {
            picks[i] = fit(&text[clusters[i].0..clusters[i].1], &colour_first[..*colours], &mut faces);
            i += 1;
            continue;
        }
        // A run of missing characters is of one kind, emoji or not: the two look for different faces.
        let first = i;
        while i < clusters.len() && missing[i] && emoji[i] == emoji[first] {
            i += 1;
        }
        let order = if emoji[first] { &*colour_first } else { &*plain_first };
        match fit(&text[clusters[first].0..clusters[i - 1].1], order, &mut faces) {
            // One face has the whole run: the run is drawn in it.
            Some(k) => picks[first..i].iter_mut().for_each(|pick| *pick = Some(k)),
            // No face has the whole run: each cluster goes to the first face that has all of its characters, and a
            // cluster that no face has stays in the primary face.
            None => {
                for c in first..i {
                    picks[c] = fit(&text[clusters[c].0..clusters[c].1], order, &mut faces);
                }
            }
        }
    }
    let mut runs: Vec<(usize, Option<usize>)> = Vec::new();
    for (c, &(_, end)) in clusters.iter().enumerate() {
        match runs.last_mut() {
            Some(run) if run.1 == picks[c] => run.0 = end,
            _ => runs.push((end, picks[c])),
        }
    }
    if let Some(last) = runs.last_mut() {
        last.0 = len;
    }
    runs
}

/// The candidate faces of one plan, read on demand: each candidate is read at most once, when the search first reaches
/// it.
struct Faces<'a> {
    candidate: &'a mut dyn FnMut(usize) -> Option<Arc<Coverage>>,
    read: BTreeMap<usize, Option<Arc<Coverage>>>,
}

impl<'a> Faces<'a> {
    fn new(candidate: &'a mut dyn FnMut(usize) -> Option<Arc<Coverage>>) -> Faces<'a> {
        Faces { candidate, read: BTreeMap::new() }
    }

    /// The candidate `k`, or `None` past the last one.
    fn get(&mut self, k: usize) -> Option<Arc<Coverage>> {
        let candidate = &mut self.candidate;
        self.read.entry(k).or_insert_with(|| candidate(k)).clone()
    }
}

/// The orders in which the candidates are tried: for an emoji, the colour faces first, then the others; for other text
/// the colour faces last. Each order keeps the catalogue's order within its group.
fn colour_orders(colour: &[bool]) -> (Vec<usize>, Vec<usize>) {
    let all = 0..colour.len();
    let emoji_first = all.clone().filter(|&k| colour[k]).chain(all.clone().filter(|&k| !colour[k])).collect();
    let text_first = all.clone().filter(|&k| !colour[k]).chain(all.filter(|&k| colour[k])).collect();
    (emoji_first, text_first)
}

/// The first candidate of `order` that has every character of `run`: its index. Reads only the candidates it passes.
fn fit(run: &str, order: &[usize], faces: &mut Faces) -> Option<usize> {
    order.iter().copied().find(|&k| faces.get(k).is_some_and(|face| covered(run, &face)))
}

/// Whether a cluster is an emoji: it has a presentation selector (U+FE0F) or a combining enclosing keycap (U+20E3), or
/// its first character is presented as an emoji by default and no selector (U+FE0E) asks for its text form. The ranges are the Emoji_Presentation characters of Unicode
/// 15.1 in their blocks; the sequences of other emoji count through their selector.
fn is_emoji(cluster: &str) -> bool {
    const PRESENTATION: &[(u32, u32)] = &[
        (0x231A, 0x231B),
        (0x23E9, 0x23EC),
        (0x23F0, 0x23F0),
        (0x23F3, 0x23F3),
        (0x25FD, 0x25FE),
        (0x2614, 0x2615),
        (0x2648, 0x2653),
        (0x267F, 0x267F),
        (0x2693, 0x2693),
        (0x26A1, 0x26A1),
        (0x26AA, 0x26AB),
        (0x26BD, 0x26BE),
        (0x26C4, 0x26C5),
        (0x26CE, 0x26CE),
        (0x26D4, 0x26D4),
        (0x26EA, 0x26EA),
        (0x26F2, 0x26F3),
        (0x26F5, 0x26F5),
        (0x26FA, 0x26FA),
        (0x26FD, 0x26FD),
        (0x2705, 0x2705),
        (0x270A, 0x270B),
        (0x2728, 0x2728),
        (0x274C, 0x274C),
        (0x274E, 0x274E),
        (0x2753, 0x2755),
        (0x2757, 0x2757),
        (0x2795, 0x2797),
        (0x27B0, 0x27B0),
        (0x27BF, 0x27BF),
        (0x2B1B, 0x2B1C),
        (0x2B50, 0x2B50),
        (0x2B55, 0x2B55),
        (0x1F004, 0x1F004),
        (0x1F0CF, 0x1F0CF),
        (0x1F18E, 0x1F18E),
        (0x1F191, 0x1F19A),
        (0x1F1E6, 0x1F1FF),
        (0x1F201, 0x1F201),
        (0x1F21A, 0x1F21A),
        (0x1F22F, 0x1F22F),
        (0x1F232, 0x1F236),
        (0x1F238, 0x1F23A),
        (0x1F250, 0x1F251),
        (0x1F300, 0x1F320),
        (0x1F32D, 0x1F335),
        (0x1F337, 0x1F37C),
        (0x1F37E, 0x1F393),
        (0x1F3A0, 0x1F3CA),
        (0x1F3CF, 0x1F3D3),
        (0x1F3E0, 0x1F3F0),
        (0x1F3F4, 0x1F3F4),
        (0x1F3F8, 0x1F43E),
        (0x1F440, 0x1F440),
        (0x1F442, 0x1F4FC),
        (0x1F4FF, 0x1F53D),
        (0x1F54B, 0x1F54E),
        (0x1F550, 0x1F567),
        (0x1F57A, 0x1F57A),
        (0x1F595, 0x1F596),
        (0x1F5A4, 0x1F5A4),
        (0x1F5FB, 0x1F64F),
        (0x1F680, 0x1F6C5),
        (0x1F6CC, 0x1F6CC),
        (0x1F6D0, 0x1F6D2),
        (0x1F6D5, 0x1F6D7),
        (0x1F6DC, 0x1F6DF),
        (0x1F6EB, 0x1F6EC),
        (0x1F6F4, 0x1F6FC),
        (0x1F7E0, 0x1F7EB),
        (0x1F7F0, 0x1F7F0),
        (0x1F90C, 0x1F93A),
        (0x1F93C, 0x1F945),
        (0x1F947, 0x1F9FF),
        (0x1FA70, 0x1FA7C),
        (0x1FA80, 0x1FA88),
        (0x1FA90, 0x1FABD),
        (0x1FABF, 0x1FAC5),
        (0x1FACE, 0x1FADB),
        (0x1FAE0, 0x1FAE8),
        (0x1FAF0, 0x1FAF8),
    ];
    if cluster.contains('\u{FE0E}') {
        return false;
    }
    if cluster.contains('\u{FE0F}') || cluster.contains('\u{20E3}') {
        return true;
    }
    cluster.chars().next().is_some_and(|c| PRESENTATION.iter().any(|&(low, high)| (low..=high).contains(&u32::from(c))))
}

/// The plan of `text` drawn in a primary face with the coverage `primary`, and the system faces of `system` for what it
/// lacks: each run is `(end, face)` where `face` is `None` for the primary face, or the system face. The system faces
/// are the upright ones, in the order of the catalogue (`System::fallbacks`). A face is read only when a character is
/// missing, or an emoji is to be drawn in colour (`outline`, see `plan`). Once a run is found in a family, the face of that family nearest to `weight` takes the run when it has the
/// run's characters too: a bold text takes the bold face of the family, whatever file sorts first.
pub fn text_plan<'a>(
    text: &str,
    primary: &Coverage,
    outline: bool,
    system: &'a System,
    weight: u16,
) -> Vec<(usize, Option<&'a Face>)> {
    // The catalogue is read by the first candidate only, so a text that the primary face covers reads no system font.
    let mut candidate = |k: usize| {
        let index = *system.fallbacks().get(k)?;
        Some(system.coverage(index).unwrap_or_default())
    };
    let mut colour = || system.fallbacks().iter().map(|&index| system.catalogue().faces()[index].color).collect();
    let faces = plan(text, text.len(), primary, outline, &mut colour, &mut candidate);
    let mut start = 0;
    let mut out = Vec::with_capacity(faces.len());
    for (end, pick) in faces {
        let run = &text[start..end];
        start = end;
        let face = pick.map(|k| {
            let catalogue = system.catalogue().faces();
            let chosen = &catalogue[system.fallbacks()[k]];
            let nearest = system.catalogue().nearest(&chosen.family, weight).filter(|face| !face.italic);
            match nearest {
                Some(near) if !std::ptr::eq(near, chosen) => {
                    let index = catalogue.iter().position(|face| std::ptr::eq(face, near));
                    match index.and_then(|index| system.coverage(index)) {
                        Some(coverage) if covered(run, &coverage) => near,
                        _ => chosen,
                    }
                }
                _ => chosen,
            }
        });
        out.push((end, face));
    }
    out
}

/// Whether `face` has a glyph for every character of `text` that needs one: a control character or a default-ignorable
/// one (`ignorable`) is drawn by no glyph of its own, so it is covered by every face.
fn covered(text: &str, face: &Coverage) -> bool {
    text.chars().all(|c| ignorable(c) || face.contains(c))
}

/// Characters that need no glyph of their own: the control characters, and the default-ignorable code points (the
/// zero-width and bidi marks, the variation selectors, the soft hyphen, the word joiner, the tags), as the ranges of
/// Unicode 15.1 `DerivedCoreProperties.txt`. A window title is full of them, and none of them is a missing character.
fn ignorable(c: char) -> bool {
    const RANGES: &[(u32, u32)] = &[
        (0x00AD, 0x00AD),
        (0x034F, 0x034F),
        (0x061C, 0x061C),
        (0x115F, 0x1160),
        (0x17B4, 0x17B5),
        (0x180B, 0x180F),
        (0x200B, 0x200F),
        (0x202A, 0x202E),
        (0x2060, 0x206F),
        (0x3164, 0x3164),
        (0xFE00, 0xFE0F),
        (0xFEFF, 0xFEFF),
        (0xFFA0, 0xFFA0),
        (0xFFF0, 0xFFF8),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0000, 0xE0FFF),
    ];
    let point = u32::from(c);
    c.is_control() || RANGES.iter().any(|&(low, high)| (low..=high).contains(&point))
}

/// The clusters of `text` as byte ranges: its extended grapheme clusters (Unicode 15.1 segmentation), so a flag, an
/// emoji sequence with zero-width joiners, a Thai or Devanagari mark with its base, and a base with its combining marks
/// are each one cluster, and one face draws it.
fn clusters(text: &str) -> Vec<(usize, usize)> {
    text.grapheme_indices(true).map(|(at, grapheme)| (at, at + grapheme.len())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plan of `text` with the primary covering `primary` and candidates covering the given strings, in order.
    fn plan_with(text: &str, primary: &str, candidates: &[&str]) -> Vec<(usize, Option<usize>)> {
        let covers: Vec<Arc<Coverage>> = candidates.iter().map(|c| Arc::new(Coverage::from_chars(c))).collect();
        let mut get = |i: usize| covers.get(i).cloned();
        let mut colour = || vec![false; candidates.len()];
        plan(text, text.len(), &Coverage::from_chars(primary), false, &mut colour, &mut get)
    }

    #[test]
    fn a_text_the_primary_face_covers_is_one_run_of_it() {
        assert_eq!(plan_with("abc", "abc", &["日"]), vec![(3, None)]);
    }

    #[test]
    fn a_run_of_missing_characters_goes_to_the_first_face_that_has_them_all() {
        // "日本" is missing from the primary face; candidate 0 has only "日", candidate 1 has both.
        assert_eq!(plan_with("ab日本", "ab", &["日", "日本"]), vec![(2, None), (8, Some(1))]);
    }

    #[test]
    fn a_run_that_no_face_has_entirely_takes_each_cluster_from_the_first_face_with_it() {
        // "日" only in candidate 1, "本" only in candidate 0: no face has both.
        assert_eq!(plan_with("日本", "", &["本", "日"]), vec![(3, Some(1)), (6, Some(0))]);
    }

    #[test]
    fn a_character_no_face_has_stays_in_the_primary_face() {
        assert_eq!(
            plan_with("a\u{10FFFD}b", "ab", &["日"]),
            vec![(6, None)],
            "the missing character stays in the primary"
        );
    }

    #[test]
    fn no_candidate_means_the_primary_face_for_the_whole_text() {
        assert_eq!(plan_with("日本", "", &[]), vec![(6, None)]);
    }

    #[test]
    fn candidates_are_read_one_by_one_and_the_search_stops_at_the_first_that_fits() {
        let covers: Vec<Arc<Coverage>> =
            ["日", "日本", "x"].iter().map(|c| Arc::new(Coverage::from_chars(c))).collect();
        let read = std::cell::RefCell::new(Vec::new());
        let mut get = |i: usize| {
            read.borrow_mut().push(i);
            covers.get(i).cloned()
        };
        let runs = plan("ab日本", 8, &Coverage::from_chars("ab"), false, &mut || vec![false; 3], &mut get);
        assert_eq!(runs, vec![(2, None), (8, Some(1))]);
        assert_eq!(*read.borrow(), vec![0, 1], "candidate 2 is not read: candidate 1 has the whole run");
    }

    #[test]
    fn a_character_no_font_has_reads_every_candidate_once() {
        let covers: Vec<Arc<Coverage>> = ["a", "b"].iter().map(|c| Arc::new(Coverage::from_chars(c))).collect();
        let read = std::cell::RefCell::new(Vec::new());
        let mut get = |i: usize| {
            read.borrow_mut().push(i);
            covers.get(i).cloned()
        };
        let runs = plan("\u{10FFFD}", 4, &Coverage::from_chars(""), false, &mut || vec![false; 2], &mut get);
        assert_eq!(runs, vec![(4, None)]);
        assert_eq!(
            *read.borrow(),
            vec![0, 1],
            "each candidate once; the count comes from the colour flags, not a read past the end"
        );
    }

    #[test]
    fn a_character_that_needs_no_glyph_is_never_missing() {
        // U+200E (left-to-right mark) is a default-ignorable character: the primary "ab" covers the text, and no
        // candidate is read.
        let read = std::cell::RefCell::new(0);
        let mut get = |k: usize| {
            *read.borrow_mut() += 1;
            (k == 0).then(|| Arc::new(Coverage::from_chars("日")))
        };
        let runs = plan("a\u{200E}b", 5, &Coverage::from_chars("ab"), false, &mut || vec![false], &mut get);
        assert_eq!(runs, vec![(5, None)]);
        assert_eq!(*read.borrow(), 0, "the system is not read for a text the primary covers");
    }

    #[test]
    fn a_variation_selector_is_not_needed_from_the_face_that_draws_its_base() {
        // The face has the heart (U+2764) but not the variation selector (U+FE0F): the face draws the whole cluster.
        let text = "\u{2764}\u{FE0F}";
        assert_eq!(plan_with(text, "", &["\u{2764}"]), vec![(text.len(), Some(0))]);
    }

    #[test]
    fn a_combining_mark_is_not_cut_from_its_base() {
        // The primary has "x" but not "e" or the accent; the candidate has "e" and the accent, so "e" + accent goes to
        // it.
        assert_eq!(plan_with("xe\u{301}", "x", &["e\u{301}"]), vec![(1, None), (4, Some(0))]);
    }

    #[test]
    fn an_emoji_sequence_is_not_cut_apart() {
        // Man ZWJ woman: the candidate has the man only. No face has the whole sequence, so it stays in the primary.
        let text = "\u{1F468}\u{200D}\u{1F469}";
        assert_eq!(plan_with(text, "", &["\u{1F468}"]), vec![(text.len(), None)]);
        assert_eq!(plan_with(text, "", &["\u{1F468}\u{1F469}\u{200D}"]), vec![(text.len(), Some(0))]);
    }

    #[test]
    fn a_flag_is_one_cluster_of_two_regional_indicators() {
        // No face has the regional indicators one at a time: the flag is missing as a whole, so it stays in the
        // primary.
        let text = "\u{1F1E9}\u{1F1EA}";
        assert_eq!(plan_with(text, "", &["\u{1F1E9}", "\u{1F1EA}"]), vec![(text.len(), None)]);
        assert_eq!(plan_with(text, "", &["\u{1F1E9}\u{1F1EA}"]), vec![(text.len(), Some(0))]);
    }

    #[test]
    fn a_thai_or_devanagari_mark_stays_with_its_base() {
        // The base is in the primary face, the mark is in the candidate: the cluster of base and mark is missing and no
        // face has all of it, so it is not cut apart. Thai SARA AM (U+0E33) and Devanagari vowel sign I (U+093F).
        assert_eq!(plan_with("\u{0E01}\u{0E33}", "\u{0E01}", &["\u{0E33}"]), vec![(6, None)]);
        assert_eq!(plan_with("\u{0915}\u{093F}", "\u{0915}", &["\u{093F}"]), vec![(6, None)]);
    }

    #[test]
    fn an_emoji_is_drawn_by_a_colour_face_before_a_monochrome_one_and_other_text_the_other_way() {
        // Candidate 0 is a monochrome face and sorts first by name; candidate 1 is the colour face. Both have the emoji
        // and the letter "a".
        let covers: Vec<Arc<Coverage>> =
            ["\u{1F600}a", "\u{1F600}a"].iter().map(|c| Arc::new(Coverage::from_chars(c))).collect();
        let colour = vec![false, true];
        let mut get = |i: usize| covers.get(i).cloned();
        let runs = plan("\u{1F600}", 4, &Coverage::from_chars(""), false, &mut || colour.clone(), &mut get);
        assert_eq!(runs, vec![(4, Some(1))], "the emoji is drawn by the colour face");
        let runs = plan("a", 1, &Coverage::from_chars(""), false, &mut || colour.clone(), &mut get);
        assert_eq!(runs, vec![(1, Some(0))], "other text is drawn by the monochrome face, the colour face comes last");
    }

    #[test]
    fn a_skin_tone_is_part_of_its_emoji() {
        let text = "\u{1F44D}\u{1F3FD}";
        assert_eq!(plan_with(text, "", &["\u{1F44D}\u{1F3FD}"]), vec![(text.len(), Some(0))]);
    }

    /// Missing characters of text and emoji side by side are two runs: no face is read to find one that has both.
    #[test]
    fn an_emoji_beside_other_missing_text_is_a_run_of_its_own() {
        let mut read = Vec::new();
        let faces = ["日", "語", "😀"];
        let runs = plan(
            "日😀",
            "日😀".len(),
            &Coverage::from_chars("ab"),
            false,
            &mut || vec![false, false, true],
            &mut |k| {
                read.push(k);
                faces.get(k).map(|chars| Arc::new(Coverage::from_chars(chars)))
            },
        );
        assert_eq!(runs, [(3, Some(0)), (7, Some(2))]);
        assert_eq!(read, [0, 2], "the second face is not read");
    }

    /// A text presentation selector (U+FE0E) asks for the plain form of an emoji.
    #[test]
    fn a_text_presentation_selector_makes_an_emoji_plain() {
        assert!(is_emoji("⌚"));
        assert!(!is_emoji("⌚\u{FE0E}"));
    }

    /// A primary face with outline emoji only (`outline`): the emoji go to a colour face, never to another plain one, and
    /// stay where they are without one. A face that the text names keeps its emoji.
    #[test]
    fn an_outline_emoji_goes_to_a_colour_face_that_has_it() {
        let run = |outline: bool, faces: &[&str], colour: &[bool]| {
            let mut get = |k: usize| faces.get(k).map(|chars| Arc::new(Coverage::from_chars(chars)));
            plan("a😀", 5, &Coverage::from_chars("a😀"), outline, &mut || colour.to_vec(), &mut get)
        };
        assert_eq!(run(true, &["😀", "😀"], &[false, true]), [(1, None), (5, Some(1))]);
        assert_eq!(run(true, &["😀", "🚀"], &[false, true]), [(5, None)], "no colour face has it");
        assert_eq!(run(false, &["😀", "😀"], &[false, true]), [(5, None)]);
    }
}
