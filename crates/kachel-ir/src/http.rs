//! `std/http` (ADR 0125, #342): the requests of the program. One request has one answer, which its callback gets as a
//! handler. Here the answers come from `--fake http=FILE` (`http/fake.rs`); without a fake, every request has no
//! connection, at once. The client (`kachel-http`) and its worker threads are not connected yet.

mod fake;

use kachel_rt::{array_new, array_words, str_get, str_new, type_info, Owned};
use kachel_sema::Ty;

pub use fake::{parse_fake_http, FakeHttp};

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
    let strings = |p: u64| -> Vec<String> { unsafe { array_words(p).iter().map(|&s| str_get(s).to_string()).collect() } };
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
        let token = !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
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

/// The service of `std/http`: the fake that answers, if the run has one.
#[derive(Default)]
pub struct Service {
    fake: Option<FakeHttp>,
}

impl Service {
    /// Sets the fake of the run (`--fake http=FILE`).
    pub fn set_fake(&mut self, fake: Option<FakeHttp>) {
        self.fake = fake;
    }

    /// The fake, which a hot reload hands to the next generation.
    pub fn take_fake(&mut self) -> Option<FakeHttp> {
        self.fake.take()
    }

    /// The answer to `req` and the time it takes (ms). A request that is refused is answered now.
    pub fn answer(&mut self, req: &Request) -> (Reply, i64) {
        if let Err(kind) = check(req) {
            return (Reply::failed(kind), 0);
        }
        match &mut self.fake {
            Some(fake) => fake.answer(req),
            None => (Reply::failed(Kind::NoConnection), 0),
        }
    }
}
