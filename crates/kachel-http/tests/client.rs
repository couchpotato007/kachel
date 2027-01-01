//! The client against a TLS server on 127.0.0.1 with a certificate of the test. No test reaches the internet; the roots
//! are the test's certificate, except in the test of an untrusted certificate.

use kachel_http::{get, Config, Failure, Limits};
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
        Config { roots }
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
fn an_address_that_is_not_https_is_refused_before_any_request() {
    let site = Site::start("plain");
    let result = get("http://127.0.0.1:9/text", &[], limits(10, MIB as u64), &site.config());
    assert!(matches!(result, Err(Failure::NotAllowed(_))), "got {result:?}");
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
    let config = Config { roots: RootCerts::WebPki };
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
