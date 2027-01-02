//! The capture stream of the spectrum (ADR 0113, amended for M17, #355): a stream of libpipewire that records the monitor of the
//! default output, while a program reads a spectrum. It exists only while there is a reader, and it is not a node of any
//! listing: `thread` filters it out by its node id.
//!
//! The realtime callback (`on_process`) only copies the samples into a ring buffer: no lock, no allocation, no transform. The
//! loop of the thread reads the ring, makes the values of each reader and sends them on. The ring is a single writer (the
//! stream) and a single reader (the loop); each sample is an atomic, so a read that overlaps a write gives a sample of the
//! old or the new frame, never undefined behaviour.

use std::ffi::{c_int, c_void, CString};
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use calloop::channel::Sender;

use super::ffi::{self, Library, PwBuffer, SpaChunk, SpaData, StreamEvents};
use super::pod;
use super::spectrum::{self, FRAME, RATE};

/// The name of the stream (its `node.name`).
pub const NODE_NAME: &str = "kachel-spectrum";
/// Samples in the ring: about 0.7 s at 48 kHz, more than a frame and the time the loop may be late.
const RING: usize = 1 << 15;
/// Without a new sample for this long, the output gives no buffers (a suspended device): the values fall to zero.
const SILENT_AFTER: Duration = Duration::from_millis(200);
/// The longest step of a fall: a loop that was late does not let a value fall at once.
const LONGEST_STEP: f64 = 0.5;
/// The first pause after a refused start of the stream, doubled after each refusal up to `BACKOFF_MAX`.
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// The samples that the stream wrote, mono, as atomics: one writer (the realtime callback), one reader (the loop).
pub struct Ring {
    samples: Box<[AtomicU32]>,
    written: AtomicUsize,
}

impl Ring {
    fn new() -> Ring {
        Ring { samples: (0..RING).map(|_| AtomicU32::new(0)).collect(), written: AtomicUsize::new(0) }
    }

    /// The number of samples written so far.
    pub fn written(&self) -> usize {
        self.written.load(Ordering::Acquire)
    }

    /// Stores mono samples. Only the stream's realtime callback calls it, one call at a time.
    fn push(&self, frames: impl Iterator<Item = f32>) {
        let mut at = self.written.load(Ordering::Relaxed);
        for sample in frames {
            self.samples[at % RING].store(sample.to_bits(), Ordering::Relaxed);
            at += 1;
        }
        self.written.store(at, Ordering::Release);
    }

    /// The last `FRAME` samples, oldest first; zeros before that many were written.
    pub fn window(&self) -> Vec<f32> {
        let written = self.written();
        let mut out = vec![0.0; FRAME];
        let available = written.min(FRAME);
        for (i, slot) in out.iter_mut().enumerate().skip(FRAME - available) {
            let at = written - (FRAME - i);
            *slot = f32::from_bits(self.samples[at % RING].load(Ordering::Relaxed));
        }
        out
    }
}

/// What the callback reads: the ring, the stream (to dequeue and queue its buffers) and the two functions that do it.
struct CaptureData {
    ring: Ring,
    stream: AtomicPtr<c_void>,
    dequeue: ffi::StreamDequeue,
    queue: ffi::StreamQueue,
}

/// The realtime callback: takes the buffer, copies its samples as mono into the ring and gives the buffer back.
///
/// # Safety
/// Called by libpipewire with the `CaptureData` of its stream, which lives until the stream is destroyed.
unsafe extern "C" fn on_process(data: *mut c_void) {
    let data = &*(data as *const CaptureData);
    let stream = data.stream.load(Ordering::Acquire);
    if stream.is_null() {
        return;
    }
    let buffer: *mut PwBuffer = (data.dequeue)(stream);
    if buffer.is_null() {
        return;
    }
    let spa = (*buffer).buffer;
    if !spa.is_null() && (*spa).n_datas > 0 {
        let block: *const SpaData = (*spa).datas;
        let chunk: *const SpaChunk = (*block).chunk;
        if !chunk.is_null() && !(*block).data.is_null() {
            copy_mono(&*block, &*chunk, &data.ring);
        }
    }
    (data.queue)(stream, buffer);
}

/// Copies the valid samples of a block of interleaved 32-bit floats into the ring, as their mono mean.
///
/// # Safety
/// `block.data` points to `block.maxsize` bytes (or the chunk's offset and size) of memory of the stream.
unsafe fn copy_mono(block: &SpaData, chunk: &SpaChunk, ring: &Ring) {
    let stride = chunk.stride;
    if stride < 4 || stride % 4 != 0 {
        return;
    }
    // A buffer without a size is dropped: there is no memory to read its samples from.
    if block.maxsize == 0 {
        return;
    }
    let offset = chunk.offset as usize;
    let size = (chunk.size as usize).min((block.maxsize as usize).saturating_sub(offset));
    let bytes = std::slice::from_raw_parts((block.data as *const u8).add(offset), size);
    let channels = stride as usize / 4;
    let stride = stride as usize;
    let frames = bytes.len() / stride;
    ring.push((0..frames).map(|frame| {
        let base = frame * stride;
        let sum: f32 = (0..channels)
            .map(|c| {
                f32::from_le_bytes([
                    bytes[base + 4 * c],
                    bytes[base + 4 * c + 1],
                    bytes[base + 4 * c + 2],
                    bytes[base + 4 * c + 3],
                ])
            })
            .sum();
        sum / channels as f32
    }));
}

/// A stream of libpipewire that records the default output. Created and destroyed with the thread loop locked.
pub struct Capture {
    lib_destroy: ffi::StreamOp,
    lib_disconnect: ffi::StreamDisconnect,
    stream: *mut c_void,
    data: Box<CaptureData>,
    events: Box<StreamEvents>,
}

impl Capture {
    /// Creates and connects the stream on the loop of `thread_loop`; `None` when libpipewire refuses it.
    ///
    /// # Safety
    /// `thread_loop` is a started thread loop, and the caller holds its lock.
    pub unsafe fn start(lib: &Library, thread_loop: *mut c_void) -> Option<Capture> {
        let mut data = Box::new(CaptureData {
            ring: Ring::new(),
            stream: AtomicPtr::new(std::ptr::null_mut()),
            dequeue: lib.stream_dequeue_buffer,
            queue: lib.stream_queue_buffer,
        });
        let events = Box::new(StreamEvents {
            version: 2,
            destroy: std::ptr::null(),
            state_changed: std::ptr::null(),
            control_info: std::ptr::null(),
            io_changed: std::ptr::null(),
            param_changed: std::ptr::null(),
            add_buffer: std::ptr::null(),
            remove_buffer: std::ptr::null(),
            process: Some(on_process),
            drained: std::ptr::null(),
            command: std::ptr::null(),
            trigger_done: std::ptr::null(),
        });
        let name = CString::new(NODE_NAME).expect("no NUL in the name");
        // The properties: a capture of the monitor of the default sink, passive, so that it does not keep the device awake.
        let props_text = format!(
            "media.type=Audio media.category=Capture media.role=Music stream.capture.sink=true node.passive=true node.name={NODE_NAME}"
        );
        let props_text = CString::new(props_text).expect("no NUL in the properties");
        let props = (lib.properties_new_string)(props_text.as_ptr());
        let loop_ = (lib.thread_loop_get_loop)(thread_loop);
        let stream = (lib.stream_new_simple)(
            loop_,
            name.as_ptr(),
            props,
            &*events,
            &mut *data as *mut CaptureData as *mut c_void,
        );
        if stream.is_null() {
            return None;
        }
        data.stream.store(stream, Ordering::Release);
        // The format: 32-bit float, interleaved, at the rate of the frame. The channels are taken from the stride.
        let format = pod::build_object(
            pod::OBJECT_FORMAT,
            ffi::PARAM_ENUM_FORMAT,
            &[
                (ffi::FORMAT_MEDIA_TYPE, pod::build_id(ffi::MEDIA_TYPE_AUDIO)),
                (ffi::FORMAT_MEDIA_SUBTYPE, pod::build_id(ffi::MEDIA_SUBTYPE_RAW)),
                (ffi::FORMAT_AUDIO_FORMAT, pod::build_id(ffi::AUDIO_FORMAT_F32_LE)),
                (ffi::FORMAT_AUDIO_RATE, pod::build_int(RATE as i32)),
            ],
        );
        let mut params: [*const ffi::SpaPod; 1] = [format.as_ptr().cast()];
        let connected = (lib.stream_connect)(
            stream,
            ffi::DIRECTION_INPUT,
            ffi::ID_ANY,
            ffi::STREAM_FLAGS_CAPTURE,
            params.as_mut_ptr(),
            1,
        );
        if connected < 0 {
            (lib.stream_destroy)(stream);
            return None;
        }
        Some(Capture { lib_destroy: lib.stream_destroy, lib_disconnect: lib.stream_disconnect, stream, data, events })
    }

    /// The ring that the stream writes.
    pub fn ring(&self) -> &Ring {
        &self.data.ring
    }

    /// Disconnects and destroys the stream; the callback does not run after it.
    ///
    /// `pw_stream_destroy` takes the lock of the data loop (`pw_loop_locked` in PipeWire 1.6.0, `impl-node.c`), and the
    /// callback is called out of the stream object that is freed there: so the stream is destroyed with the loop locked by
    /// the caller only once its callback cannot run any more.
    ///
    /// # Safety
    /// The thread loop is locked; the stream is not used after this.
    pub unsafe fn stop(self) {
        self.data.stream.store(std::ptr::null_mut(), Ordering::Release);
        (self.lib_disconnect)(self.stream);
        (self.lib_destroy)(self.stream);
        drop(self.events);
    }
}

/// A reader of the spectrum: a cell of a program, with its bands and its rate.
struct Reader {
    key: u64,
    bands: usize,
    rate: u32,
    sender: Sender<SpectrumFrame>,
    values: Vec<f64>,
    sent: Vec<f64>,
    due: Instant,
    last: Option<Instant>,
}

/// The values of one reader, sent to the event loop with the key that `spectrum_listen` gave.
#[derive(Debug, Clone, PartialEq)]
pub struct SpectrumFrame {
    pub key: u64,
    pub values: Vec<f64>,
}

/// The readers of the spectrum, shared with the owner that adds and removes them.
#[derive(Default)]
pub struct Readers {
    list: Vec<Reader>,
    next_key: u64,
}

impl Readers {
    /// Adds a reader and returns its key; its first values come within one period.
    pub fn add(&mut self, bands: usize, rate: u32, sender: Sender<SpectrumFrame>) -> u64 {
        self.next_key += 1;
        let key = self.next_key;
        self.list.push(Reader {
            key,
            bands,
            rate,
            sender,
            values: vec![0.0; bands],
            sent: Vec::new(),
            due: Instant::now(),
            last: None,
        });
        key
    }

    /// Removes the reader `key`, if it is there.
    pub fn remove(&mut self, key: u64) {
        self.list.retain(|r| r.key != key);
    }
}

/// The loop's side of the spectrum: the stream while readers exist and the connection is up.
#[derive(Default)]
pub struct Spectrum {
    capture: Option<Capture>,
    written: usize,
    changed_at: Option<Instant>,
    /// The next try of a refused start, and the pause that the next refusal takes.
    retry_at: Option<Instant>,
    backoff: Option<Duration>,
}

impl Spectrum {
    /// Ends the stream, if there is one.
    ///
    /// # Safety
    /// The thread loop is locked by the caller.
    pub unsafe fn stop(&mut self) {
        if let Some(capture) = self.capture.take() {
            capture.stop();
        }
    }

    /// Starts or stops the stream as the readers and the connection ask, computes the values that are due and sends them.
    /// Returns the time until the next value is due, or `None` when nothing is wanted.
    ///
    /// # Safety
    /// The thread loop is locked by the caller; `lib` and `thread_loop` are the ones of the thread.
    pub unsafe fn tick(
        &mut self,
        lib: &Library,
        thread_loop: *mut c_void,
        readers: &Mutex<Readers>,
        connected: bool,
        now: Instant,
    ) -> Option<Duration> {
        let mut readers = readers.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // A new connection starts the tries again at once; without one nothing is tried and nothing wakes the loop.
        if !connected {
            self.retry_at = None;
            self.backoff = None;
        }
        let wanted = !readers.list.is_empty() && connected;
        if !wanted {
            if let Some(capture) = self.capture.take() {
                capture.stop();
            }
            self.changed_at = None;
            self.written = 0;
        } else if self.capture.is_none() && self.retry_at.is_none_or(|at| now >= at) {
            match Capture::start(lib, thread_loop) {
                Some(capture) => {
                    self.capture = Some(capture);
                    self.written = 0;
                    self.changed_at = None;
                    self.retry_at = None;
                    self.backoff = None;
                }
                None => {
                    // A refused start is tried again after a pause, the pause doubled each time (1 s, 2 s, ... 30 s).
                    let pause = self.backoff.unwrap_or(BACKOFF_MIN);
                    self.retry_at = Some(now + pause);
                    self.backoff = Some((pause * 2).min(BACKOFF_MAX));
                }
            }
        }
        if let Some(capture) = &self.capture {
            let written = capture.ring().written();
            if written != self.written {
                self.written = written;
                self.changed_at = Some(now);
            }
        }
        let audible = self.changed_at.is_some_and(|at| now.duration_since(at) < SILENT_AFTER);
        let window = match (&self.capture, audible) {
            (Some(capture), true) => Some(capture.ring().window()),
            _ => None,
        };
        let mut next: Option<Instant> = None;
        readers.list.retain_mut(|reader| {
            if reader.due > now {
                next = Some(next.map_or(reader.due, |n| n.min(reader.due)));
                return true;
            }
            let step = reader.last.map_or(0.0, |last| now.duration_since(last).as_secs_f64().min(LONGEST_STEP));
            reader.last = Some(now);
            let target = match &window {
                Some(samples) if samples.iter().any(|s| *s != 0.0) => spectrum::band_values(samples, reader.bands),
                _ => vec![0.0; reader.bands],
            };
            for (value, goal) in reader.values.iter_mut().zip(target) {
                *value = spectrum::fall(*value, goal, step);
            }
            let rest = reader.values.iter().all(|v| *v == 0.0) && reader.sent.iter().all(|v| *v == 0.0);
            let changed = reader.sent != reader.values;
            if changed
                && !rest
                && reader.sender.send(SpectrumFrame { key: reader.key, values: reader.values.clone() }).is_err()
            {
                return false;
            }
            if changed {
                reader.sent = reader.values.clone();
            }
            reader.due = now + Duration::from_secs_f64(1.0 / f64::from(reader.rate));
            next = Some(next.map_or(reader.due, |n| n.min(reader.due)));
            true
        });
        // Without a stream and a connection, nothing is due: the loop waits for the connection (which wakes it).
        if readers.list.is_empty() || !wanted {
            return None;
        }
        if let Some(at) = self.retry_at.filter(|_| self.capture.is_none()) {
            next = Some(next.map_or(at, |due| due.min(at)));
        }
        Some(next.map_or(Duration::ZERO, |due| due.saturating_duration_since(now)))
    }
}

/// The time to wait for the next value, as `poll` takes it in milliseconds (-1 for no limit).
pub fn poll_millis(wait: Option<Duration>) -> c_int {
    match wait {
        Some(wait) => wait.as_millis().min(i32::MAX as u128) as c_int,
        None => -1,
    }
}
