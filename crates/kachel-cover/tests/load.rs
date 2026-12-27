//! The loader of the covers (ADR 0104, #274) against a TLS server of the test on 127.0.0.1. No test reaches the
//! internet: the roots of the server's certificate are given by the test, and a plain `http` listener counts the
//! connections that must never happen.

use kachel_cover::{load, Config, CoverError};
// The ring provider is deprecated by rustls only for post-quantum key exchange; the test server does not need it.
#[allow(deprecated)]
use rustls::crypto::ring::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use ureq::tls::{Certificate, RootCerts};

const PNG: &[u8] = include_bytes!("../../../examples/bar/pill.png");
const JPEG: &[u8] = include_bytes!("../../kachel-image/tests/files/baseline.jpg");
const MIB: usize = 1 << 20;

/// The test's server: `base` is its https address, `http` the plain address whose connections must stay at 0.
struct Site {
    base: String,
    http: String,
    tls_hits: Arc<AtomicUsize>,
    plain_hits: Arc<AtomicUsize>,
    cert_pem: String,
    /// The head of each request that the TLS server got, in order.
    heads: Arc<Mutex<Vec<String>>>,
}

impl Site {
    #[allow(deprecated)]
    fn start() -> Site {
        let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let der = CertificateDer::from(cert.cert.der().to_vec());
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der], key)
            .unwrap();
        let config = Arc::new(config);
        let tls = TcpListener::bind("127.0.0.1:0").unwrap();
        let plain = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("https://{}", tls.local_addr().unwrap());
        let http = format!("http://{}", plain.local_addr().unwrap());
        let tls_hits = Arc::new(AtomicUsize::new(0));
        let plain_hits = Arc::new(AtomicUsize::new(0));
        let heads = Arc::new(Mutex::new(Vec::new()));
        {
            let (hits, base, http, heads) = (tls_hits.clone(), base.clone(), http.clone(), heads.clone());
            thread::spawn(move || {
                for tcp in tls.incoming().flatten() {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let (config, base, http, heads) = (config.clone(), base.clone(), http.clone(), heads.clone());
                    thread::spawn(move || serve_tls(tcp, config, &base, &http, &heads));
                }
            });
        }
        {
            let hits = plain_hits.clone();
            thread::spawn(move || {
                for _tcp in plain.incoming().flatten() {
                    hits.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
        Site { base, http, tls_hits, plain_hits, cert_pem: cert.cert.pem(), heads }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn config(&self, dir: &Path) -> Config {
        let roots = RootCerts::new_with_certs(&[Certificate::from_pem(self.cert_pem.as_bytes()).unwrap()]);
        Config { cache_dir: dir.join("covers"), roots, ..Config::default() }
    }
}

fn serve_tls(tcp: TcpStream, config: Arc<ServerConfig>, base: &str, http: &str, heads: &Mutex<Vec<String>>) {
    let Ok(conn) = ServerConnection::new(config) else { return };
    let mut tls = StreamOwned::new(conn, tcp);
    let Some((path, head)) = request_head(&mut tls) else { return };
    heads.lock().unwrap().push(head);
    let _ = route(&mut tls, &path, base, http);
}

/// The path of the request line and the whole head; the head is read byte by byte, since the body is never read.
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

fn respond(w: &mut impl Write, status: &str, kind: &str, body: &[u8]) -> std::io::Result<()> {
    head(w, status, &[("Content-Type", kind.to_string()), ("Content-Length", body.len().to_string())])?;
    w.write_all(body)?;
    w.flush()
}

fn redirect(w: &mut impl Write, location: String) -> std::io::Result<()> {
    head(w, "302 Found", &[("Location", location), ("Content-Length", "0".to_string())])
}

fn route(w: &mut impl Write, path: &str, base: &str, http: &str) -> std::io::Result<()> {
    match path {
        "/png" | "/png2" => respond(w, "200 OK", "image/png", PNG),
        "/jpg" => respond(w, "200 OK", "image/jpeg", JPEG),
        // Five MiB with a length, five MiB without one (the end is the close of the connection).
        "/big-length" => respond(w, "200 OK", "image/png", &vec![0u8; 5 * MIB]),
        "/big-chunked" => head(w, "200 OK", &[("Content-Type", "image/png".to_string())]).and_then(|_| {
            w.write_all(&vec![0u8; 5 * MIB])?;
            w.flush()
        }),
        // A byte every 100 ms, with no end: only the time limit of the loader ends it.
        "/drip" => {
            head(w, "200 OK", &[("Content-Type", "image/png".to_string())])?;
            loop {
                w.write_all(b"x")?;
                w.flush()?;
                thread::sleep(Duration::from_millis(100));
            }
        }
        // A header that asks for a huge picture: it must be refused by its size, before any pixel is made.
        "/bomb" => respond(w, "200 OK", "image/png", &png_header(30000, 30000)),
        "/bomb-jpg" => respond(w, "200 OK", "image/jpeg", &jpeg_header(30000, 30000)),
        "/broken" => {
            let mut body = b"\x89PNG\r\n\x1a\n".to_vec();
            body.extend_from_slice(b"not really a picture");
            respond(w, "200 OK", "image/png", &body)
        }
        "/to-https" => redirect(w, format!("{base}/png")),
        "/rel" => redirect(w, "/jpg".to_string()),
        "/to-http" => redirect(w, format!("{http}/png")),
        "/loop" => redirect(w, "/loop".to_string()),
        // Each hop takes 60 % of the test's time limit before it redirects to the next one.
        "/hop" => {
            thread::sleep(Duration::from_millis(600));
            redirect(w, format!("{base}/hop"))
        }
        _ => respond(w, "404 Not Found", "text/plain", b""),
    }
}

/// The signature and the header chunk of a PNG of `width` x `height`, and nothing after it.
fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 2, 0, 0, 0]);
    let crc = crc32(&out[12..]);
    out.extend_from_slice(&crc.to_be_bytes());
    out
}

/// A three-component JPEG of `width` x `height` with the tables and the scan header a decoder reads before any pixel,
/// and no scan data: a picture that is only its size. The tables hold one symbol each.
fn jpeg_header(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    out.extend_from_slice(&[0xff, 0xdb, 0x00, 0x43, 0x00]); // DQT 0: 64 ones
    out.extend_from_slice(&[1; 64]);
    for class in [0x00u8, 0x10] {
        out.extend_from_slice(&[0xff, 0xc4, 0x00, 0x14, class, 1]); // DHT: one code of length 1
        out.extend_from_slice(&[0; 15]);
        out.push(0);
    }
    out.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 8]); // SOF0: 8 bits, the size, three components
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0]);
    out.extend_from_slice(&[0xff, 0xda, 0x00, 0x0c, 3, 1, 0x00, 2, 0x00, 3, 0x00, 0, 0x3f, 0]); // SOS
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

/// The CRC-32 of PNG chunks (the polynomial 0xedb88320, bit by bit: this is only for the test's header).
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// An empty directory of the test, under the temporary directory of the run (not /tmp, which is RAM).
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kc-cover-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn set_age(path: &Path, hours: u64) {
    let when = SystemTime::now() - Duration::from_secs(hours * 3600);
    fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
}

#[test]
fn a_good_png_and_a_good_jpeg_are_cached_with_their_extension() {
    let site = Site::start();
    let dir = scratch("pictures");
    let config = site.config(&dir);
    let png = load(&site.url("/png"), &config).unwrap();
    assert_eq!(png.extension().and_then(|e| e.to_str()), Some("png"));
    assert_eq!(fs::read(&png).unwrap(), PNG);
    let jpg = load(&site.url("/jpg"), &config).unwrap();
    assert_eq!(jpg.extension().and_then(|e| e.to_str()), Some("jpg"));
    assert_eq!(fs::read(&jpg).unwrap(), JPEG);
    let mode = fs::metadata(&config.cache_dir).unwrap().permissions();
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o700);
}

#[test]
fn a_second_load_is_a_hit_and_makes_no_connection() {
    let site = Site::start();
    let config = site.config(&scratch("hit"));
    let first = load(&site.url("/png"), &config).unwrap();
    assert_eq!(site.tls_hits.load(Ordering::SeqCst), 1);
    let second = load(&site.url("/png"), &config).unwrap();
    assert_eq!(first, second);
    assert_eq!(site.tls_hits.load(Ordering::SeqCst), 1, "a hit must not connect");
}

#[test]
fn a_body_over_the_limit_is_refused_with_and_without_content_length() {
    let site = Site::start();
    let config = site.config(&scratch("large"));
    assert!(matches!(load(&site.url("/big-length"), &config), Err(CoverError::TooLarge)));
    assert!(matches!(load(&site.url("/big-chunked"), &config), Err(CoverError::TooLarge)));
}

#[test]
fn a_body_that_drips_ends_at_the_time_limit() {
    let site = Site::start();
    let mut config = site.config(&scratch("slow"));
    config.timeout = Duration::from_secs(1);
    let started = Instant::now();
    let result = load(&site.url("/drip"), &config);
    let took = started.elapsed();
    assert!(matches!(result, Err(CoverError::Timeout)), "got {result:?}");
    assert!(took >= Duration::from_millis(900) && took < Duration::from_secs(5), "took {took:?}");
}

#[test]
fn a_broken_picture_is_refused() {
    let site = Site::start();
    let config = site.config(&scratch("broken"));
    assert!(matches!(load(&site.url("/broken"), &config), Err(CoverError::Broken(_))));
}

#[test]
fn a_picture_with_a_huge_header_is_refused_by_its_size_before_it_is_decoded() {
    let site = Site::start();
    let config = site.config(&scratch("bomb"));
    let result = load(&site.url("/bomb"), &config);
    match result {
        Err(CoverError::Broken(reason)) => assert!(reason.contains("30000 x 30000"), "got {reason}"),
        other => panic!("got {other:?}"),
    }
    assert!(!config.cache_dir.exists() || fs::read_dir(&config.cache_dir).unwrap().next().is_none());
}

#[test]
fn a_jpeg_with_a_huge_header_is_refused_by_its_size_before_it_is_decoded() {
    let site = Site::start();
    let config = site.config(&scratch("bomb-jpg"));
    match load(&site.url("/bomb-jpg"), &config) {
        Err(CoverError::Broken(reason)) => assert!(reason.contains("30000 x 30000"), "got {reason}"),
        other => panic!("got {other:?}"),
    }
}

#[test]
fn the_time_limit_holds_for_the_whole_load_with_its_redirects() {
    let site = Site::start();
    let mut config = site.config(&scratch("deadline"));
    config.timeout = Duration::from_secs(1);
    let started = Instant::now();
    let result = load(&site.url("/hop"), &config);
    let took = started.elapsed();
    assert!(matches!(result, Err(CoverError::Timeout)), "got {result:?}");
    assert!(took < Duration::from_secs(3), "took {took:?}");
}

#[test]
fn a_request_carries_only_the_user_agent_of_the_program() {
    let site = Site::start();
    let config = site.config(&scratch("headers"));
    load(&site.url("/png"), &config).unwrap();
    let heads = site.heads.lock().unwrap();
    let head = heads.last().expect("one request was made").to_ascii_lowercase();
    assert!(head.contains("\r\nuser-agent: kachel\r\n"), "got {head}");
    assert!(!head.contains("\r\ncookie:") && !head.contains("\r\nreferer:"), "got {head}");
}

#[test]
fn the_cache_byte_limit_deletes_the_oldest_file() {
    let site = Site::start();
    let mut config = site.config(&scratch("bytes"));
    fs::create_dir_all(&config.cache_dir).unwrap();
    let oldest = config.cache_dir.join(format!("{:032x}.png", 1));
    fs::write(&oldest, vec![0u8; 1000]).unwrap();
    set_age(&oldest, 3);
    config.max_cache_bytes = PNG.len() as u64 + 10;
    let added = load(&site.url("/png"), &config).unwrap();
    assert!(!oldest.exists(), "the oldest file must go when the cache is over its byte limit");
    assert!(added.exists());
}

#[test]
fn a_status_other_than_200_is_refused() {
    let site = Site::start();
    let config = site.config(&scratch("status"));
    assert!(matches!(load(&site.url("/missing"), &config), Err(CoverError::Status(404))));
}

#[test]
fn a_redirect_to_https_is_followed_and_one_to_http_is_refused_unconnected() {
    let site = Site::start();
    let config = site.config(&scratch("redirect"));
    assert!(load(&site.url("/to-https"), &config).is_ok());
    assert!(load(&site.url("/rel"), &config).is_ok());
    let result = load(&site.url("/to-http"), &config);
    assert!(matches!(result, Err(CoverError::Redirect(_))), "got {result:?}");
    assert_eq!(site.plain_hits.load(Ordering::SeqCst), 0, "the http target must never be connected");
}

#[test]
fn a_redirect_loop_ends() {
    let site = Site::start();
    let config = site.config(&scratch("loop"));
    let result = load(&site.url("/loop"), &config);
    assert!(matches!(result, Err(CoverError::Redirect(_))), "got {result:?}");
}

#[test]
fn a_certificate_that_is_not_trusted_is_refused() {
    let site = Site::start();
    let mut config = site.config(&scratch("untrusted"));
    config.roots = RootCerts::WebPki;
    let result = load(&site.url("/png"), &config);
    assert!(matches!(result, Err(CoverError::Network(_))), "got {result:?}");
}

#[test]
fn an_address_with_a_user_or_a_password_and_an_address_that_is_not_https_are_refused_unconnected() {
    let site = Site::start();
    let config = site.config(&scratch("address"));
    let with_user = site.base.replacen("https://", "https://user:secret@", 1) + "/png";
    assert!(matches!(load(&with_user, &config), Err(CoverError::Credentials)));
    assert!(matches!(load(&format!("{}/png", site.http), &config), Err(CoverError::NotHttps)));
    assert_eq!(site.tls_hits.load(Ordering::SeqCst), 0);
    assert_eq!(site.plain_hits.load(Ordering::SeqCst), 0);
}

#[test]
fn a_cached_file_that_does_not_decode_is_loaded_again() {
    let site = Site::start();
    let config = site.config(&scratch("damaged"));
    let path = load(&site.url("/png"), &config).unwrap();
    fs::write(&path, b"damaged").unwrap();
    let again = load(&site.url("/png"), &config).unwrap();
    assert_eq!(site.tls_hits.load(Ordering::SeqCst), 2);
    assert_eq!(fs::read(&again).unwrap(), PNG);
}

#[test]
fn the_cache_limit_deletes_the_oldest_file_and_leaves_a_foreign_one() {
    let site = Site::start();
    let dir = scratch("evict");
    let mut config = site.config(&dir);
    fs::create_dir_all(&config.cache_dir).unwrap();
    let oldest = config.cache_dir.join(format!("{:032x}.png", 1));
    let newer = config.cache_dir.join(format!("{:032x}.png", 2));
    let foreign = config.cache_dir.join("notes.txt");
    for (path, hours) in [(&oldest, 3), (&newer, 2), (&foreign, 10)] {
        fs::write(path, PNG).unwrap();
        set_age(path, hours);
    }
    config.max_files = 2;
    let added = load(&site.url("/png"), &config).unwrap();
    assert!(!oldest.exists(), "the oldest own file must go");
    assert!(newer.exists());
    assert!(added.exists());
    assert!(foreign.exists(), "a file that is not of the cache's name pattern is never deleted");
}

#[test]
fn a_hit_renews_the_time_of_its_file() {
    let site = Site::start();
    let mut config = site.config(&scratch("renew"));
    config.max_files = 2;
    let png = load(&site.url("/png"), &config).unwrap();
    let jpg = load(&site.url("/jpg"), &config).unwrap();
    // Set the ages apart: two loads within one clock tick would tie, and the order of a tie is not defined.
    set_age(&png, 3);
    set_age(&jpg, 2);
    assert_eq!(load(&site.url("/png"), &config).unwrap(), png);
    let next = load(&site.url("/png2"), &config).unwrap();
    assert!(png.exists(), "the file used last-but-one must stay");
    assert!(!jpg.exists(), "the file used longest ago must go");
    assert!(next.exists());
}
