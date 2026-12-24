//! The colors of pictures for `kachel/material` (ADR 0092): a picture is read and its color is chosen on a thread
//! beside the program, one picture at a time.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use calloop::channel::Sender;
use kachel_diag::Span;
use kachel_rt::Owned;

use crate::signal::NodeId;

/// No side of the copy that the color is chosen from is longer: Google's library advises a small one as well.
const SIDE: u32 = 128;

/// The color of a picture (None if it has no usable one), or why the picture cannot be used.
pub(crate) type Outcome = Result<Option<[u8; 3]>, String>;

/// Who waits for a color.
pub(crate) enum Waiting {
    /// `material.from_picture`: the cell of the source.
    Source(NodeId),
    /// `material.load_picture`: the callback, called at `span`.
    Action { callback: Owned, span: Span },
}

struct Job {
    id: u64,
    file: PathBuf,
    /// Set when nobody waits any more: the picture is not read then.
    gone: Arc<AtomicBool>,
}

struct Open {
    waiting: Waiting,
    gone: Arc<AtomicBool>,
}

/// The pictures whose color is asked for, and the thread that reads them. It starts with the first one and ends with
/// the run.
pub(crate) struct Pictures {
    open: std::collections::BTreeMap<u64, Open>,
    next: u64,
    done: Sender<(u64, Outcome)>,
    jobs: Option<mpsc::Sender<Job>>,
}

impl Pictures {
    pub(crate) fn new(done: Sender<(u64, Outcome)>) -> Pictures {
        Pictures { open: Default::default(), next: 0, done, jobs: None }
    }

    /// Whether a color is still to come.
    pub(crate) fn busy(&self) -> bool {
        !self.open.is_empty()
    }

    /// Asks for the color of the picture in `file`.
    pub(crate) fn ask(&mut self, file: PathBuf, waiting: Waiting) {
        let (id, gone) = (self.next, Arc::new(AtomicBool::new(false)));
        self.next += 1;
        self.open.insert(id, Open { waiting, gone: Arc::clone(&gone) });
        let done = &self.done;
        let jobs = self.jobs.get_or_insert_with(|| start(done.clone()));
        // The thread ends only when this sender is dropped.
        let _ = jobs.send(Job { id, file, gone });
    }

    /// Who waited for the answer `id`; None when its source was released meanwhile.
    pub(crate) fn answered(&mut self, id: u64) -> Option<Waiting> {
        self.open.remove(&id).map(|open| open.waiting)
    }

    /// The sources of `cells` are released: nothing waits for their colors any more.
    pub(crate) fn release(&mut self, cells: &[NodeId]) {
        self.open.retain(|_, open| {
            let gone = matches!(&open.waiting, Waiting::Source(cell) if cells.contains(cell));
            open.gone.store(gone, Ordering::Relaxed);
            !gone
        });
    }
}

fn start(done: Sender<(u64, Outcome)>) -> mpsc::Sender<Job> {
    let (jobs, asked) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        for job in asked {
            if job.gone.load(Ordering::Relaxed) {
                continue;
            }
            // A defect in a decoder must not leave the program waiting.
            let color = std::panic::catch_unwind(|| color_of(&job.file));
            let color = color.unwrap_or_else(|_| Err("the file cannot be decoded: a defect of Kachel".to_string()));
            if done.send((job.id, color)).is_err() {
                return;
            }
        }
    });
    jobs
}

fn color_of(file: &std::path::Path) -> Outcome {
    let pixels = kachel_image::read_small(file, SIDE)?;
    Ok(kachel_rt::natives::material::color_of_picture(&pixels))
}
