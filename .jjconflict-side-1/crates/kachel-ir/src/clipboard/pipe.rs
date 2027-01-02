//! The pipes of a paste (ADR 0115, #292 part B), without Wayland: `Reader` takes what another client writes into the read end
//! of a pipe, and `Sender` writes what the shell puts on the clipboard into the write end that a paste gives. Both are
//! non-blocking and take the time as an argument, so that the 2 s without progress are tested with a passed-in clock.

use std::os::fd::{AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

/// The time without a byte, or without progress, after which a transfer is given up.
pub const STALL: Duration = Duration::from_secs(2);

/// The error of the last failed system call.
fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// Makes the end non-blocking, so that a pump never waits.
fn set_nonblocking(fd: &OwnedFd) {
    let raw = fd.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFL);
        libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
}

/// Where a reading stands after a pump.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// Nothing more is there yet; the pipe is open.
    Pending,
    /// The writer closed the pipe: the bytes that came in.
    Finished(Vec<u8>),
    /// More than the limit came in: the pipe is closed at once.
    Over,
    /// No byte came for 2 s: the pipe is closed.
    Stalled,
}

/// A read of a pipe, which is closed when it is dropped.
pub struct Reader {
    fd: OwnedFd,
    limit: usize,
    buf: Vec<u8>,
    last: Instant,
}

impl Reader {
    /// A read of `fd` that takes at most `limit` bytes; the 2 s run from `now`.
    pub fn new(fd: OwnedFd, limit: usize, now: Instant) -> Reader {
        set_nonblocking(&fd);
        Reader { fd, limit, buf: Vec::new(), last: now }
    }

    /// The instant at which the read stalls if no byte comes before it.
    pub fn deadline(&self) -> Instant {
        self.last + STALL
    }

    /// Reads what is there without blocking, and says how the read stands.
    pub fn pump(&mut self, now: Instant) -> Read {
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let n = unsafe { libc::read(self.fd.as_raw_fd(), chunk.as_mut_ptr().cast(), chunk.len()) };
            if n > 0 {
                self.buf.extend_from_slice(&chunk[..n as usize]);
                self.last = now;
                if self.buf.len() > self.limit {
                    self.buf = Vec::new();
                    return Read::Over;
                }
            } else if n == 0 {
                return Read::Finished(std::mem::take(&mut self.buf));
            } else {
                match errno() {
                    libc::EINTR => {}
                    libc::EAGAIN => {
                        return if now.saturating_duration_since(self.last) >= STALL {
                            Read::Stalled
                        } else {
                            Read::Pending
                        };
                    }
                    // A pipe that breaks is given up like a stall: nothing is recorded from it.
                    _ => return Read::Stalled,
                }
            }
        }
    }
}

/// A write of `data` into a pipe, which is closed when the sender is dropped.
pub struct Sender {
    fd: OwnedFd,
    data: std::sync::Arc<[u8]>,
    written: usize,
    last: Instant,
}

/// Where a write stands after a pump.
#[derive(Debug, PartialEq, Eq)]
pub enum Write {
    Pending,
    Done,
    /// No progress for 2 s: given up, and the pipe is closed.
    Gave,
}

impl Sender {
    /// A write of `data` into `fd`; the 2 s run from `now`.
    pub fn new(fd: OwnedFd, data: std::sync::Arc<[u8]>, now: Instant) -> Sender {
        set_nonblocking(&fd);
        Sender { fd, data, written: 0, last: now }
    }

    /// The instant at which the write gives up if no progress comes before it.
    pub fn deadline(&self) -> Instant {
        self.last + STALL
    }

    /// Writes what the pipe takes without blocking.
    pub fn pump(&mut self, now: Instant) -> Write {
        loop {
            if self.written == self.data.len() {
                return Write::Done;
            }
            let rest = &self.data[self.written..];
            let n = unsafe { libc::write(self.fd.as_raw_fd(), rest.as_ptr().cast(), rest.len()) };
            if n > 0 {
                self.written += n as usize;
                self.last = now;
            } else if n == 0 {
                return Write::Pending;
            } else {
                match errno() {
                    libc::EINTR => {}
                    libc::EAGAIN => {
                        return if now.saturating_duration_since(self.last) >= STALL {
                            Write::Gave
                        } else {
                            Write::Pending
                        };
                    }
                    // A reader that went away gives the write up.
                    _ => return Write::Gave,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::os::fd::FromRawFd;
    use std::sync::Arc;

    /// A pipe as (read end, write end), both close-on-exec and, for the read end, non-blocking as Reader and Sender make them.
    fn pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0 as libc::c_int; 2];
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    #[test]
    fn a_reader_finishes_with_what_the_writer_wrote_when_the_writer_closes() {
        let (read, write) = pipe();
        let t0 = Instant::now();
        let mut reader = Reader::new(read, 100, t0);
        assert_eq!(reader.pump(t0), Read::Pending, "nothing yet, the writer is open");
        let mut writer = std::fs::File::from(write);
        writer.write_all(b"hello").unwrap();
        assert_eq!(reader.pump(t0), Read::Pending, "bytes but no end yet");
        drop(writer);
        assert_eq!(reader.pump(t0), Read::Finished(b"hello".to_vec()));
    }

    #[test]
    fn a_reader_gives_up_over_the_limit_at_once_and_closes_the_pipe() {
        let (read, write) = pipe();
        let t0 = Instant::now();
        let mut writer = std::fs::File::from(write);
        let mut reader = Reader::new(read, 10, t0);
        writer.write_all(&[b'a'; 11]).unwrap();
        assert_eq!(reader.pump(t0), Read::Over);
        // The read end is gone once the reader is dropped; the writer sees it when it writes again.
        drop(reader);
        assert!(writer.write(b"x").is_err(), "the writer finds the pipe closed");
    }

    #[test]
    fn exactly_the_limit_is_not_over() {
        let (read, write) = pipe();
        let t0 = Instant::now();
        let mut writer = std::fs::File::from(write);
        let mut reader = Reader::new(read, 10, t0);
        writer.write_all(&[b'a'; 10]).unwrap();
        drop(writer);
        assert_eq!(reader.pump(t0), Read::Finished(vec![b'a'; 10]));
    }

    #[test]
    fn a_reader_stalls_after_two_seconds_without_a_byte_on_a_passed_in_clock() {
        let (read, write) = pipe();
        let t0 = Instant::now();
        let _writer = std::fs::File::from(write);
        let mut reader = Reader::new(read, 100, t0);
        assert_eq!(reader.pump(t0 + Duration::from_millis(1999)), Read::Pending);
        assert_eq!(reader.pump(t0 + Duration::from_millis(2000)), Read::Stalled);
    }

    #[test]
    fn a_byte_restarts_the_two_seconds() {
        let (read, write) = pipe();
        let t0 = Instant::now();
        let mut writer = std::fs::File::from(write);
        let mut reader = Reader::new(read, 100, t0);
        writer.write_all(b"a").unwrap();
        assert_eq!(reader.pump(t0 + Duration::from_millis(1500)), Read::Pending);
        assert_eq!(reader.pump(t0 + Duration::from_millis(3000)), Read::Pending, "1.5 s since the byte: still waiting");
        assert_eq!(reader.pump(t0 + Duration::from_millis(3600)), Read::Stalled);
    }

    #[test]
    fn a_new_read_ends_the_old_one_when_the_old_reader_is_dropped() {
        let (read, write) = pipe();
        let t0 = Instant::now();
        let mut writer = std::fs::File::from(write);
        let old = Reader::new(read, 100, t0);
        drop(old);
        assert!(writer.write(b"x").is_err());
    }

    #[test]
    fn a_sender_writes_a_large_payload_as_the_reader_takes_it() {
        let (read, write) = pipe();
        let t0 = Instant::now();
        let data: Arc<[u8]> = Arc::from(vec![7u8; 200_000]);
        let mut sender = Sender::new(write, Arc::clone(&data), t0);
        let mut reader = std::fs::File::from(read);
        let mut got = Vec::new();
        let mut buf = vec![0u8; 65536];
        loop {
            match sender.pump(t0) {
                Write::Done => break,
                Write::Gave => panic!("no progress for 2 s is not the case here"),
                Write::Pending => {
                    let n = reader.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                }
            }
        }
        drop(sender);
        reader.read_to_end(&mut got).unwrap();
        assert_eq!(got, *data);
    }

    #[test]
    fn a_sender_gives_up_after_two_seconds_without_progress_and_closes_the_pipe() {
        let (read, write) = pipe();
        let t0 = Instant::now();
        let data: Arc<[u8]> = Arc::from(vec![1u8; 200_000]);
        let mut sender = Sender::new(write, data, t0);
        assert_eq!(sender.pump(t0), Write::Pending, "the pipe takes some, not all");
        assert_eq!(sender.pump(t0 + Duration::from_millis(1999)), Write::Pending);
        assert_eq!(sender.pump(t0 + Duration::from_millis(2000)), Write::Gave);
        drop(sender);
        let mut rest = Vec::new();
        std::fs::File::from(read).read_to_end(&mut rest).unwrap();
        assert!(rest.len() < 200_000, "the reader gets what was written, then the end of the pipe");
    }
}
