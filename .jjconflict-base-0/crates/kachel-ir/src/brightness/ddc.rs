//! The DDC/CI protocol of an external monitor (ADR 0114, amended for M17, #350): the brightness is VCP feature 0x10, read with
//! a request of three bytes and an answer of eleven, and set with one write. The monitor sits at the I2C address 0x37 of an
//! `i2c-dev` bus; the frames are the VESA DDC/CI framing (a request is checked from 0x6E, the monitor's write address; an
//! answer from 0x50, the host's address). `Bus` is the bus: `Dev` is the kernel's device, and the tests use a stand-in.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::thread;
use std::time::Duration;

/// The VCP feature of the brightness.
pub const BRIGHTNESS: u8 = 0x10;
/// The I2C address of a monitor's DDC/CI service.
const ADDRESS: libc::c_ulong = 0x37;
/// The `I2C_SLAVE` request of `linux/i2c-dev.h`: the address that the next reads and writes go to.
const I2C_SLAVE: libc::c_ulong = 0x0703;
/// The host's address, the first byte of a request after the monitor's (`0x6E`).
const HOST: u8 = 0x51;
/// The monitor's address as the checksum of a request starts from it.
const MONITOR: u8 = 0x6E;
/// The checksum of an answer starts from the host's address (`0x50`, the monitor's answer is addressed to the host).
const ANSWER_START: u8 = 0x50;
/// The length of an answer to a get: the source, the length, the opcode, the result, the feature, its type, the maximum and
/// the current value, and the checksum.
const ANSWER_LEN: usize = 11;
/// How often a get or a set is tried before it gives up: a monitor that is busy refuses a transaction now and then.
pub const TRIES: u32 = 3;
/// The pause between a get request and its answer.
const GET_PAUSE_MS: u64 = 40;
/// The pause after a set, before the monitor takes the next command.
const SET_PAUSE_MS: u64 = 50;
/// The pause before the next try of a get, after a refused one: a busy monitor needs a moment.
pub(crate) const RETRY_PAUSE_MS: u64 = 50;

/// The two values of a get: the level the monitor shows, and its maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vcp {
    pub current: u16,
    pub max: u16,
}

/// Why a monitor did not give an answer. Each of them is one text: the monitor does not answer.
#[derive(Debug)]
pub enum Error {
    /// The bus failed (a silent or asleep monitor, or a device that is gone).
    Io(io::Error),
    /// The answer has another length, another opcode, a wrong checksum or another feature.
    Malformed,
    /// The monitor says it does not have the feature (result code 1).
    Unsupported,
    /// The monitor tells a maximum of zero: it cannot show a level.
    NoLevels,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(error) => write!(f, "{error}"),
            Error::Malformed => write!(f, "the answer is malformed"),
            Error::Unsupported => write!(f, "the feature is not supported"),
            Error::NoLevels => write!(f, "the monitor has no levels"),
        }
    }
}

/// The bus of one monitor: bytes go out, answers come in, and a pause waits for the monitor.
pub trait Bus {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    fn pause(&mut self, ms: u64);
}

/// The XOR of bytes: the checksum of a frame.
fn xor(start: u8, bytes: &[u8]) -> u8 {
    bytes.iter().fold(start, |acc, byte| acc ^ byte)
}

/// The request that gets feature `code`: `51 82 01 CODE CHK`.
pub fn get_request(code: u8) -> [u8; 5] {
    let head = [HOST, 0x82, 0x01, code];
    [head[0], head[1], head[2], head[3], xor(MONITOR, &head)]
}

/// The request that sets feature `code` to `value`: `51 84 03 CODE HI LO CHK`.
pub fn set_request(code: u8, value: u16) -> [u8; 7] {
    let [hi, lo] = value.to_be_bytes();
    let head = [HOST, 0x84, 0x03, code, hi, lo];
    [head[0], head[1], head[2], head[3], head[4], head[5], xor(MONITOR, &head)]
}

/// Reads the answer to a get of feature `code`: the monitor's source, the length (0x88), the reply opcode (0x02), a result of
/// zero, the same feature, its type, the maximum and the current value, and the checksum from 0x50.
pub fn parse_answer(frame: &[u8], code: u8) -> Result<Vcp, Error> {
    if frame.len() != ANSWER_LEN || frame[1] != 0x88 || frame[2] != 0x02 {
        return Err(Error::Malformed);
    }
    if xor(ANSWER_START, &frame[..ANSWER_LEN - 1]) != frame[ANSWER_LEN - 1] {
        return Err(Error::Malformed);
    }
    match frame[3] {
        0 => {}
        1 => return Err(Error::Unsupported),
        _ => return Err(Error::Malformed),
    }
    if frame[4] != code {
        return Err(Error::Malformed);
    }
    let max = u16::from_be_bytes([frame[6], frame[7]]);
    let current = u16::from_be_bytes([frame[8], frame[9]]);
    if max == 0 {
        return Err(Error::NoLevels);
    }
    Ok(Vcp { current, max })
}

/// The eleven bytes that a monitor answers to a get of the brightness with `vcp` (the fake of `--fake brightness=FILE` speaks it).
pub fn answer_frame(vcp: Vcp) -> Vec<u8> {
    let [max_hi, max_lo] = vcp.max.to_be_bytes();
    let [cur_hi, cur_lo] = vcp.current.to_be_bytes();
    let mut frame = vec![MONITOR, 0x88, 0x02, 0x00, BRIGHTNESS, 0x00, max_hi, max_lo, cur_hi, cur_lo];
    frame.push(xor(ANSWER_START, &frame));
    frame
}

/// Gets feature `code` from the monitor on `bus`, tried at most `TRIES` times. The last failure is the answer.
pub fn get<B: Bus + ?Sized>(bus: &mut B, code: u8) -> Result<Vcp, Error> {
    let mut last = Error::Malformed;
    for attempt in 0..TRIES {
        if attempt > 0 {
            bus.pause(RETRY_PAUSE_MS);
        }
        if let Err(error) = bus.write(&get_request(code)) {
            last = Error::Io(error);
            continue;
        }
        bus.pause(GET_PAUSE_MS);
        let mut frame = [0u8; ANSWER_LEN];
        match bus.read(&mut frame) {
            Ok(n) => match parse_answer(&frame[..n], code) {
                Ok(vcp) => return Ok(vcp),
                Err(Error::Unsupported) => return Err(Error::Unsupported),
                Err(error) => last = error,
            },
            Err(error) => last = Error::Io(error),
        }
    }
    Err(last)
}

/// Sets feature `code` to `value` on the monitor on `bus`: one write, then the pause of a set. A refused write is tried at
/// most `TRIES` times.
pub fn set<B: Bus + ?Sized>(bus: &mut B, code: u8, value: u16) -> Result<(), Error> {
    let mut tries = 1;
    loop {
        let written = bus.write(&set_request(code, value));
        bus.pause(SET_PAUSE_MS);
        match written {
            Ok(()) => return Ok(()),
            Err(error) if tries == TRIES => return Err(Error::Io(error)),
            Err(_) => tries += 1,
        }
    }
}

/// The buses that a connector may have, tried in turn: a write that one refuses goes to the next one at the next try, until a
/// read was answered; from then on the bus stays. A DisplayPort connector has two (see `monitors::buses_of`).
pub struct Buses<B> {
    buses: Vec<B>,
    at: usize,
    found: bool,
}

impl<B: Bus> Buses<B> {
    /// The buses in the order they are tried; at least one.
    pub fn new(buses: Vec<B>) -> Buses<B> {
        debug_assert!(!buses.is_empty(), "a connector without a bus is not opened");
        Buses { buses, at: 0, found: false }
    }

    fn next_unless_found(&mut self) {
        if !self.found {
            self.at = (self.at + 1) % self.buses.len();
        }
    }
}

impl<B: Bus> Bus for Buses<B> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let written = self.buses[self.at].write(bytes);
        if written.is_err() {
            self.next_unless_found();
        }
        written
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.buses[self.at].read(buf);
        match &read {
            Ok(n) if parse_answer(&buf[..*n], BRIGHTNESS).is_ok() => self.found = true,
            _ => self.next_unless_found(),
        }
        read
    }

    fn pause(&mut self, ms: u64) {
        self.buses[self.at].pause(ms);
    }
}

/// The kernel's I2C device of a monitor, opened with its address set (`I2C_SLAVE` 0x37).
pub struct Dev {
    file: File,
}

impl Dev {
    /// Opens `path` read and write, and sets the monitor's address on it. A refused open is the `PermissionDenied` error.
    pub fn open(path: &Path) -> io::Result<Dev> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        // SAFETY: the descriptor is the one of `file`, open for this call; the request takes the address as an integer.
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), I2C_SLAVE, ADDRESS) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Dev { file })
    }
}

impl Bus for Dev {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }

    fn pause(&mut self, ms: u64) {
        thread::sleep(Duration::from_millis(ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A stand-in bus: the answers come in the order they are given, each a frame or an I/O failure; the writes and the
    /// pauses are kept.
    #[derive(Default)]
    struct Stand {
        answers: VecDeque<Result<Vec<u8>, io::ErrorKind>>,
        written: Vec<Vec<u8>>,
        paused: Vec<u64>,
    }

    impl Bus for Stand {
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.written.push(bytes.to_vec());
            Ok(())
        }

        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.answers.pop_front() {
                Some(Ok(frame)) => {
                    buf[..frame.len()].copy_from_slice(&frame);
                    Ok(frame.len())
                }
                Some(Err(kind)) => Err(io::Error::from(kind)),
                None => Err(io::ErrorKind::TimedOut.into()),
            }
        }

        fn pause(&mut self, ms: u64) {
            self.paused.push(ms);
        }
    }

    /// The answer to a get of the brightness: a level of 50 of 100.
    fn answer(current: u8, max: u8) -> Vec<u8> {
        let mut frame = vec![0x6E, 0x88, 0x02, 0x00, 0x10, 0x00, 0x00, max, 0x00, current];
        frame.push(xor(ANSWER_START, &frame));
        frame
    }

    #[test]
    fn a_get_request_is_the_three_bytes_with_the_checksum_from_0x6e() {
        assert_eq!(get_request(BRIGHTNESS), [0x51, 0x82, 0x01, 0x10, 0xAC]);
    }

    #[test]
    fn a_set_request_carries_the_value_high_byte_first() {
        assert_eq!(set_request(BRIGHTNESS, 0x0032), [0x51, 0x84, 0x03, 0x10, 0x00, 0x32, 0x9A]);
    }

    #[test]
    fn an_answer_reads_the_maximum_and_the_current_value() {
        let frame = [0x6E, 0x88, 0x02, 0x00, 0x10, 0x00, 0x00, 0x64, 0x00, 0x32, 0xF2];
        assert_eq!(parse_answer(&frame, BRIGHTNESS).expect("valid"), Vcp { current: 50, max: 100 });
    }

    #[test]
    fn a_wrong_checksum_length_opcode_or_feature_is_malformed() {
        let mut bad_sum = answer(50, 100);
        bad_sum[10] ^= 1;
        assert!(matches!(parse_answer(&bad_sum, BRIGHTNESS), Err(Error::Malformed)));
        let short = answer(50, 100)[..10].to_vec();
        assert!(matches!(parse_answer(&short, BRIGHTNESS), Err(Error::Malformed)));
        let mut opcode = answer(50, 100);
        opcode[2] = 0x01;
        opcode[10] = xor(ANSWER_START, &opcode[..10]);
        assert!(matches!(parse_answer(&opcode, BRIGHTNESS), Err(Error::Malformed)));
        let mut other = answer(50, 100);
        other[4] = 0x12;
        other[10] = xor(ANSWER_START, &other[..10]);
        assert!(matches!(parse_answer(&other, BRIGHTNESS), Err(Error::Malformed)), "another feature");
    }

    #[test]
    fn a_result_code_of_one_is_unsupported_and_a_zero_maximum_has_no_levels() {
        let mut unsupported = answer(0, 100);
        unsupported[3] = 0x01;
        unsupported[10] = xor(ANSWER_START, &unsupported[..10]);
        assert!(matches!(parse_answer(&unsupported, BRIGHTNESS), Err(Error::Unsupported)));
        assert!(matches!(parse_answer(&answer(0, 0), BRIGHTNESS), Err(Error::NoLevels)));
    }

    #[test]
    fn a_get_writes_the_request_pauses_and_reads_the_answer() {
        let mut bus = Stand { answers: VecDeque::from([Ok(answer(50, 100))]), ..Stand::default() };
        assert_eq!(get(&mut bus, BRIGHTNESS).expect("answered"), Vcp { current: 50, max: 100 });
        assert_eq!(bus.written, vec![get_request(BRIGHTNESS).to_vec()]);
        assert_eq!(bus.paused, vec![GET_PAUSE_MS]);
    }

    #[test]
    fn a_get_is_tried_three_times_and_a_later_answer_counts() {
        let mut bus = Stand {
            answers: VecDeque::from([Err(io::ErrorKind::TimedOut), Ok(vec![0x00]), Ok(answer(7, 10))]),
            ..Stand::default()
        };
        assert_eq!(get(&mut bus, BRIGHTNESS).expect("the third try answers"), Vcp { current: 7, max: 10 });
        assert_eq!(bus.written.len(), 3);
    }

    #[test]
    fn a_silent_monitor_gives_up_after_three_tries() {
        let mut bus = Stand::default();
        assert!(matches!(get(&mut bus, BRIGHTNESS), Err(Error::Io(_))));
        assert_eq!(bus.written.len(), TRIES as usize, "at most three tries");
    }

    #[test]
    fn an_unsupported_feature_is_not_tried_again() {
        let mut unsupported = answer(0, 100);
        unsupported[3] = 0x01;
        unsupported[10] = xor(ANSWER_START, &unsupported[..10]);
        let mut bus = Stand { answers: VecDeque::from([Ok(unsupported)]), ..Stand::default() };
        assert!(matches!(get(&mut bus, BRIGHTNESS), Err(Error::Unsupported)));
        assert_eq!(bus.written.len(), 1);
    }

    #[test]
    fn a_set_is_one_write_and_the_pause_of_a_set() {
        let mut bus = Stand::default();
        set(&mut bus, BRIGHTNESS, 0x0032).expect("written");
        assert_eq!(bus.written, vec![set_request(BRIGHTNESS, 0x0032).to_vec()]);
        assert_eq!(bus.paused, vec![SET_PAUSE_MS]);
    }

    #[test]
    fn a_set_that_the_bus_refuses_is_an_error() {
        struct Gone;
        impl Bus for Gone {
            fn write(&mut self, _: &[u8]) -> io::Result<()> {
                Err(io::ErrorKind::NotFound.into())
            }
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::NotFound.into())
            }
            fn pause(&mut self, _: u64) {}
        }
        assert!(matches!(set(&mut Gone, BRIGHTNESS, 1), Err(Error::Io(_))));
    }

    /// A bus that refuses its first writes, and then answers each read with a level of 50 of 100.
    struct Refusing {
        refusals: u32,
        writes: u32,
    }

    impl Bus for Refusing {
        fn write(&mut self, _: &[u8]) -> io::Result<()> {
            self.writes += 1;
            if self.writes <= self.refusals {
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok(())
        }
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let frame = answer(50, 100);
            buf[..frame.len()].copy_from_slice(&frame);
            Ok(frame.len())
        }
        fn pause(&mut self, _: u64) {}
    }

    #[test]
    fn a_set_that_is_refused_once_is_tried_again() {
        let mut bus = Refusing { refusals: 1, writes: 0 };
        set(&mut bus, BRIGHTNESS, 1).expect("the second try is taken");
        assert_eq!(bus.writes, 2);
    }

    #[test]
    fn the_second_bus_is_used_when_the_first_refuses_and_stays_once_it_answered() {
        let dead = Refusing { refusals: u32::MAX, writes: 0 };
        let mut buses = Buses::new(vec![dead, Refusing { refusals: 0, writes: 0 }]);
        assert_eq!(get(&mut buses, BRIGHTNESS).expect("the second bus answers"), Vcp { current: 50, max: 100 });
        assert_eq!((buses.buses[0].writes, buses.buses[1].writes), (1, 1));
        buses.buses[1].refusals = 2;
        set(&mut buses, BRIGHTNESS, 1).expect("the same bus is tried again");
        assert_eq!((buses.buses[0].writes, buses.buses[1].writes), (1, 3), "the dead bus is not asked again");
    }
}
