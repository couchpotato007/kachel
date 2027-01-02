//! `std/http` (ADR 0125, #342): the requests of the program. One request has one answer, which its callback gets as a
//! handler. The answers come from `--fake http=FILE` (`http/fake.rs`), or, in a run that may reach the internet, from the
//! threads of the pool (`http/pool.rs`), which run `kachel_http`. A headless run without a fake has no connection.
//! A request is kept until its callback runs, so that it ends with its owner, and counts as open work meanwhile.

mod fake;
mod pool;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use calloop::channel::Sender;
use kachel_diag::Span;
use kachel_http::Method;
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
            Kind::NotAllowed => kachel_http::SCHEMES,
            Kind::NoConnection => "no connection",
            Kind::NotTrusted => "certificate not trusted",
            Kind::TimedOut => "timed out",
            Kind::TooLarge => "too large",
            Kind::NotText => "the body is not UTF-8",
        }
    }
}

/// A request of the program, its limits cut to the most (`MAX_TIME_MS`, `MAX_SIZE`). `body` is the text that is sent (`None`
/// for no body); its `Content-Type` is among the headers when the program did not give one. `method_known` is false when
/// the code of the method is none of the five: such a request is refused (`method` is then `GET`, and never sent).
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub method_known: bool,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub time_ms: i64,
    pub size: i64,
}

/// The debug text of a request holds the address as `shown`, the header names and the size of the body: never a header
/// value, a password, a query or the body text (ADR 0125).
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("method_known", &self.method_known)
            .field("url", &kachel_http::shown(&self.url))
            .field("header names", &names)
            .field("body", &self.body.as_ref().map(|body| format!("{} bytes", body.len())))
            .field("time_ms", &self.time_ms)
            .field("size", &self.size)
            .finish()
    }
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
        Reply::refused(kind, kind.text())
    }

    /// A problem with its own text: a refusal names its rule (`kachel_http::PLAIN_HTTP` and the like), never a query or a header.
    pub fn refused(kind: Kind, text: &str) -> Reply {
        Reply {
            code: kind as i64,
            status: 0,
            names: Vec::new(),
            values: Vec::new(),
            body: String::new(),
            text: text.to_string(),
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

/// The request of the arguments of `send_raw`: the method code (0 is `GET`), the address, the header names and values, the
/// body kind (0 none, 1 text, 2 JSON) and its text, the time and the size. A body adds its `Content-Type`, unless the program
/// gave one of that name in any letter case.
pub fn request_of(args: &[Owned]) -> Request {
    let [method, url, names, values, kind, body, time, size, _callback] = args else {
        unreachable!("send_raw has nine arguments");
    };
    // SAFETY: each word is the one of its argument type (the signature of `send_raw`), a live object while `args` lives.
    let strings =
        |p: u64| -> Vec<String> { unsafe { array_words(p).iter().map(|&s| str_get(s).to_string()).collect() } };
    let names = strings(names.words()[0]);
    let values = strings(values.words()[0]);
    let mut headers: Vec<(String, String)> = names.into_iter().zip(values).collect();
    let body_kind = kind.words()[0] as i64;
    let body = match body_kind {
        0 => None,
        _ => {
            let content_type = if body_kind == 2 { "application/json" } else { "text/plain; charset=utf-8" };
            if !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type")) {
                headers.push(("Content-Type".to_string(), content_type.to_string()));
            }
            Some(words::text_of(body).unwrap_or_default().to_string())
        }
    };
    let method_code = Method::from_code(method.words()[0] as i64);
    Request {
        method: method_code.unwrap_or(Method::Get),
        method_known: method_code.is_some(),
        url: kachel_http::encoded(words::text_of(url).unwrap_or_default()),
        headers,
        body,
        time_ms: (time.words()[0] as i64).clamp(0, MAX_TIME_MS),
        size: (size.words()[0] as i64).clamp(0, MAX_SIZE),
    }
}

/// The refusal of a request before anything is sent: the one rule of `kachel_http::check`, as a `Reply` with its text.
fn refusal(req: &Request) -> Option<Reply> {
    if !req.method_known {
        return Some(Reply::failed(Kind::Invalid));
    }
    match kachel_http::check(&req.url, &req.headers) {
        Ok(()) => None,
        Err(kachel_http::Failure::Invalid(_)) => Some(Reply::failed(Kind::Invalid)),
        Err(kachel_http::Failure::NotAllowed(reason)) => Some(Reply::refused(Kind::NotAllowed, &reason)),
        Err(_) => Some(Reply::failed(Kind::NoConnection)),
    }
}

/// The service of `std/http`: the requests that wait for their answer, the fake that answers, if the run has one, and the
/// pool of the real client (`real`: a run that may reach the internet).
pub struct Service {
    fake: Option<FakeHttp>,
    real: bool,
    pool: Pool,
    requests: HashMap<u64, Pending>,
    finished: VecDeque<Finished>,
    next: u64,
}

/// A request that waits for its answer: its owner (the scope that asked), its callback, where it was called, and the flag
/// that tells the client to give up.
struct Pending {
    owner: usize,
    callback: Owned,
    span: Span,
    cancel: Arc<AtomicBool>,
    /// What the inspector shows of the request: its method, its address without the secrets, the names of its headers, and
    /// the size of its body (never the body).
    method: Method,
    address: String,
    names: Vec<String>,
    sent: Option<usize>,
    /// Whether the pool asks the network for it: its answer comes from a thread, and no timer stands for it.
    pooled: bool,
}

/// An answered request, as the inspector keeps it: the newest last, the last `FINISHED_KEEP` of them.
struct Finished {
    id: u64,
    method: Method,
    address: String,
    names: Vec<String>,
    sent: Option<usize>,
    status: Option<i64>,
    problem: Option<String>,
}

/// How many answered requests the inspector lists.
const FINISHED_KEEP: usize = 32;

/// What happens to a request that is not refused: the fake answers it after a time, or the pool asks the network.
enum Plan {
    Answer(Reply, i64),
    Pool,
}

impl Service {
    /// The service with its pool: the answers of the threads go to `answers`, made by `runner`.
    pub fn new(answers: Sender<(u64, Reply)>, runner: Runner) -> Service {
        Service {
            fake: None,
            real: false,
            pool: Pool::new(answers, runner),
            requests: HashMap::new(),
            finished: VecDeque::new(),
            next: 0,
        }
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

    /// The number of requests that wait for their answer.
    pub fn open_count(&self) -> usize {
        self.requests.len()
    }

    /// Whether an answer is still to come from a thread of the pool: the loop waits for it, as for a process. It asks the
    /// table and not the pool, so a request counts until its callback is taken. An answer with a time is a pending timer.
    pub fn busy(&self) -> bool {
        self.requests.values().any(|pending| pending.pooled)
    }

    #[cfg(test)]
    pub(crate) fn set_runner(&mut self, runner: Runner) {
        self.pool.set_runner(runner);
    }

    fn plan(&mut self, req: &Request) -> Plan {
        if let Some(reply) = refusal(req) {
            return Plan::Answer(reply, 0);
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

    /// The callback of an answered request, with its call site. The request ends here, so that its callback runs once; a
    /// request that has ended (its owner is gone) has none. The answer is kept for the inspector.
    pub fn take_callback(&mut self, id: u64, reply: &Reply) -> Option<(Owned, Span)> {
        let pending = self.requests.remove(&id)?;
        let (status, problem) = match reply.code {
            0 => (Some(reply.status), None),
            _ => (None, Some(reply.text.clone())),
        };
        self.finished.push_back(Finished {
            id,
            method: pending.method,
            address: pending.address,
            names: pending.names,
            sent: pending.sent,
            status,
            problem,
        });
        while self.finished.len() > FINISHED_KEEP {
            self.finished.pop_front();
        }
        Some((pending.callback, pending.span))
    }

    /// The requests as the inspector shows them (`http.requests`): the waiting and the running ones, then the answered ones.
    /// A header value and a query never appear: an address is `https://host/path?...`.
    pub fn inspect(&self) -> serde_json::Value {
        let mut waiting: Vec<(&u64, &Pending)> = self.requests.iter().collect();
        waiting.sort_by_key(|(id, _)| **id);
        let mut out: Vec<serde_json::Value> = waiting
            .into_iter()
            .map(|(id, pending)| {
                let state = if self.pool.is_running(*id) { "running" } else { "waiting" };
                let mut entry = serde_json::json!({"id": id, "method": pending.method.as_str(), "address": pending.address, "headers": pending.names, "state": state});
                if let Some(sent) = pending.sent {
                    entry["sent"] = sent.into();
                }
                entry
            })
            .collect();
        for done in &self.finished {
            let mut entry = serde_json::json!({"id": done.id, "method": done.method.as_str(), "address": done.address, "headers": done.names});
            if let Some(sent) = done.sent {
                entry["sent"] = sent.into();
            }
            if let Some(status) = done.status {
                entry["state"] = "answered".into();
                entry["status"] = status.into();
            } else if let Some(problem) = &done.problem {
                entry["state"] = "problem".into();
                entry["problem"] = problem.clone().into();
            }
            out.push(entry);
        }
        serde_json::json!({"requests": out})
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
    /// The action of `get` and `send`: registers the request of `owner`, and has it answered (by the fake, by the pool, or refused).
    pub(crate) fn http_send(&mut self, request: Request, callback: Owned, span: Span, owner: usize) {
        let id = self.http.next;
        self.http.next += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        let address = kachel_http::shown(&request.url);
        let names = request.headers.iter().map(|(name, _)| name.clone()).collect();
        let sent = request.body.as_ref().map(String::len);
        let plan = self.http.plan(&request);
        let pooled = matches!(plan, Plan::Pool);
        self.http.requests.insert(
            id,
            Pending {
                owner,
                callback,
                span,
                cancel: Arc::clone(&cancel),
                method: request.method,
                address,
                names,
                sent,
                pooled,
            },
        );
        match plan {
            Plan::Answer(reply, after) => {
                self.schedule(after, Action::HttpAnswer { id, reply });
            }
            Plan::Pool => self.http.pool.submit(Job { id, request, cancel }),
        }
    }
}

/// The client of the run: `kachel-http` with its defaults (the web roots), a request within its limits, cancelled by its flag.
pub fn real_runner() -> Runner {
    Arc::new(|request: &Request, cancel: &AtomicBool| {
        let limits = kachel_http::Limits::clamped(Duration::from_millis(request.time_ms as u64), request.size as u64);
        let body = request.body.as_ref().map(String::as_bytes);
        let config = kachel_http::Config::default();
        match kachel_http::request(request.method, &request.url, &request.headers, body, limits, &config, cancel) {
            Ok(response) => match String::from_utf8(response.body) {
                Ok(body) => {
                    let (names, values) = response.headers.into_iter().unzip();
                    Reply { code: 0, status: i64::from(response.status), names, values, body, text: String::new() }
                }
                Err(_) => Reply::failed(Kind::NotText),
            },
            Err(failure) => match failure {
                kachel_http::Failure::NotAllowed(reason) => Reply::refused(Kind::NotAllowed, &reason),
                other => Reply::failed(match other {
                    kachel_http::Failure::Invalid(_) => Kind::Invalid,
                    kachel_http::Failure::NotAllowed(_) => Kind::NotAllowed,
                    kachel_http::Failure::NoConnection(_) => Kind::NoConnection,
                    kachel_http::Failure::NotTrusted(_) => Kind::NotTrusted,
                    kachel_http::Failure::TimedOut => Kind::TimedOut,
                    kachel_http::Failure::TooLarge => Kind::TooLarge,
                }),
            },
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "PASSWORD-SECRET";

    /// An address with a user part is invalid, with a fake or without one, and its password is in no log.
    #[test]
    fn an_address_with_a_password_is_invalid_with_and_without_a_fake() {
        let (tx, _rx) = calloop::channel::channel();
        let runner: Runner = Arc::new(|_: &Request, _: &AtomicBool| Reply::failed(Kind::NoConnection));
        let url = format!("https://user:{PASSWORD}@h.test/x?key=KEY");
        let request = Request {
            method: Method::Get,
            method_known: true,
            url: url.clone(),
            headers: Vec::new(),
            body: None,
            time_ms: 1000,
            size: 1000,
        };
        let mut headless = Service::new(tx.clone(), Arc::clone(&runner));
        match headless.plan(&request) {
            Plan::Answer(reply, _) => assert_eq!(reply.code, Kind::Invalid as i64),
            Plan::Pool => panic!("an invalid address is not sent"),
        }
        let text = format!(
            r#"{{"answers": [{{"method": "GET", "url": "{url}", "status": 200, "body": "x", "after_ms": 0}}]}}"#
        );
        let mut faked = Service::new(tx, runner);
        faked.set_fake(Some(parse_fake_http(&text, std::path::Path::new(".")).expect("the file parses")));
        match faked.plan(&request) {
            Plan::Answer(reply, _) => assert_eq!(reply.code, Kind::Invalid as i64),
            Plan::Pool => panic!("an invalid address is not sent"),
        }
        let log = faked.fake.as_ref().map(|f| f.log.clone()).unwrap_or_default();
        assert!(!format!("{log:?}").contains(PASSWORD), "the password is in the log: {log:?}");
    }

    /// A method code that is none of the five is refused before anything is sent: it is not sent as a `GET`. The debug text of
    /// the request holds no password, header value or body.
    #[test]
    fn an_unknown_method_is_refused_and_the_request_has_no_secret_in_its_debug_text() {
        let (tx, _rx) = calloop::channel::channel();
        let runner: Runner = Arc::new(|_: &Request, _: &AtomicBool| Reply::failed(Kind::NoConnection));
        let request = Request {
            method: Method::Get,
            method_known: false,
            url: "https://h.test/x?key=KEY".to_string(),
            headers: vec![("X-Token".to_string(), "HEADER-SECRET".to_string())],
            body: Some("BODY-SECRET".to_string()),
            time_ms: 1000,
            size: 1000,
        };
        let mut service = Service::new(tx, runner);
        match service.plan(&request) {
            Plan::Answer(reply, _) => assert_eq!(reply.code, Kind::Invalid as i64),
            Plan::Pool => panic!("a request with an unknown method is sent"),
        }
        let text = format!("{request:?}");
        assert!(!text.contains("KEY") && !text.contains("HEADER-SECRET") && !text.contains("BODY-SECRET"), "{text}");
        assert!(text.contains("https://h.test/x?..."), "{text}");
    }

    /// A request whose owner ends before its answer is handled gives no callback, and is cancelled; the other request
    /// of a live owner still gives its callback (the owner ended between the answer and the callback: no call).
    #[test]
    fn a_request_whose_owner_ends_before_its_answer_gives_no_callback() {
        let (tx, _rx) = calloop::channel::channel();
        let runner: Runner = Arc::new(|_: &Request, _: &AtomicBool| Reply::failed(Kind::NoConnection));
        let mut svc = Service::new(tx, runner);
        let span = Span { start: kachel_diag::pos_at("", 0), end: kachel_diag::pos_at("", 0) };
        let callback = || Owned::new(vec![str_new("x")], type_info(&Ty::Str));
        let gone_cancel = Arc::new(AtomicBool::new(false));
        let pending = |owner, cancel: &Arc<AtomicBool>| Pending {
            owner,
            callback: callback(),
            span,
            cancel: Arc::clone(cancel),
            method: Method::Get,
            address: "https://h.test/x".to_string(),
            names: Vec::new(),
            sent: None,
            pooled: false,
        };
        svc.requests.insert(7, pending(3, &gone_cancel));
        svc.requests.insert(8, pending(4, &Arc::new(AtomicBool::new(false))));
        let reply = Reply::failed(Kind::NoConnection);
        svc.release_where(|owner| owner == 3);
        assert!(gone_cancel.load(std::sync::atomic::Ordering::Relaxed), "the ended owner's request is cancelled");
        assert!(svc.take_callback(7, &reply).is_none(), "an ended owner gives no callback");
        assert!(svc.take_callback(8, &reply).is_some(), "a live owner gives its callback");
    }
}
