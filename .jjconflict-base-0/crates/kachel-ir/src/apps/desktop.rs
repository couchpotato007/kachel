//! One desktop entry (`.desktop` file): its parsing, its visibility and its `Exec` (ADR 0112). Pure: no file system.
//! The rules are those of the Desktop Entry Specification, as far as the launcher needs them.

use std::collections::BTreeMap;

/// A file over this size is skipped.
pub const MAX_FILE: usize = 1 << 20;

/// The languages of a reading: the keys that are tried for a localized key, in order (`de_DE@euro`, `de_DE`, `de@euro`,
/// `de`). Empty for `C`, `POSIX` and no locale.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Locale {
    pub keys: Vec<String>,
}

impl Locale {
    /// The locale of the variables: `LC_ALL`, else `LC_MESSAGES`, else `LANG`, the first that is not empty.
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Locale {
        let value = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|name| var(name).filter(|v| !v.is_empty()))
            .unwrap_or_default();
        Locale { keys: keys_of(&value) }
    }
}

/// The keys of one locale string `lang_COUNTRY.ENCODING@MODIFIER`, most specific first. The encoding is ignored.
pub fn keys_of(locale: &str) -> Vec<String> {
    if locale.is_empty() || locale == "C" || locale == "POSIX" {
        return Vec::new();
    }
    let (head, modifier) = match locale.split_once('@') {
        Some((head, modifier)) => (head, Some(modifier)),
        None => (locale, None),
    };
    let head = head.split_once('.').map_or(head, |(h, _)| h);
    let (lang, country) = match head.split_once('_') {
        Some((lang, country)) => (lang, Some(country)),
        None => (head, None),
    };
    if lang.is_empty() {
        return Vec::new();
    }
    let mut keys = Vec::new();
    if let (Some(country), Some(modifier)) = (country, modifier) {
        keys.push(format!("{lang}_{country}@{modifier}"));
    }
    if let Some(country) = country {
        keys.push(format!("{lang}_{country}"));
    }
    if let Some(modifier) = modifier {
        keys.push(format!("{lang}@{modifier}"));
    }
    keys.push(lang.to_string());
    keys
}

/// Unescapes a string value: `\s` space, `\n`, `\t`, `\r`, `\\`. Another backslash is kept.
pub fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.clone().next() {
            Some(e @ ('s' | 'n' | 't' | 'r' | '\\')) => {
                chars.next();
                out.push(match e {
                    's' => ' ',
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    _ => '\\',
                });
            }
            _ => out.push('\\'),
        }
    }
    out
}

/// Splits a list value at `;`, where `\;` is a semicolon; each item is unescaped, and empty items are left out.
pub fn split_list(raw: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&';') => {
                chars.next();
                current.push_str("\\;");
            }
            '\\' => {
                current.push('\\');
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ';' => items.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    items.push(current);
    items.iter().map(|item| unescape(&item.replace("\\;", ";"))).filter(|item| !item.is_empty()).collect()
}

/// An action of a program (`[Desktop Action ID]`) that is listed: it has a name, and an `Exec` or is D-Bus activatable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopAction {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub exec: Option<String>,
}

/// A parsed desktop entry, with its localized texts. `exec` and `try_exec` are unescaped, not yet split into words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Desktop {
    pub id: String,
    pub file: String,
    pub application: bool,
    pub name: String,
    pub generic_name: String,
    pub comment: String,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    pub icon: String,
    pub terminal: bool,
    pub wm_class: String,
    pub exec: Option<String>,
    pub dbus: bool,
    pub try_exec: Option<String>,
    pub path: String,
    pub hidden: bool,
    pub no_display: bool,
    pub only_show_in: Option<Vec<String>>,
    pub not_show_in: Vec<String>,
    pub actions: Vec<DesktopAction>,
}

type Map = BTreeMap<String, String>;

/// The groups of the file, each with its keys; the first of a repeated group or key counts, and comments are left out.
fn groups_of(text: &str) -> Vec<(String, Map)> {
    let mut groups: Vec<(String, Map)> = Vec::new();
    let mut current: Option<usize> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            if groups.iter().any(|(n, _)| n == name) {
                current = None;
            } else {
                groups.push((name.to_string(), Map::new()));
                current = Some(groups.len() - 1);
            }
            continue;
        }
        if let (Some(index), Some((key, value))) = (current, line.split_once('=')) {
            groups[index].1.entry(key.trim_end().to_string()).or_insert_with(|| value.trim().to_string());
        }
    }
    groups
}

/// The text of a localized key: the first localized value that is not empty, else the value without a locale.
fn text_of(map: &Map, base: &str, locale: &Locale) -> String {
    for key in &locale.keys {
        if let Some(value) = map.get(&format!("{base}[{key}]")).filter(|v| !v.is_empty()) {
            return unescape(value);
        }
    }
    map.get(base).map(|v| unescape(v)).unwrap_or_default()
}

/// The list of a localized key, as `text_of` chooses it.
fn list_of(map: &Map, base: &str, locale: &Locale) -> Vec<String> {
    for key in &locale.keys {
        if let Some(value) = map.get(&format!("{base}[{key}]")).filter(|v| !v.is_empty()) {
            return split_list(value);
        }
    }
    map.get(base).map(|v| split_list(v)).unwrap_or_default()
}

fn flag(map: &Map, key: &str) -> bool {
    map.get(key).is_some_and(|v| v == "true")
}

fn value(map: &Map, key: &str) -> Option<String> {
    map.get(key).filter(|v| !v.is_empty()).map(|v| unescape(v))
}

/// Parses one desktop file: its bytes, the id it has (the path below `applications` with `/` as `-`) and its path.
/// `None` when the file is over 1 MiB, is not UTF-8, or has no `[Desktop Entry]` group: such a file is skipped and
/// does not hide a file of the same id. Any other file gives a `Desktop`, listed or not (see `visible`).
pub fn parse(bytes: &[u8], id: &str, file: &str, locale: &Locale) -> Option<Desktop> {
    if bytes.len() > MAX_FILE {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let groups = groups_of(text);
    let main = &groups.iter().find(|(n, _)| n == "Desktop Entry")?.1;
    let name = text_of(main, "Name", locale);
    let icon = text_of(main, "Icon", locale);
    let mut actions = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for action_id in main.get("Actions").map(|v| split_list(v)).unwrap_or_default() {
        if seen.contains(&action_id) {
            continue;
        }
        seen.push(action_id.clone());
        let Some((_, group)) = groups.iter().find(|(n, _)| *n == format!("Desktop Action {action_id}")) else {
            continue;
        };
        let action_name = text_of(group, "Name", locale);
        let exec = value(group, "Exec");
        if action_name.is_empty() || (exec.is_none() && !flag(main, "DBusActivatable")) {
            continue;
        }
        let action_icon = text_of(group, "Icon", locale);
        actions.push(DesktopAction {
            id: action_id,
            name: action_name,
            icon: if action_icon.is_empty() { icon.clone() } else { action_icon },
            exec,
        });
    }
    Some(Desktop {
        id: id.to_string(),
        file: file.to_string(),
        application: main.get("Type").is_some_and(|v| v == "Application"),
        name,
        generic_name: text_of(main, "GenericName", locale),
        comment: text_of(main, "Comment", locale),
        keywords: list_of(main, "Keywords", locale),
        categories: main.get("Categories").map(|v| split_list(v)).unwrap_or_default(),
        icon,
        terminal: flag(main, "Terminal"),
        wm_class: value(main, "StartupWMClass").unwrap_or_default(),
        exec: value(main, "Exec"),
        dbus: flag(main, "DBusActivatable"),
        try_exec: value(main, "TryExec"),
        path: value(main, "Path").unwrap_or_default(),
        hidden: flag(main, "Hidden"),
        no_display: flag(main, "NoDisplay"),
        only_show_in: main.get("OnlyShowIn").map(|v| split_list(v)),
        not_show_in: main.get("NotShowIn").map(|v| split_list(v)).unwrap_or_default(),
        actions,
    })
}

/// Whether the program is listed: an application with a name, an `Exec` or D-Bus activation, not hidden, not
/// `NoDisplay`, shown in the desktops `desktops` (`XDG_CURRENT_DESKTOP`), and whose `TryExec` is found by `try_ok`.
pub fn visible(desktop: &Desktop, desktops: &[String], try_ok: &mut dyn FnMut(&str) -> bool) -> bool {
    if !desktop.application || desktop.hidden || desktop.no_display || desktop.name.is_empty() {
        return false;
    }
    if desktop.exec.is_none() && !desktop.dbus {
        return false;
    }
    if !shown_in(desktop, desktops) {
        return false;
    }
    match &desktop.try_exec {
        Some(program) => try_ok(program),
        None => true,
    }
}

/// The desktop rules: the first desktop of `desktops` that is in `OnlyShowIn` shows the program, one in `NotShowIn`
/// hides it; with no such desktop the program is hidden exactly if it has `OnlyShowIn`.
fn shown_in(desktop: &Desktop, desktops: &[String]) -> bool {
    for name in desktops {
        if desktop.only_show_in.as_ref().is_some_and(|only| only.contains(name)) {
            return true;
        }
        if desktop.not_show_in.contains(name) {
            return false;
        }
    }
    desktop.only_show_in.is_none()
}

/// The argv of an `Exec` value (already unescaped), as the Specification reads it: words split at white space, quotes
/// (`"` with `\` before `"`, `` ` ``, `$`, `\`; `'` literal), `\x` outside quotes, then the field codes. `%c` is `name`,
/// `%k` is `file`, `%i` as a word of its own is `--icon` and `icon` (nothing without an icon); `%f %F %u %U %d %D %n %N
/// %v %m` are removed; `%%` is `%`. Any other code, a `%` at the end, or `%i` inside a word is an error. A word made of
/// removed codes only is dropped; `""` is an empty argument. No words is an error.
pub fn exec_argv(exec: &str, name: &str, file: &str, icon: &str) -> Result<Vec<String>, String> {
    let words = tokenize(exec)?;
    let mut argv = Vec::new();
    for word in words {
        if word == "%i" {
            if !icon.is_empty() {
                argv.push("--icon".to_string());
                argv.push(icon.to_string());
            }
            continue;
        }
        let chars: Vec<char> = word.chars().collect();
        let mut out = String::new();
        let mut removed = 0;
        let mut kept = false;
        let mut i = 0;
        while i < chars.len() {
            if chars[i] != '%' {
                out.push(chars[i]);
                kept = true;
                i += 1;
                continue;
            }
            let Some(&code) = chars.get(i + 1) else {
                return Err(format!("a % at the end of the Exec value of {name}"));
            };
            match code {
                '%' => {
                    out.push('%');
                    kept = true;
                }
                'c' => {
                    out.push_str(name);
                    kept = true;
                }
                'k' => {
                    out.push_str(file);
                    kept = true;
                }
                'f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' => removed += 1,
                'i' => return Err(format!("%i must be a word of its own in the Exec value of {name}")),
                other => return Err(format!("the field code %{other} is unknown in the Exec value of {name}")),
            }
            i += 2;
        }
        if removed > 0 && !kept {
            continue;
        }
        argv.push(out);
    }
    if argv.is_empty() {
        return Err(format!("the Exec value of {name} has no program"));
    }
    Ok(argv)
}

/// Splits an `Exec` value into its words, with the quotes and the escapes of the Specification.
fn tokenize(exec: &str) -> Result<Vec<String>, String> {
    let chars: Vec<char> = exec.chars().collect();
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
                i += 1;
            }
            '"' => {
                in_word = true;
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err("a quote that is not closed in the Exec value".to_string()),
                        Some('"') => break,
                        Some('\\') if matches!(chars.get(i + 1), Some('"' | '`' | '$' | '\\')) => {
                            current.push(chars[i + 1]);
                            i += 2;
                        }
                        Some(&d) => {
                            current.push(d);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            '\'' => {
                in_word = true;
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err("a quote that is not closed in the Exec value".to_string()),
                        Some('\'') => break,
                        Some(&d) => {
                            current.push(d);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            '\\' if i + 1 < chars.len() => {
                in_word = true;
                current.push(chars[i + 1]);
                i += 2;
            }
            _ => {
                in_word = true;
                current.push(c);
                i += 1;
            }
        }
    }
    if in_word {
        words.push(current);
    }
    Ok(words)
}

/// What a start does: an argv for `niri.spawn`, or a D-Bus call with the action (`""` for the program itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Argv(Vec<String>),
    DBus { action: String },
}

/// The plan for starting the program, or its action `action` (`""` for the program). A terminal program needs
/// `terminal` (the argv put before its own); a `Path` that is an existing directory (`is_dir`) is entered with `env -C`.
pub fn plan(
    desktop: &Desktop,
    action: &str,
    terminal: &[String],
    is_dir: &dyn Fn(&str) -> bool,
) -> Result<Plan, String> {
    let (exec, icon) = if action.is_empty() {
        match &desktop.exec {
            Some(exec) => (Some(exec.clone()), desktop.icon.clone()),
            None if desktop.dbus => return Ok(Plan::DBus { action: String::new() }),
            None => return Err(format!("{} has no Exec and is not D-Bus activatable", desktop.name)),
        }
    } else {
        let Some(found) = desktop.actions.iter().find(|a| a.id == action) else {
            return Err(format!("{} has no action {action}", desktop.name));
        };
        match &found.exec {
            Some(exec) => (Some(exec.clone()), found.icon.clone()),
            None if desktop.dbus => return Ok(Plan::DBus { action: action.to_string() }),
            None => return Err(format!("the action {action} of {} has no Exec", desktop.name)),
        }
    };
    let exec = exec.unwrap_or_default();
    if desktop.terminal && terminal.is_empty() {
        return Err(format!(
            "{} runs in a terminal: give its terminal as the parameter `terminal`, such as [\"foot\"]",
            desktop.name
        ));
    }
    let argv = exec_argv(&exec, &desktop.name, &desktop.file, &icon)
        .map_err(|reason| format!("cannot read the Exec of {}: {reason}", desktop.name))?;
    let mut out: Vec<String> = Vec::new();
    if desktop.terminal {
        out.extend(terminal.iter().cloned());
    }
    if !desktop.path.is_empty() && is_dir(&desktop.path) {
        out.extend(["env", "-C", desktop.path.as_str()].iter().map(|s| s.to_string()));
    }
    out.extend(argv);
    Ok(Plan::Argv(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn de() -> Locale {
        Locale { keys: keys_of("de_DE.UTF-8") }
    }

    fn parse_text(text: &str) -> Desktop {
        parse(text.as_bytes(), "app", "/x/app.desktop", &Locale::default()).expect("a desktop entry")
    }

    fn visible_now(desktop: &Desktop, desktops: &[&str], tries: &[&str]) -> bool {
        let desktops: Vec<String> = desktops.iter().map(|s| s.to_string()).collect();
        visible(desktop, &desktops, &mut |p| tries.contains(&p))
    }

    fn argv(exec: &str) -> Result<Vec<String>, String> {
        exec_argv(exec, "Name", "/f/app.desktop", "")
    }

    // Rule 5: the keys of a locale, most specific first.
    #[test]
    fn a_locale_gives_its_keys_most_specific_first() {
        assert_eq!(keys_of("de_DE.UTF-8@euro"), ["de_DE@euro", "de_DE", "de@euro", "de"]);
        assert_eq!(keys_of("de_DE"), ["de_DE", "de"]);
        assert_eq!(keys_of("de.UTF-8"), ["de"]);
        assert_eq!(keys_of("fr@x"), ["fr@x", "fr"]);
        assert!(keys_of("C").is_empty());
        assert!(keys_of("POSIX").is_empty());
        assert!(keys_of("").is_empty());
    }

    #[test]
    fn the_locale_is_lc_all_then_lc_messages_then_lang() {
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
        };
        let all = Locale::from_vars(vars(&[("LC_ALL", "de_DE"), ("LC_MESSAGES", "fr"), ("LANG", "it")]));
        assert_eq!(all.keys, ["de_DE", "de"]);
        let messages = Locale::from_vars(vars(&[("LC_ALL", ""), ("LC_MESSAGES", "fr"), ("LANG", "it")]));
        assert_eq!(messages.keys, ["fr"]);
        let lang = Locale::from_vars(vars(&[("LANG", "it_IT.UTF-8")]));
        assert_eq!(lang.keys, ["it_IT", "it"]);
        assert!(Locale::from_vars(vars(&[])).keys.is_empty());
    }

    // Rule 6: the escapes of values and the lists.
    #[test]
    fn a_string_value_is_unescaped_and_an_unknown_escape_stays() {
        assert_eq!(unescape(r"a\sb\nc\td\re\\f"), "a b\nc\td\re\\f");
        assert_eq!(unescape(r"x\yz"), r"x\yz");
        assert_eq!(unescape(r"end\"), r"end\");
    }

    #[test]
    fn a_list_is_split_at_semicolons_and_an_escaped_semicolon_stays() {
        assert_eq!(split_list("a;b\\;c;"), ["a", "b;c"]);
        assert_eq!(split_list("a;;b"), ["a", "b"]);
        assert_eq!(split_list("one\\sword;"), ["one word"]);
        assert!(split_list("").is_empty());
    }

    // Rule 6: the groups, the first of a repeated key, comments, the file as a whole.
    #[test]
    fn the_first_of_a_repeated_key_counts_and_comments_are_left_out() {
        let d = parse_text("# a comment\n[Desktop Entry]\nType=Application\nName=First\nName=Second\n# Name=Third\n");
        assert_eq!(d.name, "First");
    }

    #[test]
    fn keys_of_other_groups_and_unknown_groups_are_ignored() {
        let d = parse_text("[Other]\nName=Nope\n[Desktop Entry]\nType=Application\nName=Yes\n[X-Thing]\nExec=bad\n");
        assert_eq!(d.name, "Yes");
        assert!(d.exec.is_none());
    }

    #[test]
    fn a_file_without_the_main_group_or_not_utf8_or_too_big_is_skipped() {
        assert!(parse(b"[Other]\nName=x\n", "a", "a", &Locale::default()).is_none());
        assert!(parse(b"[Desktop Entry]\nName=\xff\n", "a", "a", &Locale::default()).is_none());
        let mut big = b"[Desktop Entry]\nName=x\n".to_vec();
        big.resize(MAX_FILE + 1, b' ');
        assert!(parse(&big, "a", "a", &Locale::default()).is_none());
        let mut at_limit = b"[Desktop Entry]\nName=x\n".to_vec();
        at_limit.resize(MAX_FILE, b' ');
        assert!(parse(&at_limit, "a", "a", &Locale::default()).is_some());
    }

    #[test]
    fn a_localized_name_is_chosen_by_the_locale_and_a_missing_one_falls_back() {
        let text =
            "[Desktop Entry]\nType=Application\nName=Files\nName[de]=Dateien\nComment=Base\nComment[de_DE]=Komm\n";
        let d = parse(text.as_bytes(), "f", "f", &de()).unwrap();
        assert_eq!(d.name, "Dateien");
        assert_eq!(d.comment, "Komm");
        let english = parse(text.as_bytes(), "f", "f", &Locale::default()).unwrap();
        assert_eq!(english.name, "Files");
        assert_eq!(english.comment, "Base");
    }

    #[test]
    fn a_localized_key_that_is_empty_is_not_chosen() {
        let d = parse(b"[Desktop Entry]\nType=Application\nName=Base\nName[de]=\n", "x", "x", &de()).unwrap();
        assert_eq!(d.name, "Base");
    }

    #[test]
    fn keywords_are_localized_lists() {
        let text = "[Desktop Entry]\nType=Application\nName=X\nKeywords=web;browser;\nKeywords[de]=Netz;Surfen\n";
        let d = parse(text.as_bytes(), "x", "x", &de()).unwrap();
        assert_eq!(d.keywords, ["Netz", "Surfen"]);
        let base = parse(text.as_bytes(), "x", "x", &Locale::default()).unwrap();
        assert_eq!(base.keywords, ["web", "browser"]);
    }

    #[test]
    fn the_type_and_the_flags_are_read() {
        let d = parse_text(
            "[Desktop Entry]\nType=Application\nName=A\nExec=a\nTerminal=true\nHidden=false\nNoDisplay=true\n\
             DBusActivatable=true\nStartupWMClass=ab\nCategories=Utility;\nIcon=ico\nGenericName=Gen\n",
        );
        assert!(d.application);
        assert!(d.terminal);
        assert!(!d.hidden);
        assert!(d.no_display);
        assert!(d.dbus);
        assert_eq!(d.wm_class, "ab");
        assert_eq!(d.categories, ["Utility"]);
        assert_eq!(d.icon, "ico");
        assert_eq!(d.generic_name, "Gen");
        assert!(!parse_text("[Desktop Entry]\nType=Link\nName=A\n").application);
    }

    #[test]
    fn a_missing_name_gives_no_name() {
        let d = parse_text("[Desktop Entry]\nType=Application\nExec=a\n");
        assert!(d.name.is_empty());
        assert!(!visible_now(&d, &[], &[]));
    }

    // Rule 4: what is listed.
    #[test]
    fn a_plain_application_is_listed() {
        let d = parse_text("[Desktop Entry]\nType=Application\nName=A\nExec=a\n");
        assert!(visible_now(&d, &[], &[]));
    }

    #[test]
    fn hidden_nodisplay_and_non_applications_are_not_listed() {
        let base = "[Desktop Entry]\nType=Application\nName=A\nExec=a\n";
        assert!(!visible_now(&parse_text(&format!("{base}Hidden=true\n")), &[], &[]));
        assert!(!visible_now(&parse_text(&format!("{base}NoDisplay=true\n")), &[], &[]));
        assert!(!visible_now(&parse_text(&base.replace("Application", "Directory")), &[], &[]));
    }

    #[test]
    fn a_program_needs_an_exec_or_dbus_activation() {
        assert!(!visible_now(&parse_text("[Desktop Entry]\nType=Application\nName=A\n"), &[], &[]));
        assert!(visible_now(
            &parse_text("[Desktop Entry]\nType=Application\nName=A\nDBusActivatable=true\n"),
            &[],
            &[]
        ));
    }

    #[test]
    fn a_failed_try_exec_hides_and_a_found_one_shows() {
        let d = parse_text("[Desktop Entry]\nType=Application\nName=A\nExec=a\nTryExec=/opt/tool\n");
        assert!(!visible_now(&d, &[], &[]));
        assert!(visible_now(&d, &[], &["/opt/tool"]));
    }

    #[test]
    fn only_show_in_and_not_show_in_follow_the_desktops_in_order() {
        let only = parse_text("[Desktop Entry]\nType=Application\nName=A\nExec=a\nOnlyShowIn=GNOME;KDE;\n");
        assert!(!visible_now(&only, &["niri"], &[]));
        assert!(visible_now(&only, &["niri", "KDE"], &[]));
        assert!(!visible_now(&only, &[], &[]), "no desktop match with OnlyShowIn hides");
        let not = parse_text("[Desktop Entry]\nType=Application\nName=A\nExec=a\nNotShowIn=niri;\n");
        assert!(!visible_now(&not, &["niri"], &[]));
        assert!(visible_now(&not, &["KDE"], &[]));
        assert!(visible_now(&not, &[], &[]), "no OnlyShowIn: shown without a desktop");
        assert!(!visible_now(&not, &["KDE", "niri"], &[]), "the first desktop that is listed decides");
    }

    // Rule 4 and 6: actions.
    #[test]
    fn actions_keep_their_order_and_inherit_the_icon() {
        let text = "[Desktop Entry]\nType=Application\nName=App\nExec=app\nIcon=appicon\nActions=b;a;\n\
            [Desktop Action a]\nName=Alpha\nExec=app --alpha\n\
            [Desktop Action b]\nName=Beta\nIcon=own\nExec=app --beta\n";
        let d = parse_text(text);
        let ids: Vec<(&str, &str, &str)> =
            d.actions.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.icon.as_str())).collect();
        assert_eq!(ids, [("b", "Beta", "own"), ("a", "Alpha", "appicon")]);
    }

    #[test]
    fn an_action_without_group_name_or_exec_is_left_out() {
        let text = "[Desktop Entry]\nType=Application\nName=App\nExec=app\nActions=nogroup;noname;noexec;\n\
            [Desktop Action noname]\nExec=app\n\
            [Desktop Action noexec]\nName=No\n";
        assert!(parse_text(text).actions.is_empty());
    }

    #[test]
    fn an_action_without_exec_is_kept_when_the_program_is_dbus_activatable() {
        let text = "[Desktop Entry]\nType=Application\nName=App\nDBusActivatable=true\nActions=new;\n\
            [Desktop Action new]\nName=New window\n";
        let d = parse_text(text);
        assert_eq!(d.actions.len(), 1);
        assert!(d.actions[0].exec.is_none());
    }

    #[test]
    fn a_repeated_action_id_counts_once() {
        let text =
            "[Desktop Entry]\nType=Application\nName=App\nExec=app\nActions=a;a;\n[Desktop Action a]\nName=A\nExec=x\n";
        assert_eq!(parse_text(text).actions.len(), 1);
    }

    // Rule 7: the Exec value.
    #[test]
    fn plain_words_are_split_at_white_space() {
        assert_eq!(argv("foo  bar\tbaz").unwrap(), ["foo", "bar", "baz"]);
    }

    #[test]
    fn double_quotes_keep_spaces_and_take_the_four_escapes() {
        assert_eq!(argv(r#""a b" c"#).unwrap(), ["a b", "c"]);
        assert_eq!(argv(r#""a\"b\\c\$d\`e""#).unwrap(), ["a\"b\\c$d`e"]);
        assert_eq!(argv(r#""a\nb""#).unwrap(), [r"a\nb"], "a backslash before another character stays");
    }

    #[test]
    fn single_quotes_are_literal_and_a_backslash_outside_quotes_is_literal() {
        assert_eq!(argv(r"'a\b'").unwrap(), [r"a\b"]);
        assert_eq!(argv(r"a\ b").unwrap(), ["a b"]);
        assert_eq!(argv(r"x\yz").unwrap(), ["xyz"]);
    }

    #[test]
    fn a_word_can_join_quoted_and_plain_parts_and_empty_quotes_are_an_argument() {
        assert_eq!(argv(r#"a"b c"d"#).unwrap(), ["ab cd"]);
        assert_eq!(argv(r#"foo "" bar"#).unwrap(), ["foo", "", "bar"]);
    }

    #[test]
    fn an_unclosed_quote_is_an_error() {
        assert!(argv(r#"foo "bar"#).is_err());
        assert!(argv("foo 'bar").is_err());
    }

    #[test]
    fn dollar_tilde_and_semicolon_are_never_expanded() {
        assert_eq!(argv("echo $HOME ~ a;b").unwrap(), ["echo", "$HOME", "~", "a;b"]);
    }

    #[test]
    fn the_removed_field_codes_are_dropped_and_the_others_are_expanded() {
        assert_eq!(argv("foo %f").unwrap(), ["foo"]);
        assert_eq!(argv("foo %U %F %u").unwrap(), ["foo"]);
        assert_eq!(argv("foo --x=%f").unwrap(), ["foo", "--x="]);
        assert_eq!(argv("foo 100%%").unwrap(), ["foo", "100%"]);
        assert_eq!(argv(r#"foo "%f""#).unwrap(), ["foo"]);
        assert_eq!(argv("foo %d%n").unwrap(), ["foo"]);
    }

    #[test]
    fn the_name_and_the_file_codes_are_expanded() {
        assert_eq!(
            exec_argv("foo %c %k", "Pretty Name", "/f/x.desktop", "").unwrap(),
            ["foo", "Pretty Name", "/f/x.desktop"]
        );
        assert_eq!(exec_argv("x%c", "N", "f", "").unwrap(), ["xN"]);
    }

    #[test]
    fn an_icon_code_as_a_word_gives_the_icon_flag_and_nothing_without_an_icon() {
        assert_eq!(exec_argv("foo %i bar", "N", "f", "ico").unwrap(), ["foo", "--icon", "ico", "bar"]);
        assert_eq!(exec_argv("foo %i", "N", "f", "").unwrap(), ["foo"]);
        assert!(exec_argv("foo x%i", "N", "f", "ico").is_err(), "%i inside a word is an error");
    }

    #[test]
    fn an_unknown_code_or_a_trailing_percent_is_an_error() {
        assert!(argv("foo %x").is_err());
        assert!(argv("foo %").is_err());
    }

    #[test]
    fn an_exec_with_no_words_left_is_an_error() {
        assert!(argv("%f").is_err());
        assert!(argv("   ").is_err());
        assert!(argv("").is_err());
    }

    // Rule 8 and the start.
    fn app(text: &str) -> Desktop {
        parse_text(text)
    }

    fn no_dir(_: &str) -> bool {
        false
    }

    #[test]
    fn a_program_starts_with_its_argv() {
        let d = app("[Desktop Entry]\nType=Application\nName=A\nExec=foo %U\n");
        assert_eq!(plan(&d, "", &[], &no_dir).unwrap(), Plan::Argv(vec!["foo".into()]));
    }

    #[test]
    fn a_terminal_program_needs_a_terminal_and_gets_it_in_front() {
        let d = app("[Desktop Entry]\nType=Application\nName=Htop\nExec=htop\nTerminal=true\n");
        let err = plan(&d, "", &[], &no_dir).unwrap_err();
        assert!(err.contains("Htop") && err.contains("terminal"), "{err}");
        assert_eq!(plan(&d, "", &["foot".into()], &no_dir).unwrap(), Plan::Argv(vec!["foot".into(), "htop".into()]));
        assert_eq!(
            plan(&d, "", &["alacritty".into(), "-e".into()], &no_dir).unwrap(),
            Plan::Argv(vec!["alacritty".into(), "-e".into(), "htop".into()])
        );
    }

    #[test]
    fn a_terminal_action_inherits_the_terminal_of_its_program() {
        let d = app("[Desktop Entry]\nType=Application\nName=Htop\nExec=htop\nTerminal=true\nActions=x;\n[Desktop Action x]\nName=X\nExec=htop -x\n");
        assert!(plan(&d, "x", &[], &no_dir).is_err());
        assert_eq!(
            plan(&d, "x", &["foot".into()], &no_dir).unwrap(),
            Plan::Argv(vec!["foot".into(), "htop".into(), "-x".into()])
        );
    }

    #[test]
    fn an_existing_path_is_entered_with_env_after_the_terminal() {
        let d = app("[Desktop Entry]\nType=Application\nName=A\nExec=run\nPath=/work\n");
        assert_eq!(
            plan(&d, "", &[], &|p| p == "/work").unwrap(),
            Plan::Argv(vec!["env".into(), "-C".into(), "/work".into(), "run".into()])
        );
        assert_eq!(plan(&d, "", &[], &no_dir).unwrap(), Plan::Argv(vec!["run".into()]));
        let t = app("[Desktop Entry]\nType=Application\nName=A\nExec=run\nPath=/work\nTerminal=true\n");
        assert_eq!(
            plan(&t, "", &["foot".into()], &|_| true).unwrap(),
            Plan::Argv(vec!["foot".into(), "env".into(), "-C".into(), "/work".into(), "run".into()])
        );
    }

    #[test]
    fn an_action_is_started_with_its_own_exec_and_the_name_of_its_program() {
        let d = app("[Desktop Entry]\nType=Application\nName=Pretty\nExec=a\nActions=x;\n[Desktop Action x]\nName=X\nExec=b %c\n");
        assert_eq!(plan(&d, "x", &[], &no_dir).unwrap(), Plan::Argv(vec!["b".into(), "Pretty".into()]));
        assert!(plan(&d, "missing", &[], &no_dir).is_err());
    }

    #[test]
    fn a_dbus_program_or_action_is_called_over_dbus_and_terminals_do_not_apply() {
        let d = app("[Desktop Entry]\nType=Application\nName=D\nDBusActivatable=true\nTerminal=true\nActions=new;\n[Desktop Action new]\nName=New\n");
        assert_eq!(plan(&d, "", &[], &no_dir).unwrap(), Plan::DBus { action: String::new() });
        assert_eq!(plan(&d, "new", &[], &no_dir).unwrap(), Plan::DBus { action: "new".into() });
    }

    #[test]
    fn a_bad_exec_says_why_and_starts_nothing() {
        let d = app("[Desktop Entry]\nType=Application\nName=Bad\nExec=foo %y\n");
        let err = plan(&d, "", &[], &no_dir).unwrap_err();
        assert!(err.contains("%y") && err.contains("Bad"), "{err}");
    }
}
