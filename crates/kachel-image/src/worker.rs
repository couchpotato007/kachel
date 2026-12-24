//! A worker (M7-12, ADR 0079): the tasks of a program or of the render side are made on one thread or a few (ADR 0091), and
//! the results are posted back in the order the tasks were asked for. The asking side does not wait; it takes the results later, and
//! the worker wakes the loop of the program when the loop waits for it. A thread is detached: it never holds up the
//! exit of the process, not even while a task is held up (a FIFO that nobody writes to). A task that panics is a failed
//! result, and the thread goes on with the next task.

use std::any::Any;
use std::collections::{BTreeMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use crate::{read_for, Need, Source};

/// One piece of work of a worker: `run` makes its output on the worker thread, and `failed` is the output of a task
/// whose `run` panicked, with the reason of the panic.
pub trait Task: Send + 'static {
    type Output: Send + 'static;
    fn run(&self) -> Self::Output;
    fn failed(&self, reason: String) -> Self::Output;
}

/// The loop that waits for a worker: the counter of its jobs in flight, which keeps it busy while it is not zero, and
/// the wake-up that a result calls.
#[derive(Clone)]
struct Loop {
    jobs: Arc<AtomicUsize>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// A task asked for, with the loop that waits for it, if one is connected.
struct Job<T> {
    task: T,
    loop_: Option<Loop>,
}

/// The tasks waiting, and whether the worker is to stop.
struct Queue<T> {
    jobs: VecDeque<Job<T>>,
    /// How many tasks the threads have taken: the number of the next one.
    taken: u64,
    closed: bool,
}

/// The results that wait for the result of an earlier task, by the number of their task, and the number that is posted next.
struct Order<O> {
    next: u64,
    held: BTreeMap<u64, (O, Option<Loop>)>,
}

/// What the asking side and the threads share: the queue, the condition that wakes a thread, and the order of the results.
struct Shared<T: Task> {
    queue: Mutex<Queue<T>>,
    ready: Condvar,
    order: Mutex<Order<T::Output>>,
}

/// A worker of tasks of `T`. A thread starts with a request that finds the others busy, up to the most the worker may have.
/// Dropping it stops each thread after the task it is making, and the tasks still queued are not made.
pub struct Worker<T: Task> {
    shared: Arc<Shared<T>>,
    loop_: Option<Loop>,
    /// The sender of the results, which each thread gets.
    posted: Sender<T::Output>,
    /// How many threads run, and how many may.
    threads: usize,
    most: usize,
    results: Receiver<T::Output>,
    /// The results that `wait_result` took from the channel, until `take_done` gives them out.
    stash: Vec<T::Output>,
    /// The tasks asked for whose result has not been received: queued, being made, or posted and not yet taken. Counted
    /// by this side only, so that `wait_result` blocks exactly while a result is still to come.
    outstanding: usize,
}

impl<T: Task> Default for Worker<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Task> Worker<T> {
    /// A worker of one thread, which does not run yet, and with no loop that waits for it.
    pub fn new() -> Worker<T> {
        Worker::with_threads(1)
    }

    /// A worker that makes up to `most` tasks at a time.
    pub fn with_threads(most: usize) -> Worker<T> {
        let shared = Shared {
            queue: Mutex::new(Queue { jobs: VecDeque::new(), taken: 0, closed: false }),
            ready: Condvar::new(),
            order: Mutex::new(Order { next: 0, held: BTreeMap::new() }),
        };
        let (posted, results) = mpsc::channel();
        Worker {
            shared: Arc::new(shared),
            loop_: None,
            posted,
            threads: 0,
            most,
            results,
            stash: Vec::new(),
            outstanding: 0,
        }
    }

    /// Connects the loop that waits for the worker: the tasks asked from now on count in `jobs` until their result is
    /// posted, and `wake` runs on the worker thread after each of them.
    pub fn connect(&mut self, jobs: Arc<AtomicUsize>, wake: Arc<dyn Fn() + Send + Sync>) {
        self.loop_ = Some(Loop { jobs, wake });
    }

    /// Asks for the output of `task`. It is begun after the tasks asked before it, and posted after them.
    pub fn request(&mut self, task: T) {
        if self.threads < self.most && self.threads <= self.outstanding {
            self.start();
        }
        let loop_ = self.loop_.clone();
        if let Some(loop_) = &loop_ {
            loop_.jobs.fetch_add(1, Ordering::SeqCst);
        }
        self.shared.queue.lock().expect("the queue of the worker").jobs.push_back(Job { task, loop_ });
        self.outstanding += 1;
        self.shared.ready.notify_one();
    }

    /// Drops the queued tasks that `keep` refuses. A task that is being made is not affected.
    pub fn retain(&mut self, keep: impl Fn(&T) -> bool) {
        let mut queue = self.shared.queue.lock().expect("the queue of the worker");
        let before = queue.jobs.len();
        let kept: VecDeque<Job<T>> = queue
            .jobs
            .drain(..)
            .filter(|job| {
                let keep = keep(&job.task);
                if !keep {
                    if let Some(loop_) = &job.loop_ {
                        loop_.jobs.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                keep
            })
            .collect();
        self.outstanding -= before - kept.len();
        queue.jobs = kept;
    }

    /// The results posted since the last call, in order.
    pub fn take_done(&mut self) -> Vec<T::Output> {
        let mut done = std::mem::take(&mut self.stash);
        let fresh: Vec<T::Output> = self.results.try_iter().collect();
        self.outstanding -= fresh.len();
        done.extend(fresh);
        done
    }

    /// Waits until a result is there, unless none is to come: the result stays for `take_done`. It blocks only while a
    /// result is outstanding, and the thread posts one result for each task it takes.
    pub fn wait_result(&mut self) {
        if !self.stash.is_empty() || self.outstanding == 0 {
            return;
        }
        match self.results.recv() {
            Ok(done) => {
                self.outstanding -= 1;
                self.stash.push(done);
            }
            Err(_) => panic!("the worker thread ended while a result was outstanding: a defect of Kachel"),
        }
    }

    /// Starts another thread.
    fn start(&mut self) {
        self.threads += 1;
        let posted = self.posted.clone();
        let shared = Arc::clone(&self.shared);
        thread::Builder::new().name("worker".into()).spawn(move || run(&shared, &posted)).expect("the worker starts");
    }
}

impl<T: Task> Drop for Worker<T> {
    /// The thread ends after the task it is making; the tasks still queued are not made. Nothing is waited for.
    fn drop(&mut self) {
        let mut queue = self.shared.queue.lock().expect("the queue of the worker");
        queue.closed = true;
        self.shared.ready.notify_all();
    }
}

/// The loop of a thread: the next task is made and its result posted once those of the tasks before it are, then the count of
/// its loop goes down and the loop is woken.
fn run<T: Task>(shared: &Shared<T>, posted: &Sender<T::Output>) {
    loop {
        let (number, job) = {
            let mut queue = shared.queue.lock().expect("the queue of the worker");
            loop {
                if queue.closed {
                    return;
                }
                if let Some(job) = queue.jobs.pop_front() {
                    queue.taken += 1;
                    break (queue.taken - 1, job);
                }
                queue = shared.ready.wait(queue).expect("the queue of the worker");
            }
        };
        let output = match catch_unwind(AssertUnwindSafe(|| job.task.run())) {
            Ok(output) => output,
            Err(payload) => job.task.failed(panic_reason(payload.as_ref())),
        };
        let mut order = shared.order.lock().expect("the results of the worker");
        order.held.insert(number, (output, job.loop_));
        while let Some((output, loop_)) = {
            let next = order.next;
            order.held.remove(&next)
        } {
            order.next += 1;
            // The result is posted before the count goes down, so that a loop that sees no job in flight has the result
            // too.
            let _ = posted.send(output);
            if let Some(loop_) = &loop_ {
                loop_.jobs.fetch_sub(1, Ordering::SeqCst);
                (loop_.wake)();
            }
        }
    }
}

/// The text of a panic's payload, for the reason of a failed task.
fn panic_reason(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        return (*text).to_string();
    }
    if let Some(text) = payload.downcast_ref::<String>() {
        return text.clone();
    }
    "a panic".to_string()
}

/// The result of one read: the path it was asked for, and the picture or the reason it cannot be used.
#[derive(Debug)]
pub struct Done {
    pub path: String,
    /// The number of the read (`ReadPath::number`).
    pub number: u64,
    pub result: Result<Source, String>,
}

/// A computed `Image` path read by the worker: relative to the project root, or absolute.
pub struct ReadPath {
    pub root: PathBuf,
    pub path: String,
    /// How large the picture is shown.
    pub need: Need,
    /// Tells this read from the others of its path.
    pub number: u64,
}

impl Task for ReadPath {
    type Output = Done;

    fn run(&self) -> Done {
        Done { path: self.path.clone(), number: self.number, result: read_for(&self.root, &self.path, self.need) }
    }

    fn failed(&self, _reason: String) -> Done {
        let result = Err("the file cannot be decoded: a defect of Kachel".to_string());
        Done { path: self.path.clone(), number: self.number, result }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::*;

    /// A directory of its own under the temporary directory, removed when the test ends.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("kachel-worker-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a directory");
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A PNG of one pixel of the given colour.
    fn png(rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().expect("header").write_image_data(&rgb).expect("data");
        out
    }

    /// A FIFO at `path`: reading it blocks until somebody opens it for writing.
    fn fifo(path: &std::path::Path) {
        let status = Command::new("mkfifo").arg(path).status().expect("mkfifo runs");
        assert!(status.success(), "mkfifo made {}", path.display());
    }

    /// Lets the worker read the FIFO at `path` to its end: the reader of the gate gets an empty file.
    fn release(path: &std::path::Path) {
        drop(std::fs::OpenOptions::new().write(true).open(path).expect("the gate opens for writing"));
    }

    /// Takes the results of the worker, waiting for `count` of them.
    fn results_of<T: Task>(worker: &mut Worker<T>, count: usize) -> Vec<T::Output> {
        let mut done = Vec::new();
        while done.len() < count {
            worker.wait_result();
            done.extend(worker.take_done());
        }
        assert_eq!(done.len(), count, "the results that came");
        done
    }

    /// Waits, up to ten seconds, until the loop's count of jobs in flight is zero: the count goes down after the result
    /// is posted, so a test that has taken the result waits for it.
    fn settled(jobs: &Arc<AtomicUsize>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while jobs.load(Ordering::SeqCst) != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// A worker of reads whose loop has the counter `jobs` and counts its wake-ups in `wakes`.
    fn reads(jobs: &Arc<AtomicUsize>, wakes: &Arc<AtomicUsize>) -> Worker<ReadPath> {
        let mut worker = Worker::new();
        let wakes = Arc::clone(wakes);
        worker.connect(
            Arc::clone(jobs),
            Arc::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            }),
        );
        worker
    }

    fn read_of(root: &std::path::Path, path: &str) -> ReadPath {
        ReadPath { root: root.to_path_buf(), path: path.to_string(), need: Need::WHOLE, number: 0 }
    }

    /// The file asked for is read on the worker: its picture is posted, the loop is woken once, and no job is in flight
    /// afterwards.
    #[test]
    fn a_requested_file_is_decoded_on_the_worker_and_the_loop_is_woken() {
        let dir = Dir::new("decode");
        std::fs::write(dir.0.join("made.png"), png([9, 8, 7])).expect("the file");
        let (jobs, wakes) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let mut worker = reads(&jobs, &wakes);
        worker.request(read_of(&dir.0, "made.png"));
        let done = results_of(&mut worker, 1);
        assert_eq!(done[0].path, "made.png");
        let Ok(Source::Raster(picture)) = &done[0].result else { panic!("a picture, got {:?}", done[0].result) };
        assert_eq!(picture.pixels, vec![9, 8, 7, 255]);
        // The wake-up comes after the count goes down: the test waits for it.
        let deadline = Instant::now() + Duration::from_secs(10);
        while wakes.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "one result, one wake-up");
        assert_eq!(jobs.load(Ordering::SeqCst), 0, "no job is in flight after its result");
    }

    /// A file that is missing is a result too: its reason is the one `read` gives.
    #[test]
    fn a_missing_file_is_a_failed_result_with_its_reason() {
        let dir = Dir::new("missing");
        let (jobs, wakes) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let mut worker = reads(&jobs, &wakes);
        worker.request(read_of(&dir.0, "gone.png"));
        let done = results_of(&mut worker, 1);
        assert_eq!(done[0].result.as_ref().unwrap_err(), "the file is missing");
        settled(&jobs);
        assert_eq!(jobs.load(Ordering::SeqCst), 0);
    }

    /// The jobs are read in the order they were asked for, one result each.
    #[test]
    fn the_jobs_are_read_in_the_order_they_were_asked_for() {
        let dir = Dir::new("order");
        for (name, rgb) in [("a.png", [1, 0, 0]), ("b.png", [0, 1, 0]), ("c.png", [0, 0, 1])] {
            std::fs::write(dir.0.join(name), png(rgb)).expect("the file");
        }
        let (jobs, wakes) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let mut worker = reads(&jobs, &wakes);
        for name in ["c.png", "a.png", "b.png"] {
            worker.request(read_of(&dir.0, name));
        }
        let paths: Vec<String> = results_of(&mut worker, 3).into_iter().map(|d| d.path).collect();
        assert_eq!(paths, ["c.png", "a.png", "b.png"]);
    }

    /// A queued job whose path is no longer kept is dropped: it is not read, and it is not counted any more. The job
    /// being read goes on, and its result is posted.
    #[test]
    fn queued_jobs_that_are_no_longer_kept_are_dropped() {
        let dir = Dir::new("retain");
        fifo(&dir.0.join("gate.png"));
        std::fs::write(dir.0.join("a.png"), png([1, 2, 3])).expect("the file");
        std::fs::write(dir.0.join("b.png"), png([4, 5, 6])).expect("the file");
        let (jobs, wakes) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let mut worker = reads(&jobs, &wakes);
        // The gate is read first and blocks the worker until it is released.
        worker.request(read_of(&dir.0, "gate.png"));
        worker.request(read_of(&dir.0, "a.png"));
        worker.request(read_of(&dir.0, "b.png"));
        worker.retain(|job| job.path != "b.png");
        assert_eq!(jobs.load(Ordering::SeqCst), 2, "the gate is read, and a.png waits");
        release(&dir.0.join("gate.png"));
        let paths: Vec<String> = results_of(&mut worker, 2).into_iter().map(|d| d.path).collect();
        assert_eq!(paths, ["gate.png", "a.png"], "b.png was dropped before it was read");
        settled(&jobs);
        assert_eq!(jobs.load(Ordering::SeqCst), 0);
    }

    /// Dropping the worker does not wait for a file that is held up: the drop returns at once, and the thread goes on
    /// reading until the file is released, then ends without posting anywhere.
    #[test]
    fn dropping_the_worker_does_not_wait_for_a_held_up_read() {
        let dir = Dir::new("held");
        fifo(&dir.0.join("hold.png"));
        let (jobs, wakes) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let mut worker = reads(&jobs, &wakes);
        worker.request(read_of(&dir.0, "hold.png"));
        // Give the worker the time to start reading the FIFO.
        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        drop(worker);
        assert!(started.elapsed() < Duration::from_secs(2), "the drop waited for the read");
        release(&dir.0.join("hold.png"));
        // The thread ends after the read; the wake-up of the loop it would give is harmless with no loop.
        let deadline = Instant::now() + Duration::from_secs(10);
        while jobs.load(Ordering::SeqCst) != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(jobs.load(Ordering::SeqCst), 0, "the held-up read ends");
    }

    /// A task of the tests: it panics when it is asked to, and otherwise posts its name.
    struct Flaky {
        name: &'static str,
        panics: bool,
    }

    impl Task for Flaky {
        type Output = String;

        fn run(&self) -> String {
            if self.panics {
                panic!("the task {} is a defect", self.name);
            }
            self.name.to_string()
        }

        fn failed(&self, reason: String) -> String {
            format!("{} failed: {reason}", self.name)
        }
    }

    /// A worker of several threads reads beside a file that is held up, and posts in the order of the requests.
    #[test]
    fn several_threads_read_at_a_time_and_post_in_order() {
        let dir = Dir::new("threads");
        fifo(&dir.0.join("gate.png"));
        std::fs::write(dir.0.join("a.png"), png([1, 2, 3])).expect("the file");
        let mut worker: Worker<ReadPath> = Worker::with_threads(2);
        for name in ["gate.png", "a.png", "a.png"] {
            worker.request(read_of(&dir.0, name));
        }
        // The second thread reads both files while the first is held up.
        let deadline = Instant::now() + Duration::from_secs(10);
        while worker.shared.order.lock().expect("the results").held.len() < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(worker.shared.order.lock().expect("the results").held.len(), 2, "both wait for the gate");
        assert!(worker.take_done().is_empty(), "nothing is posted before the first");
        release(&dir.0.join("gate.png"));
        let paths: Vec<String> = results_of(&mut worker, 3).into_iter().map(|d| d.path).collect();
        assert_eq!(paths, ["gate.png", "a.png", "a.png"]);
        assert_eq!(worker.threads, 2);
    }

    /// A panic in a task is a failed result, with the reason of the panic, and the thread goes on with the next task
    /// (it used to end, and the surface drew forever).
    #[test]
    fn a_panicking_task_is_a_failed_result_and_the_thread_goes_on() {
        let mut worker: Worker<Flaky> = Worker::new();
        worker.request(Flaky { name: "first", panics: true });
        worker.request(Flaky { name: "second", panics: false });
        let done = results_of(&mut worker, 2);
        assert_eq!(done[0], "first failed: the task first is a defect");
        assert_eq!(done[1], "second");
    }
}
