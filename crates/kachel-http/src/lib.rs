//! The `https` client of `std/http` (ADR 0125, #342) and of the covers of `kachel/media` (ADR 0104, #274). One request has
//! one answer. Blocking: the caller runs it on its own thread.
//!
//! The client has no cookies, no proxy from the environment and no compression; it sends `User-Agent: kachel`. Redirects
//! are followed here, not by the client, so that every target is checked: at most `MAX_REDIRECTS`, each one `https`. The
//! headers of the program go only to the host (name and port) of the first address. The name is resolved once per hop,
//! by `Resolve`, and the client connects to the addresses it gave.
//!
//! Nothing here prints. An address is shown as `https://host/path?...` (`shown`), since a header or a query may hold a
//! token; a `Failure` text never has either.

use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::DefaultConnector;

/// The longest time a request may take, the name lookup included; a larger limit is cut to it.
pub const MAX_TIME: Duration = Duration::from_secs(60);
/// The largest body that is read, in bytes; a larger limit is cut to it.
pub const MAX_SIZE: u64 = 16 << 20;
/// The most redirects that are followed; a further one is refused.
pub const MAX_REDIRECTS: u32 = 3;

/// The limits of one request: the time of the whole request, and the size of the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub time: Duration,
    pub size: u64,
}

impl Limits {
    /// The limits as asked, cut to `MAX_TIME` and `MAX_SIZE`.
    pub fn clamped(time: Duration, size: u64) -> Limits {
        Limits { time: time.min(MAX_TIME), size: size.min(MAX_SIZE) }
    }
}

/// An answer: the status, the headers (names in lower case), and the body as bytes (a picture is not text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Why a request has no answer (`Problem` in `std/http`). The text never holds a header value or a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The address, or a header, is not valid.
    Invalid(String),
    /// The address is not `https`, or a redirect is not followed.
    NotAllowed(String),
    /// The name or the connection failed.
    NoConnection(String),
    /// The certificate of the server is not trusted.
    NotTrusted(String),
    /// The whole request took longer than its time limit.
    TimedOut,
    /// The body is larger than its size limit.
    TooLarge,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Invalid(reason) => write!(f, "invalid request: {reason}"),
            Failure::NotAllowed(reason) => write!(f, "not allowed: {reason}"),
            Failure::NoConnection(reason) => write!(f, "no connection: {reason}"),
            Failure::NotTrusted(reason) => write!(f, "certificate not trusted: {reason}"),
            Failure::TimedOut => write!(f, "timed out"),
            Failure::TooLarge => write!(f, "too large"),
        }
    }
}

/// Where the roots of the certificates come from: the bundled web roots by default; a test gives its own.
#[derive(Clone)]
pub struct Config {
    pub roots: RootCerts,
}

impl Default for Config {
    fn default() -> Config {
        Config { roots: RootCerts::WebPki }
    }
}

/// The address of a request as it may be written in a log: `https://host/path?...`. The user part, the query and the
/// fragment are never shown, for any string, a valid address or not; a string with no scheme is not shown at all.
pub fn shown(url: &str) -> String {
    let without_fragment = url.split('#').next().unwrap_or("");
    let (head, query) = match without_fragment.split_once('?') {
        Some((head, _)) => (head, "?..."),
        None => (without_fragment, ""),
    };
    let Some((scheme, rest)) = head.split_once("://") else {
        return format!("(not a web address){query}");
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    // The user part ends at the last `@` of the authority; the host is what follows it.
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    format!("{scheme}://{host}{path}{query}")
}

/// The one rule of a request before it is sent: the headers are valid, and the address is `https` with a host and no user
/// part. The client and the fake of `std/http` both use it. The reason names no header value and no query.
pub fn check(url: &str, headers: &[(String, String)]) -> Result<(), Failure> {
    for (name, value) in headers {
        if !valid_header(name, value) {
            return Err(Failure::Invalid("a header name or value is not valid".to_string()));
        }
    }
    check_address(url).map(|_| ())
}

/// One `GET` of `url` with `headers`, with the limits, and the redirects of the client (at most `MAX_REDIRECTS`).
/// The answer has any status; the program decides what a status means.
pub fn get(url: &str, headers: &[(String, String)], limits: Limits, config: &Config) -> Result<Response, Failure> {
    get_until(url, headers, limits, config, &AtomicBool::new(false))
}

/// `get`, which gives up when `cancel` is set: before each request of a redirect, and at each read of the body. A request
/// that is given up answers `NoConnection`; its caller has no use for it.
pub fn get_until(
    url: &str,
    headers: &[(String, String)],
    limits: Limits,
    config: &Config,
    cancel: &AtomicBool,
) -> Result<Response, Failure> {
    check(url, headers)?;
    let first = check_address(url)?;
    let deadline = Instant::now() + limits.time;
    let agent = agent(config);
    let mut current = url.to_string();
    let mut hops = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Failure::NoConnection("cancelled".to_string()));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Failure::TimedOut);
        }
        // The headers of the program go to the host of the first address only.
        let same_host = host_and_port(&current) == host_and_port(&first);
        let mut request = agent.get(&current).config().timeout_global(Some(remaining)).build();
        if same_host {
            for (name, value) in headers {
                request = request.header(name.as_str(), value.as_str());
            }
        }
        let mut response = match request.call() {
            Ok(response) => response,
            Err(error) => return Err(failure(error, &current)),
        };
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            let location = response.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
            let Some(location) = location else {
                return read_body(&mut response, limits, status, deadline, &current, cancel);
            };
            if hops == MAX_REDIRECTS {
                return Err(Failure::NotAllowed("too many redirects".to_string()));
            }
            hops += 1;
            current = redirect_target(&current, &location)?;
            continue;
        }
        return read_body(&mut response, limits, status, deadline, &current, cancel);
    }
}

/// The body of an answer, read up to the size limit; the time limit still holds while it is read.
fn read_body(
    response: &mut ureq::http::Response<ureq::Body>,
    limits: Limits,
    status: u16,
    deadline: Instant,
    url: &str,
    cancel: &AtomicBool,
) -> Result<Response, Failure> {
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter_map(|(name, value)| value.to_str().ok().map(|v| (name.as_str().to_string(), v.to_string())))
        .collect();
    if let Some(length) = response.headers().get("content-length").and_then(|v| v.to_str().ok()) {
        if length.trim().parse::<u64>().is_ok_and(|n| n > limits.size) {
            return Err(Failure::TooLarge);
        }
    }
    let mut bytes = Vec::new();
    let reader = Watched { inner: response.body_mut().as_reader(), cancel };
    let read = reader.take(limits.size + 1).read_to_end(&mut bytes);
    if let Err(error) = read {
        let timed_out = Instant::now() >= deadline
            || matches!(error.get_ref().and_then(|e| e.downcast_ref::<ureq::Error>()), Some(ureq::Error::Timeout(_)));
        if timed_out {
            return Err(Failure::TimedOut);
        }
        return Err(if is_trust_io(&error) {
            Failure::NotTrusted(format!("for {}", shown(url)))
        } else {
            Failure::NoConnection(format!("the body of {} was not read", shown(url)))
        });
    }
    if bytes.len() as u64 > limits.size {
        return Err(Failure::TooLarge);
    }
    Ok(Response { status, headers, body: bytes })
}

/// A reader that stops when its request is cancelled: the next read fails.
struct Watched<'a, R> {
    inner: R,
    cancel: &'a AtomicBool,
}

impl<R: Read> Read for Watched<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("cancelled"));
        }
        self.inner.read(buf)
    }
}

/// The client: no proxy, no cookies, `User-Agent: kachel`, `https` only, ring as the TLS provider, and the resolver `Resolve`.
/// `#[allow(deprecated)]`: rustls deprecates the ring provider only for post-quantum key exchange, which is not needed here.
#[allow(deprecated)]
fn agent(config: &Config) -> ureq::Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .root_certs(config.roots.clone())
        .build();
    let settings = ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .proxy(None)
        .user_agent("kachel")
        .tls_config(tls)
        .build();
    ureq::Agent::with_parts(settings, DefaultConnector::new(), Resolve)
}

/// The resolver of the client: the name is looked up once per hop, and the client connects to the addresses it gets.
/// `std/http` keeps this in one place, so that a filter of the addresses (#343) goes here.
#[derive(Debug)]
struct Resolve;

impl Resolver for Resolve {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        DefaultResolver::default().resolve(uri, config, timeout)
    }
}

/// The `Failure` of an error of the client. The text names no header and no query: only the error kind.
fn failure(error: ureq::Error, url: &str) -> Failure {
    match error {
        ureq::Error::Timeout(_) => Failure::TimedOut,
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => {
            Failure::NoConnection(format!("cannot reach {}", shown(url)))
        }
        ureq::Error::Io(error) if is_trust_io(&error) => Failure::NotTrusted(format!("for {}", shown(url))),
        other if is_trust(&other) => Failure::NotTrusted(format!("for {}", shown(url))),
        other => Failure::NoConnection(format!("{} for {}", kind_of(&other), shown(url))),
    }
}

/// Whether an I/O error carries a refused certificate: the client wraps its TLS error inside it.
fn is_trust_io(error: &std::io::Error) -> bool {
    error.get_ref().is_some_and(|inner| is_trust(inner))
}

/// Whether an error is a refused certificate: a TLS error of the client, or a rustls error in its chain.
fn is_trust(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(e) = current {
        if e.downcast_ref::<rustls::Error>().is_some()
            || matches!(e.downcast_ref::<ureq::Error>(), Some(ureq::Error::Tls(_) | ureq::Error::Rustls(_)))
        {
            return true;
        }
        current = e.source();
    }
    false
}

fn kind_of(error: &ureq::Error) -> &'static str {
    match error {
        ureq::Error::Io(_) => "I/O error",
        ureq::Error::Protocol(_) => "protocol error",
        _ => "request error",
    }
}

/// `https` only, no user or password, and a host; the address has no spaces or control characters. Returns the address.
fn check_address(url: &str) -> Result<String, Failure> {
    if url.chars().any(|c| c.is_control() || c == ' ') {
        return Err(Failure::Invalid("the address has a space or a control character".to_string()));
    }
    let Some(rest) = strip_https(url) else {
        return Err(Failure::NotAllowed("only https is allowed".to_string()));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err(Failure::Invalid("the address has a user or a password".to_string()));
    }
    if authority.is_empty() {
        return Err(Failure::Invalid("the address has no host".to_string()));
    }
    Ok(url.to_string())
}

/// The part of an address after `https://`, when it is an `https` address (the scheme in any letter case).
fn strip_https(url: &str) -> Option<&str> {
    let scheme = url.get(..8)?;
    scheme.eq_ignore_ascii_case("https://").then(|| &url[8..])
}

/// The host and port of an address, with the default port of `https` (443) when it has none. Lower case. It is the key of
/// the per-host limit of the requests of `std/http`: `h` and `h:443` are one host.
pub fn host_and_port(url: &str) -> String {
    let rest = strip_https(url).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.to_ascii_lowercase();
    if authority.contains(':') && !authority.ends_with(']') {
        authority
    } else {
        format!("{authority}:443")
    }
}

/// The address that a redirect names, when it is `https` (absolute, or a path of the same host); anything else is refused.
fn redirect_target(current: &str, location: &str) -> Result<String, Failure> {
    let target = if strip_https(location).is_some() {
        location.to_string()
    } else if location.starts_with('/') && !location.starts_with("//") {
        let rest = strip_https(current).unwrap_or("");
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        format!("https://{host}{location}")
    } else {
        return Err(Failure::NotAllowed("a redirect to a target that is not https".to_string()));
    };
    check_address(&target).map_err(|_| Failure::NotAllowed("a redirect to a target that is not https".to_string()))?;
    Ok(target)
}

/// A header name is a token, and a value has no control characters except tab.
fn valid_header(name: &str, value: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && value.bytes().all(|b| b == b'\t' || (b >= 0x20 && b != 0x7f))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `shown` is safe for any string: no user part, no query value, no fragment, valid or not.
    #[test]
    fn shown_hides_the_user_the_query_and_the_fragment_of_any_string() {
        assert_eq!(shown("https://h.test/x?key=KEY"), "https://h.test/x?...");
        assert_eq!(shown("https://h.test/x#frag-SECRET"), "https://h.test/x");
        assert_eq!(shown("https://user:PASS@h.test/x?k=1#f"), "https://h.test/x?...");
        assert_eq!(shown("https://user:PASS@h.test"), "https://h.test");
        assert_eq!(shown("https://h.test/a@b"), "https://h.test/a@b");
        for text in ["", "PASS@h.test?k=KEY", "user:PASS@h.test#KEY", "?KEY=1", "https://"] {
            let out = shown(text);
            assert!(!out.contains("PASS") && !out.contains("KEY"), "{text:?} shown as {out:?}");
        }
    }

    /// `check` is the one rule of an address and its headers: the client and the fake use it.
    #[test]
    fn check_refuses_a_password_and_takes_any_case_of_https() {
        let none: &[(String, String)] = &[];
        assert!(matches!(check("https://user:PASS@h.test/", none), Err(Failure::Invalid(_))));
        assert!(matches!(check("HTTPS://h.test/", none), Ok(())));
        assert!(matches!(check("http://h.test/", none), Err(Failure::NotAllowed(_))));
        let bad = [("X-Token".to_string(), "a\nb".to_string())];
        assert!(matches!(check("https://h.test/", &bad), Err(Failure::Invalid(_))));
    }

    /// `h` and `h:443` are one host: the key of the per-host limit of the pool.
    #[test]
    fn host_and_port_takes_the_default_port_and_case() {
        assert_eq!(host_and_port("https://H.test/x"), host_and_port("https://h.test:443/y?k=1"));
        assert_ne!(host_and_port("https://h.test:8443/"), host_and_port("https://h.test/"));
    }
}
