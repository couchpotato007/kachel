//! The worker threads of `std/http` (ADR 0125, #342): at most `MAX_RUNNING` requests at once, and at most `MAX_PER_HOST` for
//! one host (name and port); the rest waits in order. A thread is made for a request that may run, and it ends when no
//! request may run, so no thread waits without a request. The loop never waits for them: an answer goes to the channel.

use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use calloop::channel::Sender;

use super::{Kind, Reply, Request};

/// The most requests that run at once.
pub const MAX_RUNNING: usize = 4;
/// The most requests that run at once for one host.
pub const MAX_PER_HOST: usize = 2;

/// Runs one request: the answer of the client, as a `Reply`. It looks at `cancel` while it runs.
pub type Runner = Arc<dyn Fn(&Request, &AtomicBool) -> Reply + Send + Sync>;

/// A request that waits for a thread: its id (the answer carries it), the request, and the flag of its owner's end.
pub struct Job {
    pub id: u64,
    pub request: Request,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    queue: VecDeque<Job>,
    running: usize,
    /// The ids of the requests that run now (the inspector shows them as running).
    running_ids: HashSet<u64>,
    per_host: HashMap<String, usize>,
    /// The ids in the order the pool started them (tests look at it: thread start order is not the order of the pool).
    #[cfg(test)]
    dispatched: Vec<u64>,
}

/// The pool of the requests. Cloning it shares the queue.
#[derive(Clone)]
pub struct Pool {
    state: Arc<Mutex<State>>,
    answers: Sender<(u64, Reply)>,
    runner: Runner,
}

impl Pool {
    pub fn new(answers: Sender<(u64, Reply)>, runner: Runner) -> Pool {
        Pool { state: Arc::new(Mutex::new(State::default())), answers, runner }
    }

    #[cfg(test)]
    pub(super) fn set_runner(&mut self, runner: Runner) {
        self.runner = runner;
    }

    /// The ids of the requests in the order the pool started them (tests: the order of the pool, not of the threads).
    #[cfg(test)]
    fn dispatched(&self) -> Vec<u64> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).dispatched.clone()
    }

    /// Whether the request `id` runs on a thread now (not waiting in the queue).
    pub fn is_running(&self, id: u64) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).running_ids.contains(&id)
    }

    /// Queues a request and starts what may run now.
    pub fn submit(&self, job: Job) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).queue.push_back(job);
        self.pump();
    }

    /// Starts the first waiting requests that may run, each on its own thread, while there are free slots.
    fn pump(&self) {
        loop {
            let job = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.queue.retain(|job| !job.cancel.load(Ordering::Relaxed));
                if state.running >= MAX_RUNNING {
                    return;
                }
                let per_host = &state.per_host;
                let index = state.queue.iter().position(|job| {
                    per_host.get(&kachel_http::host_and_port(&job.request.url)).copied().unwrap_or(0) < MAX_PER_HOST
                });
                let Some(index) = index else {
                    return;
                };
                let job = state.queue.remove(index).expect("the position is in the queue");
                state.running += 1;
                state.running_ids.insert(job.id);
                #[cfg(test)]
                state.dispatched.push(job.id);
                *state.per_host.entry(kachel_http::host_and_port(&job.request.url)).or_insert(0) += 1;
                job
            };
            let pool = self.clone();
            thread::spawn(move || pool.run(job));
        }
    }

    fn run(&self, job: Job) {
        // The slot comes back when the guard ends, also when the runner panics: the request is answered, and the next may run.
        let slot = Slot { pool: self.clone(), id: job.id, host: kachel_http::host_and_port(&job.request.url) };
        let reply = match catch_unwind(AssertUnwindSafe(|| (self.runner)(&job.request, &job.cancel))) {
            Ok(reply) => reply,
            Err(_) => Reply::failed(Kind::NoConnection),
        };
        // The answer of a request whose owner has ended is dropped by the loop, which no longer has its id.
        let _ = self.answers.send((job.id, reply));
        drop(slot);
    }
}

/// A slot of the pool, given back on drop: the running count and the host's count go down, and the waiting requests may run.
struct Slot {
    pool: Pool,
    id: u64,
    host: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        {
            let mut state = self.pool.state.lock().unwrap_or_else(|e| e.into_inner());
            state.running -= 1;
            state.running_ids.remove(&self.id);
            if let Some(count) = state.per_host.get_mut(&self.host) {
                *count -= 1;
                if *count == 0 {
                    state.per_host.remove(&self.host);
                }
            }
        }
        self.pool.pump();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Kind;
    use kachel_http::Method;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    fn request(url: &str) -> Request {
        Request {
            method: Method::Get,
            method_known: true,
            url: url.to_string(),
            headers: Vec::new(),
            body: None,
            time_ms: 1000,
            size: 1024,
        }
    }

    /// A pool whose runner records the requests in the air: their most at once, per host too, and the order of their starts.
    struct Watch {
        running: AtomicUsize,
        peak: AtomicUsize,
        per_host: Mutex<HashMap<String, usize>>,
        peak_per_host: Mutex<HashMap<String, usize>>,
        started: Mutex<Vec<String>>,
        done: AtomicUsize,
    }

    fn watched_pool(watch: Arc<Watch>) -> Pool {
        let runner: Runner = Arc::new(move |req: &Request, cancel: &AtomicBool| {
            let host = kachel_http::host_and_port(&req.url);
            watch.started.lock().unwrap().push(req.url.clone());
            let now = watch.running.fetch_add(1, Ordering::SeqCst) + 1;
            watch.peak.fetch_max(now, Ordering::SeqCst);
            let count = {
                let mut map = watch.per_host.lock().unwrap();
                let count = map.entry(host.clone()).or_insert(0);
                *count += 1;
                *count
            };
            {
                let mut peaks = watch.peak_per_host.lock().unwrap();
                let peak = peaks.entry(host.clone()).or_insert(0);
                *peak = (*peak).max(count);
            }
            thread::sleep(Duration::from_millis(30));
            let _ = cancel.load(Ordering::Relaxed);
            *watch.per_host.lock().unwrap().get_mut(&host).unwrap() -= 1;
            watch.running.fetch_sub(1, Ordering::SeqCst);
            watch.done.fetch_add(1, Ordering::SeqCst);
            Reply::failed(Kind::NoConnection)
        });
        let (tx, _rx) = calloop::channel::channel();
        Pool::new(tx, runner)
    }

    fn wait_for(watch: &Watch, count: usize) {
        let until = Instant::now() + Duration::from_secs(20);
        while watch.done.load(Ordering::SeqCst) < count && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn at_most_four_at_once_and_two_per_host_in_order() {
        let watch = Arc::new(Watch {
            running: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            per_host: Mutex::new(HashMap::new()),
            peak_per_host: Mutex::new(HashMap::new()),
            started: Mutex::new(Vec::new()),
            done: AtomicUsize::new(0),
        });
        let pool = watched_pool(Arc::clone(&watch));
        let hosts = ["a.test", "b.test", "c.test"];
        for n in 0..12 {
            let host = hosts[n % 3];
            pool.submit(Job {
                id: n as u64,
                request: request(&format!("https://{host}/{n}")),
                cancel: Arc::new(AtomicBool::new(false)),
            });
        }
        wait_for(&watch, 12);
        assert_eq!(watch.done.load(Ordering::SeqCst), 12, "every request is answered");
        assert!(watch.peak.load(Ordering::SeqCst) <= MAX_RUNNING, "at most four at once");
        assert_eq!(
            *watch.peak_per_host.lock().unwrap().values().max().unwrap(),
            MAX_PER_HOST,
            "two for one host, no more"
        );
        // The requests of one host are started in the order they were asked for.
        let dispatched = pool.dispatched();
        for host in hosts {
            let numbers: Vec<usize> =
                dispatched.iter().map(|id| *id as usize).filter(|n| hosts[n % 3] == host).collect();
            let mut sorted = numbers.clone();
            sorted.sort_unstable();
            assert_eq!(numbers, sorted, "the requests of {host} start in order");
        }
    }

    #[test]
    fn a_cancelled_request_never_runs() {
        let watch = Arc::new(Watch {
            running: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            per_host: Mutex::new(HashMap::new()),
            peak_per_host: Mutex::new(HashMap::new()),
            started: Mutex::new(Vec::new()),
            done: AtomicUsize::new(0),
        });
        let pool = watched_pool(Arc::clone(&watch));
        let cancelled = Arc::new(AtomicBool::new(true));
        pool.submit(Job { id: 1, request: request("https://gone.test/1"), cancel: cancelled });
        pool.submit(Job { id: 2, request: request("https://gone.test/2"), cancel: Arc::new(AtomicBool::new(false)) });
        wait_for(&watch, 1);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(*watch.started.lock().unwrap(), vec!["https://gone.test/2".to_string()]);
    }

    /// The answers that the channel got, until `want` of them came (or 20 s went by).
    fn answers(rx: calloop::channel::Channel<(u64, Reply)>, want: usize) -> Vec<(u64, Reply)> {
        let mut event_loop: calloop::EventLoop<Vec<(u64, Reply)>> = calloop::EventLoop::try_new().expect("a loop");
        event_loop
            .handle()
            .insert_source(rx, |event, _, got: &mut Vec<(u64, Reply)>| {
                if let calloop::channel::Event::Msg(answer) = event {
                    got.push(answer);
                }
            })
            .expect("the loop takes the channel");
        let mut got = Vec::new();
        let until = Instant::now() + Duration::from_secs(20);
        while got.len() < want && Instant::now() < until {
            event_loop.dispatch(Some(Duration::from_millis(20)), &mut got).expect("the loop runs");
        }
        got
    }

    /// A runner that panics does not keep its slot or its host's count: the request is answered `NoConnection`, and the
    /// next request runs.
    #[test]
    fn a_panicking_request_gives_its_slot_back_and_is_answered() {
        let runner: Runner = Arc::new(|req: &Request, _: &AtomicBool| {
            if req.url.contains("boom") {
                panic!("the runner broke");
            }
            Reply::failed(Kind::TimedOut)
        });
        let (tx, rx) = calloop::channel::channel();
        let pool = Pool::new(tx, runner);
        pool.submit(Job { id: 1, request: request("https://boom.test/"), cancel: Arc::new(AtomicBool::new(false)) });
        pool.submit(Job { id: 2, request: request("https://ok.test/"), cancel: Arc::new(AtomicBool::new(false)) });
        let got = answers(rx, 2);
        assert_eq!(got.len(), 2, "both requests are answered");
        let code = |id: u64| got.iter().find(|(i, _)| *i == id).map(|(_, r)| r.code);
        assert_eq!(code(1), Some(Kind::NoConnection as i64), "the panic is answered as no connection");
        assert_eq!(code(2), Some(Kind::TimedOut as i64));
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let state = pool.state.lock().unwrap();
            if state.running == 0 && state.per_host.is_empty() {
                break;
            }
            drop(state);
            assert!(Instant::now() < until, "the slot and the host count are given back");
            thread::sleep(Duration::from_millis(5));
        }
    }
}
