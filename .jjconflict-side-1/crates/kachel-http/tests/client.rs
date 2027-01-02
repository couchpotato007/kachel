//! The client against a TLS server on 127.0.0.1 with a certificate of the test. No test reaches the internet; the roots
//! are the test's certificate, except in the test of an untrusted certificate.

use kachel_http::{get, request, Config, Failure, Limits, Method};
use std::sync::atomic::AtomicBool;
// The ring provider is deprecated by rustls only for post-quantum key exchange; the test server does not need it.
#[allow(deprecated)]
use rustls::crypto::ring::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use ureq::tls::{Certificate, RootCerts};

const MIB: usize = 1 << 20;

/// A TLS server of the test. `heads` has the head of each request it got, in order, with its host header.
struct Site {
    base: String,
    cert_pem: String,
    heads: Arc<Mutex<Vec<String>>>,
}

impl Site {
    fn start(name: &str) -> Site {
        let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string(), "localhost".to_string()]).unwrap();
        let der = CertificateDer::from(cert.cert.der().to_vec());
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));
        #[allow(deprecated)]
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der], key)
            .unwrap();
        let config = Arc::new(config);
        let tls = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("https://{}", tls.local_addr().unwrap());
        let heads = Arc::new(Mutex::new(Vec::new()));
        let (name, base2, heads2) = (name.to_string(), base.clone(), heads.clone());
        thread::spawn(move || {
            for tcp in tls.incoming().flatten() {
                let (config, base, heads, name) = (config.clone(), base2.clone(), heads2.clone(), name.clone());
                thread::spawn(move || serve(tcp, config, &name, &base, &heads));
            }
        });
        Site { base, cert_pem: cert.cert.pem(), heads }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn config(&self) -> Config {
        let roots = RootCerts::new_with_certs(&[Certificate::from_pem(self.cert_pem.as_bytes()).unwrap()]);
        Config { roots, lookup: None }
    }
}

fn serve(tcp: TcpStream, config: Arc<ServerConfig>, name: &str, base: &str, heads: &Mutex<Vec<String>>) {
    let Ok(conn) = ServerConnection::new(config) else { return };
    let mut tls = StreamOwned::new(conn, tcp);
    let Some((path, head)) = request_head(&mut tls) else { return };
    heads.lock().unwrap().push(head);
    let _ = route(&mut tls, &path, name, base);
}

/// The path of the request line and the whole head; the head is read byte by byte, since no body is read.
fn request_head(stream: &mut impl Read) -> Option<(String, String)> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 || head.len() > 8192 {
            return None;
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&head).to_string();
    let path = text.lines().next()?.split_whitespace().nth(1)?.to_string();
    Some((path, text))
}

fn head(w: &mut impl Write, status: &str, headers: &[(&str, String)]) -> std::io::Result<()> {
    let mut text = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str("\r\n");
    w.write_all(text.as_bytes())?;
    w.flush()
}

fn respond(w: &mut impl Write, status: &str, body: &[u8]) -> std::io::Result<()> {
    head(w, status, &[("Content-Type", "text/plain".to_string()), ("Content-Length", body.len().to_string())])?;
    w.write_all(body)?;
    w.flush()
}

fn route(w: &mut impl Write, path: &str, name: &str, base: &str) -> std::io::Result<()> {
    match path {
        "/text" => respond(w, "200 OK", b"hello"),
        "/missing" => respond(w, "404 Not Found", b"gone"),
        "/binary" => respond(w, "200 OK", &[0xff, 0xfe, 0x00]),
        "/big" => respond(w, "200 OK", &vec![b'a'; 2 * MIB]),
        "/slow" => {
            thread::sleep(Duration::from_secs(3));
            respond(w, "200 OK", b"late")
        }
        "/redirect-here" => {
            head(w, "302 Found", &[("Location", format!("{base}/text")), ("Content-Length", "0".into())])
        }
        // The same server under another host name: the certificate names both.
        "/redirect-other" => {
            let port = base.trim_start_matches("https://127.0.0.1");
            head(
                w,
                "302 Found",
                &[("Location", format!("https://localhost{port}/text")), ("Content-Length", "0".into())],
            )
        }
        "/redirect-http" => {
            head(w, "302 Found", &[("Location", "http://127.0.0.1:9/text".into()), ("Content-Length", "0".into())])
        }
        "/loop" => head(w, "302 Found", &[("Location", format!("{base}/loop")), ("Content-Length", "0".into())]),
        "/hop" => head(w, "302 Found", &[("Location", format!("{base}/hop")), ("Content-Length", "0".into())]),
        _ => {
            let _ = name;
            respond(w, "404 Not Found", b"no such path")
        }
    }
}

fn limits(seconds: u64, size: u64) -> Limits {
    Limits { time: Duration::from_secs(seconds), size }
}

fn header(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

#[test]
fn a_text_answer_has_its_status_headers_and_body() {
    let site = Site::start("text");
    let answer = get(&site.url("/text"), &[], limits(10, MIB as u64), &site.config()).expect("the answer comes");
    assert_eq!(answer.status, 200);
    assert_eq!(answer.body, b"hello");
    assert!(answer.headers.iter().any(|(n, v)| n == "content-type" && v == "text/plain"), "names are lower case");
}

#[test]
fn a_status_outside_200_to_299_is_an_answer() {
    let site = Site::start("missing");
    let answer = get(&site.url("/missing"), &[], limits(10, MIB as u64), &site.config()).expect("an answer");
    assert_eq!(answer.status, 404);
    assert_eq!(answer.body, b"gone");
}

#[test]
fn the_headers_of_the_program_are_sent() {
    let site = Site::start("headers");
    let headers = [header("Authorization", "Bearer secret-token")];
    get(&site.url("/text"), &headers, limits(10, MIB as u64), &site.config()).expect("an answer");
    let heads = site.heads.lock().unwrap();
    // ureq writes the names in lower case.
    let head = heads.last().unwrap().to_ascii_lowercase();
    assert!(head.contains("authorization: bearer secret-token"));
    assert!(head.contains("user-agent: kachel"));
}

#[test]
fn a_redirect_to_the_same_host_is_followed_with_the_headers() {
    let site = Site::start("same");
    let headers = [header("X-Key", "k")];
    let answer = get(&site.url("/redirect-here"), &headers, limits(10, MIB as u64), &site.config()).expect("an answer");
    assert_eq!(answer.body, b"hello");
    assert_eq!(site.heads.lock().unwrap().len(), 2);
    assert!(site.heads.lock().unwrap()[1].to_ascii_lowercase().contains("x-key: k"));
}

#[test]
fn a_redirect_to_another_host_gets_no_headers_of_the_program() {
    let site = Site::start("other");
    let headers = [header("Authorization", "Bearer other-secret")];
    // The target is `https://localhost:PORT`: another host name than the first address.
    let result = get(&site.url("/redirect-other"), &headers, limits(10, MIB as u64), &site.config());
    assert_eq!(result.expect("the other host answers").body, b"hello");
    let heads = site.heads.lock().unwrap();
    assert_eq!(heads.len(), 2, "the redirect was followed");
    assert!(heads[0].to_ascii_lowercase().contains("authorization: bearer other-secret"), "the first host gets it");
    assert!(!heads[1].to_ascii_lowercase().contains("authorization"), "the other host gets no header of the program");
}

#[test]
fn a_redirect_to_http_is_refused() {
    let site = Site::start("http");
    let result = get(&site.url("/redirect-http"), &[], limits(10, MIB as u64), &site.config());
    assert!(matches!(result, Err(Failure::NotAllowed(_))), "got {result:?}");
}

#[test]
fn a_fourth_redirect_is_refused() {
    let site = Site::start("hops");
    let result = get(&site.url("/hop"), &[], limits(10, MIB as u64), &site.config());
    assert!(matches!(result, Err(Failure::NotAllowed(_))), "got {result:?}");
    assert_eq!(site.heads.lock().unwrap().len(), 4, "one request and three redirects");
}

#[test]
fn an_address_that_is_neither_https_nor_http_is_refused_before_any_request() {
    let site = Site::start("scheme");
    let result = get("ftp://127.0.0.1/text", &[], limits(10, MIB as u64), &site.config());
    assert!(
        matches!(result, Err(Failure::NotAllowed(ref r)) if r == "only https and http are allowed"),
        "got {result:?}"
    );
    assert!(site.heads.lock().unwrap().is_empty());
}

#[test]
fn an_address_with_a_password_or_a_bad_header_is_invalid() {
    let site = Site::start("invalid");
    let result = get("https://user:pw@127.0.0.1:1/x", &[], limits(10, MIB as u64), &site.config());
    assert!(matches!(result, Err(Failure::Invalid(_))), "got {result:?}");
    let result = get(&site.url("/text"), &[header("X-Bad", "a\r\nb")], limits(10, MIB as u64), &site.config());
    assert!(matches!(result, Err(Failure::Invalid(_))), "got {result:?}");
}

#[test]
fn a_body_over_the_size_limit_is_too_large() {
    let site = Site::start("big");
    let result = get(&site.url("/big"), &[], limits(10, MIB as u64), &site.config());
    assert_eq!(result, Err(Failure::TooLarge));
}

#[test]
fn a_binary_body_is_kept_as_bytes() {
    let site = Site::start("binary");
    let answer = get(&site.url("/binary"), &[], limits(10, MIB as u64), &site.config()).expect("an answer");
    assert_eq!(answer.body, vec![0xff, 0xfe, 0x00]);
}

#[test]
fn a_slow_server_times_out_and_a_quick_one_still_answers() {
    let site = Site::start("slow");
    let started = Instant::now();
    let slow = get(&site.url("/slow"), &[], limits(1, MIB as u64), &site.config());
    assert_eq!(slow, Err(Failure::TimedOut));
    assert!(started.elapsed() < Duration::from_secs(3), "the limit of time is kept");
    let quick = get(&site.url("/text"), &[], limits(10, MIB as u64), &site.config()).expect("the quick answer");
    assert_eq!(quick.body, b"hello");
}

#[test]
fn an_untrusted_certificate_is_refused() {
    let site = Site::start("trust");
    let config = Config { roots: RootCerts::WebPki, lookup: None };
    let result = get(&site.url("/text"), &[], limits(10, MIB as u64), &config);
    assert!(matches!(result, Err(Failure::NotTrusted(_))), "got {result:?}");
}

#[test]
fn a_failure_text_and_a_headers_never_show_the_secrets() {
    let site = Site::start("secrets");
    let secret = "s3cret-value";
    let url = format!("{}/missing?key={secret}", site.base);
    let result = get(&url, &[header("Authorization", secret)], limits(10, MIB as u64), &site.config());
    let text = format!("{result:?}");
    assert!(!text.contains(secret), "no secret in the answer: {text}");
    let failed = get(
        &format!("https://127.0.0.1:1/x?key={secret}"),
        &[header("Authorization", secret)],
        limits(2, 10),
        &site.config(),
    );
    let text = format!("{failed:?}");
    assert!(!text.contains(secret), "no secret in a failure: {text}");
    assert!(!kachel_http::shown(&url).contains(secret));
}

// ---- #343: methods, bodies, `http` to the home network, and the addresses of the resolver ----

/// A plain HTTP server on 127.0.0.1. `seen` has the head and the body of each request it got, in order.
struct Plain {
    base: String,
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Plain {
    /// `tls_base` is the address of a TLS site of the test, where `/to-tls` redirects.
    fn start(tls_base: &str) -> Plain {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (seen2, tls_base) = (seen.clone(), tls_base.to_string());
        thread::spawn(move || {
            for mut tcp in listener.incoming().flatten() {
                let (seen, tls_base, own) = (seen2.clone(), tls_base.clone(), port);
                thread::spawn(move || {
                    let Some((head, body)) = read_message(&mut tcp) else { return };
                    seen.lock().unwrap().push(format!("{head}\n\n{body}"));
                    let path = head.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("").to_string();
                    let method = head.split_whitespace().next().unwrap_or("").to_uppercase();
                    let content_type = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-type: ").or_else(|| l.strip_prefix("Content-Type: ")))
                        .unwrap_or("-")
                        .to_string();
                    let _ = match path.as_str() {
                        "/text" => plain_head(&mut tcp, "200 OK", &[("Content-Length", "5".into())])
                            .and_then(|_| tcp.write_all(b"hello")),
                        "/echo" => {
                            let text = format!("{method} {content_type} {body}");
                            plain_head(&mut tcp, "200 OK", &[("Content-Length", text.len().to_string())])
                                .and_then(|_| tcp.write_all(text.as_bytes()))
                        }
                        "/closed" => Ok(()), // no answer: the connection ends
                        "/redirect-here" => plain_head(
                            &mut tcp,
                            "302 Found",
                            &[("Location", "/text".into()), ("Content-Length", "0".into())],
                        ),
                        "/to-tls" => plain_head(
                            &mut tcp,
                            "302 Found",
                            &[("Location", format!("{tls_base}/text")), ("Content-Length", "0".into())],
                        ),
                        "/to-public" => plain_head(
                            &mut tcp,
                            "302 Found",
                            &[("Location", "http://pub.test/text".into()), ("Content-Length", "0".into())],
                        ),
                        "/to-flip" => plain_head(
                            &mut tcp,
                            "302 Found",
                            &[("Location", format!("http://flip.test:{own}/text")), ("Content-Length", "0".into())],
                        ),
                        _ => plain_head(&mut tcp, "404 Not Found", &[("Content-Length", "0".into())]),
                    };
                });
            }
        });
        Plain { base: format!("http://127.0.0.1:{port}"), port, seen }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

/// The head and the body of one request (the body by its `Content-Length`, the head in lower case), or `None` when the
/// connection ends first.
fn read_message(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 || head.len() > 8192 {
            return None;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_lowercase();
    let length: usize =
        head.lines().find_map(|l| l.strip_prefix("content-length: ")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).ok()?;
    Some((head, String::from_utf8_lossy(&body).to_string()))
}

fn plain_head(w: &mut impl Write, status: &str, headers: &[(&str, String)]) -> std::io::Result<()> {
    let mut text = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str("\r\n");
    w.write_all(text.as_bytes())
}

/// A lookup of the test: `map` gives the answer of a name, the first time and the later ones (the answers of the list are
/// turns, the last one repeats). Every lookup is counted in `calls`.
fn lookup_of(map: Vec<(&'static str, Vec<Vec<&'static str>>)>) -> (kachel_http::Lookup, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let calls2 = calls.clone();
    let lookup: kachel_http::Lookup = Arc::new(move |host: &str, port: u16| {
        calls2.lock().unwrap().push(host.to_string());
        let turns = map.iter().find(|(name, _)| *name == host).map(|(_, turns)| turns.clone()).unwrap_or_default();
        let seen = calls2.lock().unwrap().iter().filter(|h| h.as_str() == host).count();
        // A literal address is its own answer, as the system resolver gives it; a name not in `map` has none.
        if host.parse::<std::net::IpAddr>().is_ok() {
            return Ok(vec![std::net::SocketAddr::new(host.parse().unwrap(), port)]);
        }
        let answer = turns.get(seen - 1).or(turns.last()).cloned().unwrap_or_default();
        Ok(answer.iter().map(|ip| std::net::SocketAddr::new(ip.parse().unwrap(), port)).collect())
    });
    (lookup, calls)
}

fn with_lookup(lookup: kachel_http::Lookup) -> Config {
    Config { roots: RootCerts::WebPki, lookup: Some(lookup) }
}

#[test]
fn each_method_sends_its_body_once_and_the_answer_has_its_status() {
    let site = Site::start("methods");
    let plain = Plain::start(&site.base);
    let config = site.config();
    let json = [("Content-Type", "application/json")].map(|(n, v)| header(n, v));
    for (method, text) in [(Method::Post, "first"), (Method::Put, "second"), (Method::Patch, "third")] {
        let headers = vec![header("Content-Type", "text/plain; charset=utf-8")];
        let result = request(
            method,
            &plain.url("/echo"),
            &headers,
            Some(text.as_bytes()),
            limits(10, MIB as u64),
            &config,
            &AtomicBool::new(false),
        );
        let res = result.unwrap_or_else(|e| panic!("{method:?}: {e:?}"));
        assert_eq!(res.status, 200);
        let body = String::from_utf8(res.body).unwrap();
        assert_eq!(body, format!("{} text/plain; charset=utf-8 {text}", method.as_str()));
    }
    let res = request(
        Method::Post,
        &plain.url("/echo"),
        &json,
        Some(b"{\"a\":1}"),
        limits(10, MIB as u64),
        &config,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(String::from_utf8(res.body).unwrap(), "POST application/json {\"a\":1}");
    let res = request(
        Method::Delete,
        &plain.url("/echo"),
        &[],
        None,
        limits(10, MIB as u64),
        &config,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(String::from_utf8(res.body).unwrap(), "DELETE - ");
    assert_eq!(plain.count(), 5, "one request for each call");
}

#[test]
fn a_request_that_gets_no_answer_is_sent_once_and_not_repeated() {
    let plain = Plain::start("https://127.0.0.1:9");
    let config = Config::default();
    let result = request(
        Method::Post,
        &plain.url("/closed"),
        &[],
        Some(b"x"),
        limits(10, MIB as u64),
        &config,
        &AtomicBool::new(false),
    );
    assert!(matches!(result, Err(Failure::NoConnection(_))), "got {result:?}");
    assert_eq!(plain.count(), 1, "the request was sent once");
}

#[test]
fn a_post_is_not_followed_on_a_redirect() {
    let plain = Plain::start("https://127.0.0.1:9");
    let res = request(
        Method::Post,
        &plain.url("/redirect-here"),
        &[],
        Some(b"x"),
        limits(10, MIB as u64),
        &Config::default(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(res.status, 302, "a 3xx to another method is the answer");
    assert_eq!(plain.count(), 1, "no second request");
}

#[test]
fn http_reaches_this_machine_and_a_literal_public_address_is_refused_unsent() {
    let plain = Plain::start("https://127.0.0.1:9");
    let res = get(&plain.url("/text"), &[], limits(10, MIB as u64), &Config::default()).unwrap();
    assert_eq!(res.body, b"hello");
    let result = get("http://8.8.8.8/text", &[], limits(10, MIB as u64), &Config::default());
    assert!(matches!(result, Err(Failure::NotAllowed(ref r)) if r == kachel_http::PLAIN_HTTP), "got {result:?}");
}

#[test]
fn a_name_with_only_public_addresses_is_refused_and_no_socket_is_opened() {
    let plain = Plain::start("https://127.0.0.1:9");
    let (lookup, calls) = lookup_of(vec![("pub.test", vec![vec!["8.8.8.8"]])]);
    let result =
        get(&format!("http://pub.test:{}/text", plain.port), &[], limits(10, MIB as u64), &with_lookup(lookup));
    assert!(matches!(result, Err(Failure::NotAllowed(ref r)) if r == kachel_http::PLAIN_HTTP), "got {result:?}");
    assert_eq!(calls.lock().unwrap().len(), 1, "one lookup");
    assert_eq!(plain.count(), 0);
}

#[test]
fn only_the_home_addresses_of_a_name_are_connected_to() {
    let plain = Plain::start("https://127.0.0.1:9");
    let (lookup, _) = lookup_of(vec![("mixed.test", vec![vec!["8.8.8.8", "127.0.0.1"]])]);
    let res = get(&format!("http://mixed.test:{}/text", plain.port), &[], limits(10, MIB as u64), &with_lookup(lookup))
        .unwrap();
    assert_eq!(res.body, b"hello");
    assert_eq!(plain.count(), 1);
}

#[test]
fn the_address_that_is_connected_to_decides_when_the_dns_answers_again() {
    let plain = Plain::start("https://127.0.0.1:9");
    // The first answer of `flip.test` is this machine, the second (the lookup of the redirect) is the internet.
    let (lookup, calls) = lookup_of(vec![("flip.test", vec![vec!["127.0.0.1"], vec!["8.8.8.8"]])]);
    let result =
        get(&format!("http://flip.test:{}/to-flip", plain.port), &[], limits(10, MIB as u64), &with_lookup(lookup));
    assert!(matches!(result, Err(Failure::NotAllowed(ref r)) if r == kachel_http::PLAIN_HTTP), "got {result:?}");
    assert_eq!(calls.lock().unwrap().len(), 2, "one lookup for each hop");
    assert_eq!(plain.count(), 1, "the first hop was answered, the redirect to the internet was not connected to");
}

#[test]
fn a_redirect_from_http_to_a_public_name_is_refused_before_the_socket() {
    let plain = Plain::start("https://127.0.0.1:9");
    let (lookup, _) = lookup_of(vec![("pub.test", vec![vec!["8.8.8.8"]])]);
    let result = get(&plain.url("/to-public"), &[], limits(10, MIB as u64), &with_lookup(lookup));
    assert!(matches!(result, Err(Failure::NotAllowed(ref r)) if r == kachel_http::PLAIN_HTTP), "got {result:?}");
    assert_eq!(plain.count(), 1, "only the first request was sent");
}

#[test]
fn a_redirect_from_http_to_https_is_followed_without_the_headers_of_the_program() {
    let site = Site::start("upgrade");
    let plain = Plain::start(&site.base);
    let headers = vec![header("Authorization", "Bearer plain-secret")];
    let res = get(&plain.url("/to-tls"), &headers, limits(10, MIB as u64), &site.config()).unwrap();
    assert_eq!(res.body, b"hello");
    assert!(!site.heads.lock().unwrap().iter().any(|h| h.to_ascii_lowercase().contains("authorization")));
}
