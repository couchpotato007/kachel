//! The transfers of the clipboard (ADR 0101, #255, point 12): the pipes that a paste reads from and a copy writes to.
//! They are plain file descriptors, so no Wayland type is in here. The pipes are non-blocking and an epoll watches
//! them, so the loop wakes when one has data; `step` tries every open transfer, whatever the epoll reported.

use rustix::event::epoll::{self, CreateFlags, EventData, EventFlags};
use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
use rustix::io::{read, write, Errno};
use std::collections::BTreeMap;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The most a paste reads; more ends it with nothing pasted (ADR 0101, #255, point 12).
pub(crate) const MAX_READ: usize = 1 << 20;

/// The time a read may take from its start, and a write may go without progress (ADR 0101, #255, point 12).
pub(crate) const TIMEOUT: Duration = Duration::from_secs(1);

/// The most a read takes from the pipe in one call.
const CHUNK: usize = 64 * 1024;

/// The epoll key of the display; the transfers take keys from 1 on.
const DISPLAY: u64 = 0;

/// What a transfer does with its pipe.
enum Kind {
    /// Reads a text for the pasted number `number`, from the start of the pipe to its end.
    Read { number: u64, buf: Vec<u8> },
    /// Writes `text` from `offset` on; the pipe is closed when all of it is written.
    Write { text: Arc<str>, offset: usize },
}

struct Transfer {
    fd: OwnedFd,
    /// When the read started, or the last progress of the write.
    at: Instant,
    kind: Kind,
}

/// What a transfer did in a step.
enum Progress {
    Open,
    /// A read ended, with its text or None.
    Read(Option<String>),
    Written,
}

/// The pipes of the clipboard, and the epoll that watches them with the display.
pub(crate) struct Transfers {
    epoll: OwnedFd,
    open: BTreeMap<u64, Transfer>,
    next: u64,
}

impl Transfers {
    /// The epoll with the display's descriptor, which is read when it has data.
    pub(crate) fn new(display: BorrowedFd<'_>) -> Transfers {
        let epoll = epoll::create(CreateFlags::CLOEXEC).expect("the epoll is made");
        epoll::add(&epoll, display, EventData::new_u64(DISPLAY), EventFlags::IN).expect("the epoll takes the display");
        Transfers { epoll, open: BTreeMap::new(), next: DISPLAY + 1 }
    }

    /// A duplicate of the epoll: it is readable when the display or one of the pipes is.
    pub(crate) fn connection(&self) -> OwnedFd {
        self.epoll.try_clone().expect("the epoll can be duplicated")
    }

    /// Starts reading the pipe `fd` for the pasted number `number`, at `now`.
    pub(crate) fn read(&mut self, number: u64, fd: OwnedFd, now: Instant) {
        self.add(Transfer { fd, at: now, kind: Kind::Read { number, buf: Vec::new() } }, EventFlags::IN);
    }

    /// Starts writing `text` to the pipe `fd`, at `now`.
    pub(crate) fn write(&mut self, text: Arc<str>, fd: OwnedFd, now: Instant) {
        self.add(Transfer { fd, at: now, kind: Kind::Write { text, offset: 0 } }, EventFlags::OUT);
    }

    /// Takes the pipe into the epoll with its key, non-blocking. A pipe the epoll refuses still gets its steps: only
    /// the wake-up is lost, and the deadline of `wake` still ends it.
    fn add(&mut self, transfer: Transfer, flags: EventFlags) {
        let current = fcntl_getfl(&transfer.fd).expect("the flags of the pipe are read");
        fcntl_setfl(&transfer.fd, current | OFlags::NONBLOCK).expect("the pipe is made non-blocking");
        let key = self.next;
        self.next += 1;
        let _ = epoll::add(&self.epoll, &transfer.fd, EventData::new_u64(key), flags);
        self.open.insert(key, transfer);
    }

    /// Moves every open transfer as far as the pipes allow, without waiting. The reads that ended are returned as
    /// `(number, text)`, in the order of their start; the ended writes are dropped.
    pub(crate) fn step(&mut self, now: Instant) -> Vec<(u64, Option<String>)> {
        let mut ended = Vec::new();
        for key in self.open.keys().copied().collect::<Vec<u64>>() {
            let Some(mut transfer) = self.open.remove(&key) else {
                continue;
            };
            match transfer.advance(now) {
                Progress::Open => {
                    self.open.insert(key, transfer);
                }
                Progress::Read(text) => {
                    if let Kind::Read { number, .. } = &transfer.kind {
                        ended.push((*number, text));
                    }
                    self.finish(&transfer);
                }
                Progress::Written => self.finish(&transfer),
            }
        }
        ended
    }

    /// Takes the pipe out of the epoll before it is closed.
    fn finish(&self, transfer: &Transfer) {
        let _ = epoll::delete(&self.epoll, &transfer.fd);
    }

    /// The next time a transfer ends by its deadline, if one is open.
    pub(crate) fn wake(&self) -> Option<Instant> {
        self.open.values().map(|transfer| transfer.at + TIMEOUT).min()
    }
}

impl Transfer {
    /// Moves the transfer as far as its pipe allows at `now`, without waiting.
    fn advance(&mut self, now: Instant) -> Progress {
        match &mut self.kind {
            Kind::Read { buf, .. } => {
                loop {
                    let start = buf.len();
                    buf.resize(start + CHUNK, 0);
                    match read(&self.fd, &mut buf[start..]) {
                        Ok(0) => {
                            buf.truncate(start);
                            return Progress::Read(String::from_utf8(std::mem::take(buf)).ok());
                        }
                        Ok(n) => {
                            buf.truncate(start + n);
                            if buf.len() > MAX_READ {
                                return Progress::Read(None);
                            }
                        }
                        Err(Errno::INTR) => buf.truncate(start),
                        Err(Errno::AGAIN) => {
                            buf.truncate(start);
                            break;
                        }
                        // A failed pipe ends the read with nothing pasted.
                        Err(_) => return Progress::Read(None),
                    }
                }
                if now >= self.at + TIMEOUT {
                    return Progress::Read(None);
                }
                Progress::Open
            }
            Kind::Write { text, offset } => {
                while *offset < text.len() {
                    match write(&self.fd, &text.as_bytes()[*offset..]) {
                        Ok(0) => break,
                        Ok(n) => {
                            *offset += n;
                            self.at = now;
                        }
                        Err(Errno::INTR) => {}
                        Err(Errno::AGAIN) => break,
                        // The reader closed the pipe (EPIPE) or the pipe failed: the write ends.
                        Err(_) => return Progress::Written,
                    }
                }
                if *offset >= text.len() {
                    return Progress::Written;
                }
                if now >= self.at + TIMEOUT {
                    return Progress::Written;
                }
                Progress::Open
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::event::{poll, PollFd, PollFlags};
    use std::os::fd::AsFd;

    /// A pipe as (read end, write end).
    fn pipe() -> (OwnedFd, OwnedFd) {
        rustix::pipe::pipe().expect("a pipe is made")
    }

    /// The transfers with a display that sends nothing, and the pipe of the display's write end.
    fn transfers() -> (Transfers, OwnedFd) {
        let (display, writer) = pipe();
        (Transfers::new(display.as_fd()), writer)
    }

    /// Writes all of `bytes` into a blocking pipe, which must have room for them.
    fn write_all(fd: &OwnedFd, bytes: &[u8]) {
        let n = write(fd, bytes).expect("the pipe takes the bytes");
        assert_eq!(n, bytes.len(), "the pipe took only part of the bytes");
    }

    fn nonblocking(fd: &OwnedFd) {
        let flags = fcntl_getfl(fd).expect("the flags of the pipe are read");
        fcntl_setfl(fd, flags | OFlags::NONBLOCK).expect("the pipe is made non-blocking");
    }

    /// Reads what is in the non-blocking pipe into `into`; true at its end.
    fn drain(fd: &OwnedFd, into: &mut Vec<u8>) -> bool {
        let mut buf = [0u8; 4096];
        loop {
            match read(fd, &mut buf) {
                Ok(0) => return true,
                Ok(n) => into.extend_from_slice(&buf[..n]),
                Err(Errno::AGAIN) => return false,
                Err(e) => panic!("the pipe failed: {e}"),
            }
        }
    }

    /// Whether `fd` has something to read, without waiting.
    fn readable(fd: &OwnedFd) -> bool {
        let mut fds = [PollFd::new(fd, PollFlags::IN)];
        let now = rustix::event::Timespec { tv_sec: 0, tv_nsec: 0 };
        poll(&mut fds, Some(&now)).expect("the descriptor is polled") > 0
    }

    #[test]
    fn a_text_in_two_parts_is_read_when_the_writer_closes() {
        let (mut transfers, _display) = transfers();
        let (reader, writer) = pipe();
        let now = Instant::now();
        transfers.read(7, reader, now);
        write_all(&writer, b"eins ");
        assert!(transfers.step(now).is_empty(), "the read ends only at the end of the pipe");
        write_all(&writer, b"zwei");
        assert!(transfers.step(now).is_empty(), "the read is still open with the writer open");
        drop(writer);
        assert_eq!(transfers.step(now), vec![(7, Some("eins zwei".to_string()))]);
        assert_eq!(transfers.wake(), None, "a finished read has no deadline");
    }

    #[test]
    fn a_slow_source_gives_none_at_its_deadline_and_wake_says_when() {
        let (mut transfers, _display) = transfers();
        let (reader, writer) = pipe();
        let now = Instant::now();
        transfers.read(3, reader, now);
        write_all(&writer, b"half");
        assert!(transfers.step(now).is_empty());
        assert_eq!(transfers.wake(), Some(now + TIMEOUT), "the read's deadline is one second after its start");
        assert!(transfers.step(now + TIMEOUT - Duration::from_millis(1)).is_empty());
        assert_eq!(transfers.step(now + TIMEOUT), vec![(3, None)]);
        assert_eq!(transfers.wake(), None);
        drop(writer);
    }

    #[test]
    fn a_text_over_one_mebibyte_is_not_pasted() {
        let (mut transfers, _display) = transfers();
        let (reader, writer) = pipe();
        let now = Instant::now();
        transfers.read(4, reader, now);
        let big = vec![b'a'; MAX_READ + 1];
        let mut results = Vec::new();
        // The reader drains the pipe at each step, so each 32 KiB chunk fits; the read ends when it passes the limit.
        for chunk in big.chunks(32 * 1024) {
            write_all(&writer, chunk);
            results.extend(transfers.step(now));
            if !results.is_empty() {
                break;
            }
        }
        assert_eq!(results, vec![(4, None)]);
    }

    #[test]
    fn invalid_utf8_is_not_pasted() {
        let (mut transfers, _display) = transfers();
        let (reader, writer) = pipe();
        let now = Instant::now();
        transfers.read(5, reader, now);
        write_all(&writer, &[0xff, 0xfe]);
        drop(writer);
        assert_eq!(transfers.step(now), vec![(5, None)]);
    }

    #[test]
    fn an_empty_text_is_pasted_as_the_empty_string() {
        let (mut transfers, _display) = transfers();
        let (reader, writer) = pipe();
        let now = Instant::now();
        transfers.read(6, reader, now);
        drop(writer);
        assert_eq!(transfers.step(now), vec![(6, Some(String::new()))]);
    }

    #[test]
    fn a_write_larger_than_the_pipe_goes_on_in_several_steps() {
        let (mut transfers, _display) = transfers();
        let (reader, writer) = pipe();
        nonblocking(&reader);
        let now = Instant::now();
        let text: String = (0..200_000).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        transfers.write(Arc::from(text.as_str()), writer, now);
        let mut got = Vec::new();
        let mut steps = 0;
        loop {
            steps += 1;
            assert!(steps < 1000, "the write does not end");
            transfers.step(now);
            if drain(&reader, &mut got) {
                break;
            }
        }
        assert!(steps > 1, "a pipe holds less than 200 KB, so the first step cannot write all");
        assert_eq!(got, text.as_bytes());
        assert_eq!(transfers.wake(), None);
    }

    #[test]
    fn a_reader_that_closes_early_ends_the_write_without_a_panic() {
        let (mut transfers, _display) = transfers();
        let (reader, writer) = pipe();
        let now = Instant::now();
        transfers.write(Arc::from("x".repeat(200_000).as_str()), writer, now);
        drop(reader);
        assert!(transfers.step(now).is_empty());
        assert_eq!(transfers.wake(), None, "the write ended with the broken pipe");
        assert!(transfers.step(now).is_empty());
    }

    #[test]
    fn the_epoll_is_readable_when_a_pipe_has_data_and_not_before() {
        let (mut transfers, _display) = transfers();
        let (reader, writer) = pipe();
        let now = Instant::now();
        transfers.read(8, reader, now);
        let epoll = transfers.connection();
        assert!(!readable(&epoll), "the epoll has nothing before the pipe has data");
        write_all(&writer, b"x");
        assert!(readable(&epoll), "the epoll is readable when the pipe has data");
        assert!(readable(&transfers.connection()), "a duplicate of the epoll is readable too");
    }
}
