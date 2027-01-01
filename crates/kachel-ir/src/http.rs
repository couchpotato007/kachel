//! `std/http` (ADR 0125, #342): the requests of the program. One request has one answer, which its callback gets as a
//! handler. Here the answers come from `--fake http=FILE` (`http/fake.rs`); without a fake, every request has no
//! connection, at once. The client (`kachel-http`) and its worker threads are not connected yet.

mod fake;
mod pool;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use calloop::channel::Sender;
use kachel_diag::Span;
use kachel_rt::{array_new, array_words, str_get, str_new, type_info, Owned};
use kachel_sema::Ty;

pub use fake::{parse_fake_http, FakeHttp};
pub use pool::{Job, Pool, Runner, MAX_PER_HOST, MAX_RUNNING};

use crate::event::{Action, Sched};
use crate::words;

/// The longest time of a request, in ms: a larger limit is cut to it.
pub const MAX_TIME_MS: i64 = 60_000;
/// The largest body, in bytes: a larger limit is cut to it.
pub const MAX_SIZE: i64 = 16 << 20;

/// Why a request has no answer: the codes of `Kind` in `std/http`, in their order (1 to 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Invalid = 1,
    NotAllowed = 2,
    NoConnection = 3,
    NotTrusted = 4,
    TimedOut = 5,
    TooLarge = 6,
    NotText = 7,
}

impl Kind {
    /// The text of the problem, one line, with no header value and no query.
    pub fn text(self) -> &'static str {
        match self {
            Kind::Invalid => "invalid request",
            Kind::NotAllowed => "not allowed: only https, at most three redirects",
            Kind::NoConnection => "no connection",
            Kind::NotTrusted => "certificate not trusted",
            Kind::TimedOut => "timed out",
            Kind::TooLarge => "too large",
            Kind::NotText => "the body is not UTF-8",
        }
    }
}

/// A request of the program, its limits cut to the most (`MAX_TIME_MS`, `MAX_SIZE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub time_ms: i64,
    pub size: i64,
}

/// The answer of a request as the callback gets it: `code` is 0 for an answer (`Ok`), else the code of its `Kind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub code: i64,
    pub status: i64,
    pub names: Vec<String>,
    pub values: Vec<String>,
    pub body: String,
    pub text: String,
}

impl Reply {
    /// A problem, with its code and text.
    pub fn failed(kind: Kind) -> Reply {
        Reply {
            code: kind as i64,
            status: 0,
            names: Vec::new(),
            values: Vec::new(),
            body: String::new(),
            text: kind.text().to_string(),
        }
    }

    /// The arguments of the callback, in the order of its type `fn(int, int, [string], [string], string, string)`.
    pub fn args(&self) -> Vec<Owned> {
        vec![
            words::owned_int(self.code),
            words::owned_int(self.status),
            strings(&self.names),
            strings(&self.values),
            words::owned_str(&self.body),
            words::owned_str(&self.text),
        ]
    }
}

fn strings(items: &[String]) -> Owned {
    let ty = Ty::Array(Box::new(Ty::Str));
    let words: Vec<u64> = items.iter().map(|s| str_new(s)).collect();
    Owned::new(vec![array_new(Ty::Str, vec![true], words.len(), words)], type_info(&ty))
}

/// The request of the arguments of `get_raw`: the address, the header names and values, the time and the size.
pub fn request_of(args: &[Owned]) -> Request {
    let [url, names, values, time, size, _callback] = args else {
        unreachable!("get_raw has six arguments");
    };
    // SAFETY: each word is the one of its argument type (the signature of `get_raw`), a live object while `args` lives.
    let strings =
        |p: u64| -> Vec<String> { unsafe { array_words(p).iter().map(|&s| str_get(s).to_string()).collect() } };
    let names = strings(names.words()[0]);
    let values = strings(values.words()[0]);
    Request {
        url: words::text_of(url).unwrap_or_default().to_string(),
        headers: names.into_iter().zip(values).collect(),
        time_ms: (time.words()[0] as i64).clamp(0, MAX_TIME_MS),
        size: (size.words()[0] as i64).clamp(0, MAX_SIZE),
    }
}

/// Checks the address and the headers before anything is sent: `https` only, and valid names and values.
pub fn check(req: &Request) -> Result<(), Kind> {
    let rest = match req.url.strip_prefix("https://") {
        Some(rest) => rest,
        None if req.url.starts_with("http://") => return Err(Kind::NotAllowed),
        None => return Err(Kind::Invalid),
    };
    if rest.is_empty() || rest.starts_with('/') || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Kind::Invalid);
    }
    for (name, value) in &req.headers {
        let token =
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
        if !token || value.contains(['\r', '\n', '\0']) {
            return Err(Kind::Invalid);
        }
    }
    Ok(())
}

/// The address of a request as it may be written in a log or a problem: `https://host/path?...`, never the query.
pub fn shown(url: &str) -> String {
    match url.split_once('?') {
        Some((rest, _)) => format!("{rest}?..."),
        None => url.to_string(),
    }
}

/// The service of `std/http`: the requests that wait for their answer, the fake that answers, if the run has one, and the
/// pool of the real client (`real`: a run that may reach the internet).
pub struct Service {
    fake: Option<FakeHttp>,
    real: bool,
    pool: Pool,
    requests: HashMap<u64, Pending>,
    next: u64,
}

/// A request that waits for its answer: its owner (the scope that asked), its callback, where it was called, and the flag
/// that tells the client to give up.
struct Pending {
    owner: usize,
    callback: Owned,
    span: Span,
    cancel: Arc<AtomicBool>,
}

/// What happens to a request that is not refused: the fake answers it after a time, or the pool asks the network.
enum Plan {
    Answer(Reply, i64),
    Pool,
}

impl Service {
    /// The service with its pool: the answers of the threads go to `answers`, made by `runner`.
    pub fn new(answers: Sender<(u64, Reply)>, runner: Runner) -> Service {
        Service { fake: None, real: false, pool: Pool::new(answers, runner), requests: HashMap::new(), next: 0 }
    }

    /// Sets the fake of the run (`--fake http=FILE`).
    pub fn set_fake(&mut self, fake: Option<FakeHttp>) {
        self.fake = fake;
    }

    /// The fake, which a hot reload hands to the next generation.
    pub fn take_fake(&mut self) -> Option<FakeHttp> {
        self.fake.take()
    }

    /// Whether the run may reach the internet: without a fake, a real run asks the network, and a headless one has no connection.
    pub fn set_real(&mut self, real: bool) {
        self.real = real;
    }

    pub fn is_real(&self) -> bool {
        self.real
    }

    /// The number of requests that wait for their answer (the loop waits for them, as for a process).
    pub fn open_count(&self) -> usize {
        self.requests.len()
    }

    fn plan(&mut self, req: &Request) -> Plan {
        if let Err(kind) = check(req) {
            return Plan::Answer(Reply::failed(kind), 0);
        }
        if let Some(fake) = &mut self.fake {
            let (reply, after) = fake.answer(req);
            return Plan::Answer(reply, after);
        }
        if self.real {
            Plan::Pool
        } else {
            Plan::Answer(Reply::failed(Kind::NoConnection), 0)
        }
    }

    /// Ends the requests that `gone` selects: their callbacks are dropped, and their flags are set, so that the client gives
    /// up at its next step. An answer that comes later has no request and calls nothing.
    pub fn release_where(&mut self, gone: impl Fn(usize) -> bool) {
        self.requests.retain(|_, pending| {
            if gone(pending.owner) {
                pending.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                false
            } else {
                true
            }
        });
    }
}

impl Sched {
    /// The action of `get`: registers the request of `owner`, and has it answered (by the fake, by the pool, or refused).
    pub(crate) fn http_get(&mut self, request: Request, callback: Owned, span: Span, owner: usize) {
        let id = self.http.next;
        self.http.next += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.http.requests.insert(id, Pending { owner, callback, span, cancel: Arc::clone(&cancel) });
        match self.http.plan(&request) {
            Plan::Answer(reply, after) => {
                self.schedule(after, Action::HttpAnswer { id, reply });
            }
            Plan::Pool => self.http.pool.submit(Job { id, request, cancel }),
        }
    }

    /// An answer of a request comes now: its callback runs as a handler, unless the request has ended.
    pub(crate) fn http_answer(&mut self, id: u64, reply: Reply) {
        let Some(pending) = self.http.requests.remove(&id) else {
            return;
        };
        self.schedule(
            0,
            Action::Reply { callback: pending.callback, args: reply.args(), span: pending.span, lent: None },
        );
    }
}

/// The client of the run: `kachel-http` with its defaults (the web roots), a request within its limits, cancelled by its flag.
pub fn real_runner() -> Runner {
    Arc::new(|request: &Request, cancel: &AtomicBool| {
        let limits = kachel_http::Limits::clamped(Duration::from_millis(request.time_ms as u64), request.size as u64);
        match kachel_http::get_until(&request.url, &request.headers, limits, &kachel_http::Config::default(), cancel) {
            Ok(response) => match String::from_utf8(response.body) {
                Ok(body) => {
                    let (names, values) = response.headers.into_iter().unzip();
                    Reply { code: 0, status: i64::from(response.status), names, values, body, text: String::new() }
                }
                Err(_) => Reply::failed(Kind::NotText),
            },
            Err(failure) => Reply::failed(match failure {
                kachel_http::Failure::Invalid(_) => Kind::Invalid,
                kachel_http::Failure::NotAllowed(_) => Kind::NotAllowed,
                kachel_http::Failure::NoConnection(_) => Kind::NoConnection,
                kachel_http::Failure::NotTrusted(_) => Kind::NotTrusted,
                kachel_http::Failure::TimedOut => Kind::TimedOut,
                kachel_http::Failure::TooLarge => Kind::TooLarge,
            }),
        }
    })
}
