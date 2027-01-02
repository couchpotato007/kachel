//! The feature guides of `kachel doc` (ADR 0061, amendment): Markdown documents in `docs/guides/`, and the language reference
//! `docs/LANGUAGE.md` as the first of them, all embedded in the binary.
//! Each starts with a `# Title` line and a blank line; its first paragraph is the summary. Their code blocks are checked
//! by the LANGUAGE.md block harness (`tests/language_md.rs`).

/// The guides in the order `kachel doc guides` lists them: the name of each and its Markdown text. `language` is
/// `docs/LANGUAGE.md`, which starts with an HTML comment for the block harness (`kachel doc` does not print it).
pub const GUIDES: &[(&str, &str)] = &[
    ("language", include_str!("../../../docs/LANGUAGE.md")),
    ("styles", include_str!("../../../docs/guides/styles.md")),
    ("theming", include_str!("../../../docs/guides/theming.md")),
    ("widgets", include_str!("../../../docs/guides/widgets.md")),
    ("monitors", include_str!("../../../docs/guides/monitors.md")),
    ("power", include_str!("../../../docs/guides/power.md")),
    ("region", include_str!("../../../docs/guides/region.md")),
    ("motion", include_str!("../../../docs/guides/motion.md")),
    ("surfaces", include_str!("../../../docs/guides/surfaces.md")),
    ("services", include_str!("../../../docs/guides/services.md")),
    ("dbus", include_str!("../../../docs/guides/dbus.md")),
    ("icons", include_str!("../../../docs/guides/icons.md")),
    ("notifications", include_str!("../../../docs/guides/notifications.md")),
    ("tray", include_str!("../../../docs/guides/tray.md")),
    ("media", include_str!("../../../docs/guides/media.md")),
    ("inspector", include_str!("../../../docs/guides/inspector.md")),
    ("calls", include_str!("../../../docs/guides/calls.md")),
    ("tools", include_str!("../../../docs/guides/tools.md")),
    ("vectors", include_str!("../../../docs/guides/vectors.md")),
    ("editor", include_str!("../../../docs/guides/editor.md")),
    ("fuzzy", include_str!("../../../docs/guides/fuzzy.md")),
    ("apps", include_str!("../../../docs/guides/apps.md")),
    ("audio", include_str!("../../../docs/guides/audio.md")),
    ("bluetooth", include_str!("../../../docs/guides/bluetooth.md")),
    ("polkit", include_str!("../../../docs/guides/polkit.md")),
    ("brightness", include_str!("../../../docs/guides/brightness.md")),
    ("keyboard", include_str!("../../../docs/guides/keyboard.md")),
    ("idle", include_str!("../../../docs/guides/idle.md")),
    ("system", include_str!("../../../docs/guides/system.md")),
    ("nightlight", include_str!("../../../docs/guides/nightlight.md")),
    ("clipboard", include_str!("../../../docs/guides/clipboard.md")),
    ("lock", include_str!("../../../docs/guides/lock.md")),
    ("control", include_str!("../../../docs/guides/control.md")),
    ("settings", include_str!("../../../docs/guides/settings.md")),
    ("network", include_str!("../../../docs/guides/network.md")),
    ("http", include_str!("../../../docs/guides/http.md")),
];
