//! The previews of the pictures of the history (ADR 0115, #292): one thread, one picture at a time, started with the first
//! picture. The entry is listed at once without its preview, and the preview is sent back to the event loop when it is made.
//! The thread ends with the run: its jobs come from the service, and its answers go to the loop's channel.

use std::collections::BTreeSet;
use std::sync::{mpsc, Arc};

use calloop::channel::Sender;

use super::history::Preview;

/// A picture to preview: the id of its entry and its bytes.
struct Job {
    id: u64,
    bytes: Arc<[u8]>,
}

/// The previews that are still to come: the ids that wait, and the thread that makes them.
pub struct Previews {
    jobs: Option<mpsc::Sender<Job>>,
    done: Sender<(u64, Preview)>,
    waiting: BTreeSet<u64>,
}

impl Previews {
    /// No preview yet; the thread, when it starts, sends its answers to `done`.
    pub fn new(done: Sender<(u64, Preview)>) -> Previews {
        Previews { jobs: None, done, waiting: BTreeSet::new() }
    }

    /// Whether a preview is still to come: the loop waits for it, so that a headless run is stable.
    pub fn busy(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Whether the preview of the entry `id` is asked for and not yet answered.
    pub fn is_waiting(&self, id: u64) -> bool {
        self.waiting.contains(&id)
    }

    /// Asks for the preview of the picture `bytes` of the entry `id`. An id that waits already is not asked again.
    pub fn ask(&mut self, id: u64, bytes: Arc<[u8]>) {
        if !self.waiting.insert(id) {
            return;
        }
        let done = &self.done;
        let jobs = self.jobs.get_or_insert_with(|| start(done.clone()));
        // The thread ends only when this sender is dropped, with the run.
        let _ = jobs.send(Job { id, bytes });
    }

    /// The answer for `id` arrived: true when it was asked for (an answer of an older run is not).
    pub fn answered(&mut self, id: u64) -> bool {
        self.waiting.remove(&id)
    }
}

/// The thread of the previews: it makes one picture at a time and sends each answer to `done`.
fn start(done: Sender<(u64, Preview)>) -> mpsc::Sender<Job> {
    let (jobs, asked) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        for job in asked {
            // A defect in a decoder must not leave the program waiting: the picture is then broken.
            let made = std::panic::catch_unwind(|| {
                kachel_image::pixels::preview(&job.bytes, kachel_image::pixels::PREVIEW_SIDE)
            });
            let (value, width, height) = made.unwrap_or_else(|_| {
                let reason = "the picture cannot be decoded: a defect of Kachel";
                (kachel_image::pixels::broken(reason), 0, 0)
            });
            if done.send((job.id, Preview { value, width, height })).is_err() {
                return;
            }
        }
    });
    jobs
}
