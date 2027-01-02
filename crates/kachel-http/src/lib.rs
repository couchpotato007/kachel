//! The client of `std/http` (ADR 0125, #342, #343) and of the covers of `kachel/media` (ADR 0104, #274). One request has one
//! answer. Blocking: the caller runs it on its own thread.
//!
//! `https` goes anywhere; `http` only to an address of the home network (`home_network`). The name is resolved once per
//! hop by `Resolve`, which keeps for `http` only the home addresses, and the client connects to exactly the addresses it
//! gave; a name with no home address is refused before any socket is opened. Only a `GET` follows redirects, at most
//! `MAX_REDIRECTS`; `https` never leads to `http`. The headers of the program go only to the same scheme, host and port as
//! the first address.
//!
//! The client has no cookies, no proxy from the environment and no compression; it sends `User-Agent: kachel`. Each hop has
//! its own agent, so no connection is reused and no request is repeated by the client.
//!
//! Nothing here prints. An address is shown as `https://host/path?...` (`shown`), since a header or a query may hold a
//! token; a `Failure` text never has either.

use std::fmt;
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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

/// The rule of `http` in a refusal: the reason of `Failure::NotAllowed` and of the problem of the program.
pub const PLAIN_HTTP: &str = "plain http reaches only this machine and the home network";
/// The reason of an address that is neither `https` nor `http`.
pub const SCHEMES: &str = "only https and http are allowed";
/// The reason of a redirect from `https` to `http`.
pub const HTTPS_TO_HTTP: &str = "a redirect from https to http";
/// The reason of the fourth redirect.
pub const TOO_MANY_REDIRECTS: &str = "too many redirects";
/// The reason of a redirect to an address that is neither `https` nor `http`.
const OTHER_TARGET: &str = "a redirect to a target that is not https or http";

/// The method of a request. `Get` is the one that follows redirects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    /// The method as it is sent, in upper case.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }

    /// The method of a code of the raw function: 0 is `GET`, 1 to 4 are `POST`, `PUT`, `PATCH` and `DELETE`.
    pub fn from_code(code: i64) -> Option<Method> {
        Some(match code {
            0 => Method::Get,
            1 => Method::Post,
            2 => Method::Put,
            3 => Method::Patch,
            4 => Method::Delete,
            _ => return None,
        })
    }
}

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
#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The debug text of an answer holds the header names and the size of the body, never a header value or the body: a
/// header may carry a token.
impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("header names", &names)
            .field("body", &format_args!("{} bytes", self.body.len()))
            .finish()
    }
}

/// Why a request has no answer (`Problem` in `std/http`). The text never holds a header value or a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The address, or a header, is not valid.
    Invalid(String),
    /// The address is not allowed: not `https` or `http`, `http` outside the home network, or a redirect that is not
    /// followed. The reason is one of the texts of this module, and names no query and no header.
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

/// The lookup of a name: the addresses of `host` (without brackets) at `port`. A test gives its own; the client uses the
/// resolver of the system when there is none.
pub type Lookup = Arc<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

/// Where the roots of the certificates come from (the bundled web roots by default; a test gives its own), and how a name
/// is looked up (`None`: the system resolver, with the time limit).
#[derive(Clone)]
pub struct Config {
    pub roots: RootCerts,
    pub lookup: Option<Lookup>,
}

impl Default for Config {
    fn default() -> Config {
        Config { roots: RootCerts::WebPki, lookup: None }
    }
}

/// Whether an address is on this machine or in the home network: loopback, the private IPv4 ranges (10/8, 172.16/12,
/// 192.168/16), link-local (169.254/16, fe80::/10), and the unique local IPv6 addresses (fc00::/7). An IPv4-mapped IPv6
/// address (`::ffff:a.b.c.d`) is its IPv4 address. Everything else is not, also `0.0.0.0`, `::`, the shared space
/// 100.64/10, multicast, the IPv4-compatible `::a.b.c.d`, `64:ff9b::/96` and 6to4.
pub fn home_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => home_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => home_v4(v4),
            None => home_v6(v6),
        },
    }
}

fn home_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 127 || a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) || (a == 169 && b == 254)
}

fn home_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip == Ipv6Addr::LOCALHOST || first & 0xffc0 == 0xfe80 || first & 0xfe00 == 0xfc00
}

/// The address of a request as it may be written in a log: `https://host/path?...`. The user part, the query and the
/// fragment are never shown, for any string, a valid address or not; a string with no scheme is not shown at all.
pub fn shown(url: &str) -> String {
    // The user part ends at the last `@` of the whole rest of the address: a password may hold `/`, `?` or `#`. An `@` in
    // the path is taken for the same mark, so the host is hidden too: rather too much than too little.
    let Some((scheme, rest)) = url.split_once("://") else {
        let query = if url.contains('?') { "?..." } else { "" };
        return format!("(not a web address){query}");
    };
    let after_user = rest.rfind('@').map_or(rest, |at| &rest[at + 1..]);
    let host_end = after_user.find(['/', '?', '#']).unwrap_or(after_user.len());
    let (host, tail) = after_user.split_at(host_end);
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    let query = if tail[path_end..].starts_with('?') { "?..." } else { "" };
    format!("{scheme}://{host}{}{query}", &tail[..path_end])
}

/// The address as it is sent: a space and each letter outside ASCII after the host is written with its percent codes (its UTF-8
/// bytes), as a browser does it. What has codes already stays, and so do the signs with a meaning (`&`, `+`, `#`): only the
/// program knows whether they belong to a value. A host outside ASCII stays too, and is refused by `check`.
pub fn encoded(url: &str) -> String {
    let host = url.find("://").map_or(0, |at| at + 3);
    let tail = url[host..].find(['/', '?', '#']).map_or(url.len(), |at| host + at);
    let mut out = url[..tail].to_string();
    for c in url[tail..].chars() {
        if c == ' ' || !c.is_ascii() {
            let mut bytes = [0; 4];
            out.extend(c.encode_utf8(&mut bytes).bytes().map(|b| format!("%{b:02X}")));
        } else {
            out.push(c);
        }
    }
    out
}

/// The one rule of a request before it is sent: the headers are valid, and the address is allowed (see `parse`). The
/// client and the fake of `std/http` both use it. The reason names no header value and no query.
pub fn check(url: &str, headers: &[(String, String)]) -> Result<(), Failure> {
    for (name, value) in headers {
        if !valid_header(name, value) {
            return Err(Failure::Invalid("a header name or value is not valid".to_string()));
        }
    }
    parse(url).map(|_| ())
}

/// One `GET` of `url` with `headers`, with the limits, and the redirects of the client.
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
    request(Method::Get, url, headers, None, limits, config, cancel)
}

/// One request of `method` to `url`, with `headers` and an optional body, within the limits. Only a `GET` follows redirects
/// (at most `MAX_REDIRECTS`); any other method gets its 3xx answer as it is. Nothing is repeated.
pub fn request(
    method: Method,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    limits: Limits,
    config: &Config,
    cancel: &AtomicBool,
) -> Result<Response, Failure> {
    check(url, headers)?;
    let first = parse(url)?;
    // A caller's limits are cut to the most here, so no deadline or size overflows.
    let limits = Limits::clamped(limits.time, limits.size);
    let deadline = Instant::now() + limits.time;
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
        let target = parse(&current)?;
        // The headers of the program go to the origin of the first address only.
        let local = same_origin(&target, &first);
        let refused: Refused = Arc::new(Mutex::new(None));
        let agent = agent(config, remaining, Arc::clone(&refused));
        let mut builder = ureq::http::Request::builder().method(method.as_str()).uri(current.as_str());
        if local {
            for (name, value) in headers {
                builder = builder.header(name.as_str(), value.as_str());
            }
        }
        let mut response = match send(&agent, builder, body) {
            Ok(response) => response,
            Err(error) => {
                if let Some(reason) = refused.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    return Err(Failure::NotAllowed(reason.to_string()));
                }
                return Err(failure(error, &current));
            }
        };
        let status = response.status().as_u16();
        if method == Method::Get && (300..400).contains(&status) {
            let location = response.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
            let Some(location) = location else {
                return read_body(&mut response, limits, status, deadline, &current, cancel);
            };
            if hops == MAX_REDIRECTS {
                return Err(Failure::NotAllowed(TOO_MANY_REDIRECTS.to_string()));
            }
            hops += 1;
            current = redirect_target(&current, &location)?;
            continue;
        }
        return read_body(&mut response, limits, status, deadline, &current, cancel);
    }
}

/// The body of a request, if any, and the request itself: the agent sends it, and reads the answer.
fn send(
    agent: &ureq::Agent,
    builder: ureq::http::request::Builder,
    body: Option<&[u8]>,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    match body {
        Some(bytes) => agent.run(builder.body(bytes)?),
        None => agent.run(builder.body(())?),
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
    let read = reader.take(limits.size.saturating_add(1)).read_to_end(&mut bytes);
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

/// The reason the resolver refused the addresses of a hop, when it did (the resolver writes it, the client reads it).
type Refused = Arc<Mutex<Option<&'static str>>>;

/// The client of one hop: no proxy, no cookies, `User-Agent: kachel`, ring as the TLS provider, the time limit `time`, and
/// the resolver `Resolve`. `#[allow(deprecated)]`: rustls deprecates the ring provider only for post-quantum key exchange,
/// which is not needed here.
#[allow(deprecated)]
fn agent(config: &Config, time: Duration, refused: Refused) -> ureq::Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .root_certs(config.roots.clone())
        .build();
    let settings = ureq::Agent::config_builder()
        .https_only(false)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .proxy(None)
        .user_agent("kachel")
        .timeout_global(Some(time))
        .tls_config(tls)
        .build();
    let resolve = Resolve { lookup: config.lookup.clone(), refused };
    ureq::Agent::with_parts(settings, DefaultConnector::new(), resolve)
}

/// The resolver of the client: the name is looked up once per hop, and the client connects to the addresses it gets. For
/// `http` only the home addresses are kept; when none is left, the hop is refused (`refused` says why) and no socket is opened.
struct Resolve {
    lookup: Option<Lookup>,
    refused: Refused,
}

impl fmt::Debug for Resolve {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Resolve")
    }
}

impl Resolver for Resolve {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let plain = uri.scheme_str().is_some_and(|s| s.eq_ignore_ascii_case("http"));
        let host = uri.host().unwrap_or("").trim_start_matches('[').trim_end_matches(']').to_string();
        let port = uri.port_u16().unwrap_or(if plain { 80 } else { 443 });
        let found: Vec<SocketAddr> = match &self.lookup {
            Some(lookup) => lookup(&host, port).map_err(|_| ureq::Error::HostNotFound)?,
            None => DefaultResolver::default().resolve(uri, config, timeout)?.iter().copied().collect(),
        };
        let kept: Vec<SocketAddr> = found.iter().copied().filter(|addr| !plain || home_network(addr.ip())).collect();
        if kept.is_empty() {
            if plain && !found.is_empty() {
                *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(PLAIN_HTTP);
            }
            return Err(ureq::Error::HostNotFound);
        }
        // At most as many as the client holds; the rest are not connected to.
        let mut out = ResolvedSocketAddrs::from_fn(|_| kept[0]);
        for addr in kept {
            let _ = out.try_push(addr);
        }
        Ok(out)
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

/// An address split in its parts: `https` or `http`, the host (lower case, no brackets) and the port (the default of the
/// scheme when it has none).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    plain: bool,
    host: String,
    port: u16,
}

/// Parses an address and applies the rule of the addresses: the scheme is `https` (any host), or `http` to a name (resolved
/// later, and kept to the home network) or to a literal home address. No spaces or control characters, no user part, a
/// host, and a port that is a number.
fn parse(url: &str) -> Result<Target, Failure> {
    if url.chars().any(|c| c.is_control() || c == ' ') {
        return Err(Failure::Invalid("the address has a space or a control character".to_string()));
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(Failure::NotAllowed(SCHEMES.to_string()));
    };
    let plain = if scheme.eq_ignore_ascii_case("https") {
        false
    } else if scheme.eq_ignore_ascii_case("http") {
        true
    } else {
        return Err(Failure::NotAllowed(SCHEMES.to_string()));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err(Failure::Invalid("the address has a user or a password".to_string()));
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(inside) => {
            let Some((host, tail)) = inside.split_once(']') else {
                return Err(Failure::Invalid("the address has no closing bracket".to_string()));
            };
            match tail {
                "" => (host, None),
                _ => match tail.strip_prefix(':') {
                    Some(port) => (host, Some(port)),
                    None => return Err(Failure::Invalid("the address has a bad port".to_string())),
                },
            }
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    if host.is_empty() {
        return Err(Failure::Invalid("the address has no host".to_string()));
    }
    let default = if plain { 80 } else { 443 };
    let port = match port {
        None => default,
        Some(text) => text.parse::<u16>().map_err(|_| Failure::Invalid("the port is not a number".to_string()))?,
    };
    let host = host.to_ascii_lowercase();
    if plain {
        if let Ok(ip) = host.parse::<IpAddr>() {
            if !home_network(ip) {
                return Err(Failure::NotAllowed(PLAIN_HTTP.to_string()));
            }
        }
    }
    Ok(Target { plain, host, port })
}

fn same_origin(a: &Target, b: &Target) -> bool {
    a.plain == b.plain && host_and_port_of(a) == host_and_port_of(b)
}

fn host_and_port_of(target: &Target) -> String {
    if target.host.contains(':') {
        format!("[{}]:{}", target.host, target.port)
    } else {
        format!("{}:{}", target.host, target.port)
    }
}

/// The host and port of an address, with the default port of its scheme (80 for `http`, 443 for `https`). Lower case. It is
/// the key of the per-host limit of the requests of `std/http`: `h` and `h:443` are one host of `https`.
pub fn host_and_port(url: &str) -> String {
    match parse(url) {
        Ok(target) => host_and_port_of(&target),
        Err(_) => url.to_string(),
    }
}

/// The address that a redirect names: an absolute `https` or `http` address, or a path of the same host. Anything else is
/// refused, and so is a redirect from `https` to `http`.
fn redirect_target(current: &str, location: &str) -> Result<String, Failure> {
    let current_plain = current.split_once("://").is_some_and(|(s, _)| s.eq_ignore_ascii_case("http"));
    let absolute = location.split_once("://").map(|(s, _)| s.to_ascii_lowercase());
    let target = match absolute.as_deref() {
        Some("https") => location.to_string(),
        Some("http") => {
            if !current_plain {
                return Err(Failure::NotAllowed(HTTPS_TO_HTTP.to_string()));
            }
            location.to_string()
        }
        Some(_) => return Err(Failure::NotAllowed(OTHER_TARGET.to_string())),
        None if location.starts_with('/') && !location.starts_with("//") => {
            let rest = current.split_once("://").map_or("", |(_, r)| r);
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            let scheme = if current_plain { "http" } else { "https" };
            format!("{scheme}://{authority}{location}")
        }
        None => return Err(Failure::NotAllowed(OTHER_TARGET.to_string())),
    };
    match parse(&target) {
        Ok(_) => Ok(target),
        Err(Failure::NotAllowed(reason)) => Err(Failure::NotAllowed(reason)),
        Err(_) => Err(Failure::NotAllowed(OTHER_TARGET.to_string())),
    }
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

    /// A space and a letter outside ASCII after the host get their codes; codes, signs with a meaning, line ends and the host stay.
    #[test]
    fn a_letter_outside_ascii_is_sent_with_its_codes() {
        assert_eq!(
            encoded("https://h.test/Süd?q=Bad Köstritz&x=%20+#ø"),
            "https://h.test/S%C3%BCd?q=Bad%20K%C3%B6stritz&x=%20+#%C3%B8"
        );
        assert_eq!(encoded("https://h.test?q=日"), "https://h.test?q=%E6%97%A5");
        for same in ["https://münchen.test/x", "https://h.test", "münchen", "", "https://h.test/a\r\nb"] {
            assert_eq!(encoded(same), same);
        }
        assert!(matches!(check(&encoded("https://h.test/a\r\nb"), &[]), Err(Failure::Invalid(_))));
        assert!(check(&encoded("https://h.test/?q=München"), &[]).is_ok());
    }

    /// `shown` is safe for any string: no user part, no query value, no fragment, valid or not.
    #[test]
    fn shown_hides_the_user_the_query_and_the_fragment_of_any_string() {
        assert_eq!(shown("https://h.test/x?key=KEY"), "https://h.test/x?...");
        assert_eq!(shown("https://h.test/x#frag-SECRET"), "https://h.test/x");
        assert_eq!(shown("https://user:PASS@h.test/x?k=1#f"), "https://h.test/x?...");
        assert_eq!(shown("https://user:PASS@h.test"), "https://h.test");
        for text in ["", "PASS@h.test?k=KEY", "user:PASS@h.test#KEY", "?KEY=1", "https://"] {
            let out = shown(text);
            assert!(!out.contains("PASS") && !out.contains("KEY"), "{text:?} shown as {out:?}");
        }
    }

    /// A password may hold `/`, `?` and `#`: the user part ends at the last `@` of the whole rest of the address, so none of
    /// the three strings is taken for the end of the host. An `@` in the path counts as the same kind of mark, so the host
    /// is hidden too: rather too much than too little.
    #[test]
    fn shown_hides_a_password_with_a_slash_a_question_mark_or_a_hash() {
        assert_eq!(shown("https://user:PW/ONE@h.test/x"), "https://h.test/x");
        assert_eq!(shown("https://user:PW?ONE@h.test/x?k=1"), "https://h.test/x?...");
        assert_eq!(shown("https://user:PW#ONE@h.test/x#f"), "https://h.test/x");
        let out = shown("https://user:PW/ONE?TWO#THREE@h.test/x?k=KEY");
        assert_eq!(out, "https://h.test/x?...");
        assert!(!out.contains("ONE") && !out.contains("TWO") && !out.contains("THREE"), "{out}");
        assert_eq!(shown("https://h.test/a@b"), "https://b", "an `@` in the path hides the host too");
    }

    /// The limits of a caller are cut to the most before a deadline is made: a time that is too long for `Instant` panics
    /// otherwise. The lookup gives no address, so the request ends at once with `NoConnection`.
    #[test]
    fn a_limit_too_large_is_cut_before_the_deadline_is_made() {
        let lookup: Lookup = Arc::new(|_: &str, _: u16| Ok(Vec::new()));
        let config = Config { lookup: Some(lookup), ..Config::default() };
        let limits = Limits { time: Duration::MAX, size: u64::MAX };
        let out = get("https://h.test/", &[], limits, &config);
        assert!(matches!(out, Err(Failure::NoConnection(_))), "{out:?}");
    }

    /// The answer shows its header names and the size of its body, never a header value or the body.
    #[test]
    fn the_debug_of_an_answer_holds_no_header_value_and_no_body() {
        let response = Response {
            status: 200,
            headers: vec![("x-token".to_string(), "HEADER-SECRET".to_string())],
            body: b"BODY-SECRET".to_vec(),
        };
        let text = format!("{response:?}");
        assert!(!text.contains("HEADER-SECRET") && !text.contains("BODY-SECRET"), "{text}");
        assert!(text.contains("x-token") && text.contains("200"), "{text}");
    }

    /// `check` is the one rule of an address and its headers: the client and the fake use it.
    #[test]
    fn check_refuses_a_password_and_takes_any_case_of_https() {
        let none: &[(String, String)] = &[];
        assert!(matches!(check("https://user:PASS@h.test/", none), Err(Failure::Invalid(_))));
        assert!(matches!(check("HTTPS://h.test/", none), Ok(())));
        assert!(matches!(check("http://h.test/", none), Ok(())), "http to a name is checked when it is resolved");
        let bad = [("X-Token".to_string(), "a\nb".to_string())];
        assert!(matches!(check("https://h.test/", &bad), Err(Failure::Invalid(_))));
    }

    /// `home_network` is the one rule of the addresses `http` reaches: this machine, the private IPv4 ranges, link-local and
    /// the unique local IPv6 addresses. The edges of each range are on both sides; an IPv4 address written as IPv6 is its
    /// IPv4 part. The table is written from the ranges, not from the function.
    #[test]
    fn home_network_is_the_private_ranges_with_their_edges() {
        let home = [
            "127.0.0.0",
            "127.255.255.255",
            "10.0.0.0",
            "10.255.255.255",
            "172.16.0.0",
            "172.31.255.255",
            "192.168.0.0",
            "192.168.255.255",
            "169.254.0.0",
            "169.254.255.255",
            "::1",
            "fe80::",
            "febf:ffff::1",
            "fc00::",
            "fdff:ffff::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.20",
            "::ffff:10.0.0.1",
        ];
        let not_home = [
            "0.0.0.0",
            "9.255.255.255",
            "11.0.0.0",
            "126.255.255.255",
            "128.0.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "100.64.0.0",
            "100.127.255.255",
            "8.8.8.8",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "fe7f:ffff::1",
            "fec0::",
            "fbff:ffff::1",
            "fe00::",
            "::127.0.0.1",
            "::192.168.1.20",
            "64:ff9b::c0a8:101",
            "2002:c0a8:101::1",
            "2001:db8::1",
            "::ffff:8.8.8.8",
            "::ffff:100.64.0.1",
            "ff02::1",
        ];
        for text in home {
            let ip: std::net::IpAddr = text.parse().unwrap();
            assert!(home_network(ip), "{text} is in the home network");
        }
        for text in not_home {
            let ip: std::net::IpAddr = text.parse().unwrap();
            assert!(!home_network(ip), "{text} is not in the home network");
        }
    }

    /// An address of `http` is checked here when it is a literal address; a name is resolved later, by `Resolve`.
    #[test]
    fn check_allows_http_to_the_home_network_only_for_literal_addresses() {
        let none: &[(String, String)] = &[];
        assert!(check("http://192.168.1.20:8123/api", none).is_ok());
        assert!(check("http://homeassistant.local:8123/api", none).is_ok(), "a name is checked when it is resolved");
        assert!(check("http://[::1]:8080/", none).is_ok());
        assert!(matches!(
            check("http://8.8.8.8/", none),
            Err(Failure::NotAllowed(reason)) if reason == PLAIN_HTTP
        ));
        assert!(matches!(check("http://[2001:db8::1]/", none), Err(Failure::NotAllowed(_))));
        assert!(matches!(
            check("ftp://h.test/", none),
            Err(Failure::NotAllowed(reason)) if reason == "only https and http are allowed"
        ));
        assert!(matches!(check("http://user:PASS@192.168.1.20/", none), Err(Failure::Invalid(_))));
        assert!(matches!(check("http://192.168.1.20:99999/", none), Err(Failure::Invalid(_))));
    }

    /// The default port is 80 for `http` and 443 for `https`; `h` and `h:80` are one host of `http`.
    #[test]
    fn host_and_port_takes_the_default_port_of_each_scheme() {
        assert_eq!(host_and_port("http://H.test/x"), host_and_port("http://h.test:80/y"));
        assert_ne!(host_and_port("http://h.test/"), host_and_port("https://h.test/"));
        assert_eq!(host_and_port("http://[::1]/"), "[::1]:80");
    }

    /// `h` and `h:443` are one host: the key of the per-host limit of the pool.
    #[test]
    fn host_and_port_takes_the_default_port_and_case() {
        assert_eq!(host_and_port("https://H.test/x"), host_and_port("https://h.test:443/y?k=1"));
        assert_ne!(host_and_port("https://h.test:8443/"), host_and_port("https://h.test/"));
    }
}
