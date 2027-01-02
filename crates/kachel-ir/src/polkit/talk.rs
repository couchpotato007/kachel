//! The conversation with polkit's helper (ADR 0121, #351). The helper is the unix socket `/run/polkit/agent-helper.socket`
//! where it exists, else polkit's own program `polkit-agent-helper-1`, which polkit makes setuid root: Kachel brings no
//! setuid program. Both speak the protocol of polkit's `polkitagentsession.c` and `polkitagenthelper-pam.c` (polkit 128):
//! the socket gets the user and then the cookie, each as a line; the program gets the user as its argument and the cookie as
//! its first stdin line. Then the helper writes one line per message (`PAM_PROMPT_ECHO_OFF text`, `PAM_PROMPT_ECHO_ON text`,
//! `PAM_ERROR_MSG text`, `PAM_TEXT_INFO text`), and each prompt waits for one answer line; its last line is `SUCCESS` or
//! `FAILURE`. The texts are C-escaped (`g_strescape` in the helper, `g_strcompress` here).
//!
//! The lines are read on a worker thread and posted to the loop (`event.rs`, `ProcKind::Talk`), which calls the program's
//! callback. The answers are written by a second worker; a written answer is wiped from its buffer at once.

use std::io::{Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::thread;

use calloop::channel::Sender;

use crate::proc::{self as process, Credits, Event};

/// The socket of polkit's helper, where the system has one.
pub const SOCKET: &str = "/run/polkit/agent-helper.socket";

/// The helper programs of polkit, where the system puts them (the first that exists is used).
const PROGRAMS: [&str; 3] = [
    "/run/wrappers/bin/polkit-agent-helper-1",
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
];

/// The helper of this run. A stand-in in a test is named by `KACHEL_POLKIT_HELPER`: a socket, or else a program. A headless
/// run has none unless the variable names one, so it talks to nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Socket(String),
    Program(String),
}

/// The helper of this run, or None when there is none.
pub fn link() -> Option<Link> {
    if let Some(path) = std::env::var_os(super::HELPER_VARIABLE).filter(|p| !p.is_empty()) {
        let path = path.to_string_lossy().into_owned();
        return Some(if is_socket(&path) { Link::Socket(path) } else { Link::Program(path) });
    }
    if crate::icons::headless() {
        return None;
    }
    if is_socket(SOCKET) {
        return Some(Link::Socket(SOCKET.to_string()));
    }
    PROGRAMS.iter().find(|p| Path::new(p).is_file()).map(|p| Link::Program(p.to_string()))
}

fn is_socket(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket())
}

/// An open conversation: a started helper program, or a connected socket (its reading and its writing half).
pub enum Pipe {
    Process(Child),
    Socket(UnixStream, UnixStream),
}

/// Starts the helper of `link` for `user`: the program gets the user as its argument; the socket is connected (the user and
/// the cookie are written by the caller). The error is the text for the program, which says why it failed.
pub fn open(link: &Link, user: &str) -> Result<Pipe, String> {
    match link {
        Link::Socket(path) => UnixStream::connect(path)
            .and_then(|reader| reader.try_clone().map(|writer| Pipe::Socket(reader, writer)))
            .map_err(|e| format!("polkit: {path}: {e}")),
        Link::Program(path) => Command::new(path)
            .arg(user)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // The helper leads its own process group, so that SIGTERM reaches it whole.
            .process_group(0)
            .spawn()
            .map(Pipe::Process)
            .map_err(|e| format!("polkit: {path}: {e}")),
    }
}

/// Hands an open conversation to worker threads: `writes` is written to the helper in order (a closed channel closes the
/// helper's input), and each line of the helper is posted as `(id, event)` to the loop, then `Done` when the helper has
/// ended. `credits` limits the lines waiting in the loop. `reaped` is set once the child is reaped.
pub fn supervise(
    pipe: Pipe,
    writes: Receiver<Vec<u8>>,
    credits: Credits,
    reaped: Arc<AtomicBool>,
    id: u64,
    tx: Sender<(u64, Event)>,
) {
    let (reader, writer, child): (Box<dyn Read + Send>, Box<dyn Write + Send>, Option<Child>) = match pipe {
        Pipe::Process(mut child) => {
            let stdin = child.stdin.take().expect("a piped stdin");
            let stdout = child.stdout.take().expect("a piped stdout");
            (Box::new(stdout), Box::new(stdin), Some(child))
        }
        Pipe::Socket(reader, writer) => (Box::new(reader), Box::new(writer), None),
    };
    thread::spawn(move || write_each(writer, writes));
    thread::spawn(move || {
        process::read_lines(Some(reader), &credits, |event| tx.send((id, event)).is_ok());
        let status = match child {
            Some(mut child) => child.wait().map_or(-1, process::status_of),
            None => 0,
        };
        // From here on the pid may be reused, so `Running::terminate` must not signal it.
        reaped.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ =
            tx.send((id, Event::Done(Ok(process::Output { stdout: String::new(), stderr: String::new(), status }))));
    });
}

/// Writes each message to the helper, and wipes it after the write. A failed write ends the writing; the helper then sees
/// the end of its input.
fn write_each(mut writer: Box<dyn Write + Send>, writes: Receiver<Vec<u8>>) {
    for mut bytes in writes.iter() {
        let written = writer.write_all(&bytes).and_then(|()| writer.flush()).is_ok();
        wipe(&mut bytes);
        if !written {
            break;
        }
    }
    // The lines queued behind a failed write are wiped too, not dropped with the channel.
    for mut bytes in writes.try_iter() {
        wipe(&mut bytes);
    }
}

/// Overwrites the bytes with zeros; the compiler may not drop the writes.
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, exclusive reference to one byte of the slice.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

/// The most characters of a text of the helper that is shown.
pub const TEXT_LIMIT: usize = 300;

/// A text of the helper as one line to show: each control character becomes a space, and the text is cut at `TEXT_LIMIT`
/// characters.
pub fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(TEXT_LIMIT).collect()
}

/// The meaning of one line of the helper: its tag, and its text (C-unescaped, `one_line`). A line that is none of the tags has
/// the tag `UNKNOWN` and no text, as the helper itself ends the conversation on it.
pub fn parse(line: &str) -> (&'static str, String) {
    const PROMPTS: [(&str, &str); 4] = [
        ("PAM_PROMPT_ECHO_OFF ", "ECHO_OFF"),
        ("PAM_PROMPT_ECHO_ON ", "ECHO_ON"),
        ("PAM_ERROR_MSG ", "ERROR"),
        ("PAM_TEXT_INFO ", "INFO"),
    ];
    for (prefix, tag) in PROMPTS {
        if let Some(rest) = line.strip_prefix(prefix) {
            return (tag, one_line(&unescape(rest)));
        }
    }
    match line {
        "SUCCESS" => ("SUCCESS", String::new()),
        "FAILURE" => ("FAILURE", String::new()),
        _ => ("UNKNOWN", String::new()),
    }
}

/// C-unescapes a text like `g_strcompress`: the simple escapes, octal `\NNN` and hex `\xHH`. An unknown escape keeps its
/// character.
pub fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 == bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let c = bytes[i + 1];
        i += 2;
        match c {
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'v' => out.push(11),
            b'0'..=b'7' => {
                let mut value = u32::from(c - b'0');
                let mut digits = 1;
                while digits < 3 && i < bytes.len() && (b'0'..=b'7').contains(&bytes[i]) {
                    value = value * 8 + u32::from(bytes[i] - b'0');
                    i += 1;
                    digits += 1;
                }
                out.push(value as u8);
            }
            b'x' => {
                let mut value = 0u32;
                let mut digits = 0;
                while digits < 2 && i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                    value = value * 16 + char::from(bytes[i]).to_digit(16).unwrap_or(0);
                    i += 1;
                    digits += 1;
                }
                if digits == 0 {
                    out.push(b'x');
                } else {
                    out.push(value as u8);
                }
            }
            other => out.push(other),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompts_and_results_are_told_apart() {
        assert_eq!(parse("PAM_PROMPT_ECHO_OFF Password: "), ("ECHO_OFF", "Password: ".to_string()));
        assert_eq!(parse("PAM_PROMPT_ECHO_ON Code:"), ("ECHO_ON", "Code:".to_string()));
        assert_eq!(parse("PAM_ERROR_MSG Sorry, try again."), ("ERROR", "Sorry, try again.".to_string()));
        assert_eq!(parse("PAM_TEXT_INFO Touch the sensor"), ("INFO", "Touch the sensor".to_string()));
        assert_eq!(parse("SUCCESS"), ("SUCCESS", String::new()));
        assert_eq!(parse("FAILURE"), ("FAILURE", String::new()));
        assert_eq!(parse("something else"), ("UNKNOWN", String::new()));
    }

    #[test]
    fn a_text_is_unescaped_like_glib() {
        assert_eq!(unescape(r"a\nb\\c\"), "a\nb\\c\\");
        assert_eq!(unescape(r"\101\x42\q"), "ABq");
        assert_eq!(unescape(r"\xZ"), "xZ");
    }

    #[test]
    fn an_empty_prompt_is_a_prompt_and_a_bare_tag_is_unknown() {
        assert_eq!(parse("PAM_PROMPT_ECHO_OFF "), ("ECHO_OFF", String::new()));
        assert_eq!(parse("PAM_TEXT_INFO "), ("INFO", String::new()));
        assert_eq!(parse("PAM_PROMPT_ECHO_OFF"), ("UNKNOWN", String::new()));
        assert_eq!(parse(""), ("UNKNOWN", String::new()));
    }

    #[test]
    fn a_lone_backslash_at_the_end_stays_and_an_invalid_byte_is_replaced() {
        assert_eq!(unescape("a\\"), "a\\");
        assert_eq!(unescape(r"\xff"), "\u{fffd}");
    }

    #[test]
    fn a_headless_run_without_the_variable_has_no_helper() {
        let before = std::env::var_os(super::super::HELPER_VARIABLE);
        // The variable of this process is put back after the check.
        std::env::remove_var(super::super::HELPER_VARIABLE);
        crate::icons::set_headless(true);
        let none = link().is_none();
        crate::icons::set_headless(false);
        if let Some(value) = before {
            std::env::set_var(super::super::HELPER_VARIABLE, value);
        }
        assert!(none, "a headless run has no helper unless the variable names one");
    }

    #[test]
    fn a_text_of_the_helper_is_one_line_and_cut() {
        assert_eq!(parse(r"PAM_TEXT_INFO one\ntwo"), ("INFO", "one two".to_string()));
        assert_eq!(parse("PAM_ERROR_MSG a\tb\x07c"), ("ERROR", "a b c".to_string()));
        let long = format!("PAM_PROMPT_ECHO_ON {}", "x".repeat(400));
        assert_eq!(parse(&long).1.chars().count(), TEXT_LIMIT);
    }

    #[test]
    fn a_wiped_buffer_is_zero() {
        let mut bytes = b"secret".to_vec();
        wipe(&mut bytes);
        assert!(bytes.iter().all(|&b| b == 0));
    }
}
