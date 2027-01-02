//! The log of the run (#122): what the program prints and what the runtime and the shell report on stderr, kept as a ring of
//! the last `CAPACITY` entries for the inspector's `logs`. Every line of those goes through the functions here, so the log and
//! the streams agree; the text written is the text written before (ADR 0031).

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

/// How many entries the log keeps: the oldest go first.
pub const CAPACITY: usize = 1000;

/// The stream a line was written to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

impl Stream {
    /// The name of the stream in the inspector's answer.
    pub fn name(self) -> &'static str {
        match self {
            Stream::Out => "out",
            Stream::Err => "err",
        }
    }
}

/// One line of the log: its sequence number (from 1), the run's clock in ms when it was written, its stream, and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub seq: u64,
    pub time: i64,
    pub stream: Stream,
    pub text: String,
}

/// The ring of the last `CAPACITY` entries. The process keeps one (see `record`); the ring itself is tested on its own.
#[derive(Debug)]
pub struct Ring {
    entries: VecDeque<Entry>,
    next: u64,
}

impl Default for Ring {
    fn default() -> Ring {
        Ring::new()
    }
}

impl Ring {
    pub const fn new() -> Ring {
        Ring { entries: VecDeque::new(), next: 1 }
    }

    /// Appends a line, dropping the oldest entry when the ring is full.
    pub fn push(&mut self, time: i64, stream: Stream, text: &str) {
        let seq = self.next;
        self.next += 1;
        self.entries.push_back(Entry { seq, time, stream, text: text.to_string() });
        while self.entries.len() > CAPACITY {
            self.entries.pop_front();
        }
    }

    /// Replaces each line that `hide` hides by the concealed text (see `conceal`).
    pub fn conceal(&mut self, hide: &crate::clipboard::hide::Hide) {
        for entry in &mut self.entries {
            if hide.hides(&entry.text) {
                entry.text = crate::clipboard::hide::CONCEALED.to_string();
            }
        }
    }

    /// The entries whose sequence number is greater than `since`, in order.
    pub fn since(&self, since: u64) -> Vec<Entry> {
        self.entries.iter().filter(|entry| entry.seq > since).cloned().collect()
    }
}

/// The clock of the run in ms, as the loop last set it: the time of the entries written from now on.
static TIME: AtomicI64 = AtomicI64::new(0);

/// The log of the process.
static LOG: Mutex<Ring> = Mutex::new(Ring::new());

/// Sets the run's clock: the time of the entries written from now on (called at each iteration of the loop).
pub fn set_time(ms: i64) {
    TIME.store(ms, Ordering::Relaxed);
}

/// Records a line in the log of the process, at the time that was set last.
fn record(stream: Stream, text: &str) {
    let time = TIME.load(Ordering::Relaxed);
    LOG.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(time, stream, text);
}

/// Replaces, for good, each line of the log that `hide` hides by `<clipboard content>` (ADR 0115, point 8): the lines that
/// hold the content of an entry of the real clipboard, before that entry leaves the history.
pub fn conceal(hide: &crate::clipboard::hide::Hide) {
    LOG.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).conceal(hide);
}

/// The entries of the log whose sequence number is greater than `since` (all of them when it is 0).
pub fn entries_since(since: u64) -> Vec<Entry> {
    LOG.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).since(since)
}

/// Writes `text` and a line break to `out` (the program's output, `print`) and records it as an `out` entry.
pub fn stdout_line(out: &mut dyn Write, text: &str) {
    let _ = writeln!(out, "{text}");
    record(Stream::Out, text);
}

/// Writes `text` to stderr as it is, and records each of its lines as an `err` entry.
pub fn stderr_text(text: &str) {
    eprint!("{text}");
    for line in text.lines() {
        record(Stream::Err, line);
    }
}

/// `eprintln!`, through the log: the same text on stderr, and an `err` entry for it (#122).
#[macro_export]
macro_rules! logged_eprintln {
    ($($arg:tt)*) => {
        $crate::log::stderr_text(&format!("{}\n", format_args!($($arg)*)))
    };
}

/// `eprint!`, through the log: the same text on stderr, and an `err` entry for its lines (#122).
#[macro_export]
macro_rules! logged_eprint {
    ($($arg:tt)*) => {
        $crate::log::stderr_text(&format!("{}", format_args!($($arg)*)))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_keeps_the_last_entries_and_numbers_them_from_one() {
        let mut ring = Ring::new();
        for n in 0..(CAPACITY + 5) {
            ring.push(n as i64, Stream::Out, &format!("line {n}"));
        }
        let kept = ring.since(0);
        assert_eq!(kept.len(), CAPACITY, "the ring keeps {CAPACITY} entries");
        assert_eq!(kept[0].seq, 6, "the oldest five are gone, and the numbering goes on");
        assert_eq!(kept[0].text, "line 5");
        assert_eq!(kept.last().map(|e| e.seq), Some((CAPACITY + 5) as u64));
    }

    #[test]
    fn since_gives_the_entries_after_it() {
        let mut ring = Ring::new();
        ring.push(10, Stream::Out, "a");
        ring.push(20, Stream::Err, "b");
        ring.push(30, Stream::Out, "c");
        let after = ring.since(1);
        assert_eq!(after.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(after[0], Entry { seq: 2, time: 20, stream: Stream::Err, text: "b".into() });
        assert!(ring.since(3).is_empty(), "nothing after the last entry");
    }
}
