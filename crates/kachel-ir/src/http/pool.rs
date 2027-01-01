//! The worker threads of `std/http` (ADR 0125, #342): at most `MAX_RUNNING` requests at once, and at most `MAX_PER_HOST` for
//! one host (name and port); the rest waits in order. A thread is made for a request that may run, and it ends when no
//! request may run, so no thread waits without a request. The loop never waits for them: an answer goes to the channel.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use calloop::channel::Sender;

use super::{Reply, Request};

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
    per_host: HashMap<String, usize>,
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
                let index = state
                    .queue
                    .iter()
                    .position(|job| per_host.get(&host_of(&job.request.url)).copied().unwrap_or(0) < MAX_PER_HOST);
                let Some(index) = index else {
                    return;
                };
                let job = state.queue.remove(index).expect("the position is in the queue");
                state.running += 1;
                *state.per_host.entry(host_of(&job.request.url)).or_insert(0) += 1;
                job
            };
            let pool = self.clone();
            thread::spawn(move || pool.run(job));
        }
    }

    fn run(&self, job: Job) {
        let host = host_of(&job.request.url);
        let reply = (self.runner)(&job.request, &job.cancel);
        // The answer of a request whose owner has ended is dropped by the loop, which no longer has its id.
        let _ = self.answers.send((job.id, reply));
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.running -= 1;
            if let Some(count) = state.per_host.get_mut(&host) {
                *count -= 1;
                if *count == 0 {
                    state.per_host.remove(&host);
                }
            }
        }
        self.pump();
    }
}

/// The host and port of an address, lower case: the key of the per-host limit.
pub fn host_of(url: &str) -> String {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("HTTPS://")).unwrap_or(url);
    rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Kind;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    fn request(url: &str) -> Request {
        Request { url: url.to_string(), headers: Vec::new(), time_ms: 1000, size: 1024 }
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
            let host = host_of(&req.url);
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
        // The requests of one host start in the order they were asked for.
        let started = watch.started.lock().unwrap().clone();
        for host in hosts {
            let numbers: Vec<usize> = started
                .iter()
                .filter(|url| url.contains(host))
                .map(|url| url.rsplit('/').next().unwrap().parse().unwrap())
                .collect();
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
}
