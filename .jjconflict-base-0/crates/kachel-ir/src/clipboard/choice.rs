//! Which offer of the clipboard is read (ADR 0115, #292 part B): the types of an offer decide, before any content is read.
//! A password manager's offer is secret and never read. A text is preferred to a picture, and the first type of a list
//! that the offer has wins. Pure: no Wayland here, so the rules are tested on their own.

/// The type a password manager offers with a secret.
pub const SECRET: &str = "x-kde-passwordManagerHint";

/// The text types, in the order they are preferred.
pub const TEXT_TYPES: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];

/// The picture types, in the order they are preferred.
pub const PICTURE_TYPES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];

/// The prefix of the marker type that the shell's own copies carry, followed by the process id, a dash and a number.
pub const MARKER_PREFIX: &str = "application/x-kachel-clipboard-";

/// What an offer is taken for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// A password manager's offer: destroyed, nothing is read.
    Secret,
    /// A copy of this process: destroyed, nothing is read.
    Own,
    /// A text, read in this type.
    Text(&'static str),
    /// A picture, read in this type.
    Picture(&'static str),
    /// Nothing that is recorded.
    Nothing,
}

/// Chooses what to read from the types an offer has. `pid` is this process's id, whose marker types are its own.
pub fn choose(types: &[&str], pid: u32) -> Choice {
    let own = format!("{MARKER_PREFIX}{pid}-");
    if types.contains(&SECRET) {
        return Choice::Secret;
    }
    if types.iter().any(|offered| offered.starts_with(&own)) {
        return Choice::Own;
    }
    if let Some(text) = TEXT_TYPES.iter().find(|text| types.contains(text)) {
        return Choice::Text(text);
    }
    match PICTURE_TYPES.iter().find(|picture| types.contains(picture)) {
        Some(picture) => Choice::Picture(picture),
        None => Choice::Nothing,
    }
}

/// Decodes a text read from the clipboard. Not valid UTF-8 gives None: such a copy is not recorded.
pub fn decode_text(bytes: &[u8]) -> Option<String> {
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_offer_is_never_read_whatever_else_it_has() {
        assert_eq!(choose(&["text/plain", SECRET], 7), Choice::Secret);
        assert_eq!(choose(&[SECRET], 7), Choice::Secret);
    }

    #[test]
    fn the_shells_own_marker_is_not_read_but_another_processes_is_just_an_offer() {
        assert_eq!(choose(&["application/x-kachel-clipboard-7-1", "text/plain"], 7), Choice::Own);
        assert_eq!(choose(&["application/x-kachel-clipboard-7-12", "image/png"], 7), Choice::Own);
        assert_eq!(choose(&["application/x-kachel-clipboard-99-1", "text/plain"], 7), Choice::Text("text/plain"));
        assert_eq!(choose(&["application/x-kachel-clipboard-99-1"], 7), Choice::Nothing);
    }

    #[test]
    fn a_text_is_read_in_the_first_text_type_the_offer_has() {
        assert_eq!(
            choose(&["TEXT", "UTF8_STRING", "text/plain;charset=utf-8"], 7),
            Choice::Text("text/plain;charset=utf-8")
        );
        assert_eq!(choose(&["STRING", "TEXT"], 7), Choice::Text("TEXT"));
        assert_eq!(choose(&["UTF8_STRING", "text/plain"], 7), Choice::Text("UTF8_STRING"));
    }

    #[test]
    fn a_text_wins_over_a_picture_in_the_same_offer() {
        assert_eq!(choose(&["image/png", "text/plain"], 7), Choice::Text("text/plain"));
    }

    #[test]
    fn a_picture_is_read_in_png_then_jpeg_then_webp() {
        assert_eq!(choose(&["image/webp", "image/png"], 7), Choice::Picture("image/png"));
        assert_eq!(choose(&["image/webp", "image/jpeg"], 7), Choice::Picture("image/jpeg"));
        assert_eq!(choose(&["image/webp"], 7), Choice::Picture("image/webp"));
    }

    #[test]
    fn an_offer_of_other_types_or_none_is_nothing() {
        assert_eq!(choose(&["text/html", "image/gif"], 7), Choice::Nothing);
        assert_eq!(choose(&[], 7), Choice::Nothing);
    }

    #[test]
    fn a_text_is_decoded_only_when_it_is_valid_utf8() {
        assert_eq!(decode_text("grüß".as_bytes()), Some("grüß".to_string()));
        assert_eq!(decode_text(&[0x66, 0xff, 0x6f]), None);
        assert_eq!(decode_text(b""), Some(String::new()), "an empty text is decoded; history drops it");
    }
}
