//! The covers of the media players (ADR 0104, #274): a picture at an `https` address is loaded once into a cache of the
//! user, and only a PNG or a JPEG that `kachel-image` decodes is kept. Blocking: the caller runs it on its own thread.
//!
//! The client has no cookies, no referrer and no proxy from the environment; it sends `User-Agent: kachel` and nothing
//! about the user or the machine. Redirects are followed here, not by the client, so that every target is checked.

mod cache;

use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// The most bytes of a picture that is loaded (counted while reading).
pub const MAX_BODY: u64 = 4 << 20;
/// The time of a whole load, from the request to the last byte of the body.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest side of a picture in pixels; a picture with a larger header is refused before it is decoded.
pub const MAX_SIDE: u32 = 4096;
/// The most redirects that are followed.
pub const MAX_REDIRECTS: u32 = 3;
/// The most files of the cache, and the most bytes of them (the ones used longest ago go first).
pub const MAX_FILES: usize = 200;
pub const MAX_CACHE_BYTES: u64 = 64 << 20;

/// The limits and the places of a load. The real program takes `Config::default()`; the tests give their own roots and
/// short limits.
#[derive(Clone)]
pub struct Config {
    /// The directory of the cache, `$XDG_CACHE_HOME/kachel/covers` by default.
    pub cache_dir: PathBuf,
    pub max_body: u64,
    pub timeout: Duration,
    pub max_redirects: u32,
    pub max_files: usize,
    pub max_cache_bytes: u64,
    /// The certificates that are trusted: the bundled web roots by default.
    pub roots: RootCerts,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            cache_dir: default_cache_dir(),
            max_body: MAX_BODY,
            timeout: TIMEOUT,
            max_redirects: MAX_REDIRECTS,
            max_files: MAX_FILES,
            max_cache_bytes: MAX_CACHE_BYTES,
            roots: RootCerts::WebPki,
        }
    }
}

/// Why a cover is not loaded. The text is the reason of the warning (`Display`).
#[derive(Debug)]
pub enum CoverError {
    /// The address is not `https`.
    NotHttps,
    /// The address has a user or a password.
    Credentials,
    /// A redirect is refused: to a target that is not `https`, or too many of them.
    Redirect(String),
    /// The body is larger than the limit.
    TooLarge,
    /// The whole load took longer than the time limit.
    Timeout,
    /// The answer has another status than 200.
    Status(u16),
    /// The bytes are not a picture that decodes; the reason.
    Broken(String),
    /// The connection or the certificate failed; the reason.
    Network(String),
    /// The cache could not be written; the reason.
    Cache(String),
}

impl std::fmt::Display for CoverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoverError::NotHttps => write!(f, "not https"),
            CoverError::Credentials => write!(f, "the address has a user or a password"),
            CoverError::Redirect(reason) => write!(f, "redirect refused: {reason}"),
            CoverError::TooLarge => write!(f, "too large"),
            CoverError::Timeout => write!(f, "too slow"),
            CoverError::Status(code) => write!(f, "HTTP status {code}"),
            CoverError::Broken(reason) => write!(f, "not a picture: {reason}"),
            CoverError::Network(reason) => write!(f, "cannot load: {reason}"),
            CoverError::Cache(reason) => write!(f, "cannot cache: {reason}"),
        }
    }
}

/// The cache of the user: `$XDG_CACHE_HOME/kachel/covers`, else `~/.cache/kachel/covers`, as the files of the program
/// do.
pub fn default_cache_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or("/".into());
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    base.unwrap_or_else(|| home.join(".cache")).join("kachel").join("covers")
}

/// The path of the picture at `url`, loaded now or taken from the cache. `url` must be `https`, without a user or a
/// password; the picture must be a PNG or a JPEG that decodes. The file is in the cache, and its extension follows its
/// bytes.
pub fn load(url: &str, config: &Config) -> Result<PathBuf, CoverError> {
    check_address(url)?;
    let name = cache::name(url);
    if let Some(path) = cache::hit(&config.cache_dir, &name)? {
        return Ok(path);
    }
    let body = fetch(url, config)?;
    let ext = picture_ext(&body)?;
    cache::store(config, &name, ext, &body)
}

/// The extension of the picture in `bytes`, when it is a PNG or a JPEG and `kachel-image` decodes it.
pub(crate) fn picture_ext(bytes: &[u8]) -> Result<&'static str, CoverError> {
    const PNG_SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let ext = if bytes.starts_with(PNG_SIGNATURE) {
        "png"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "jpg"
    } else {
        return Err(CoverError::Broken("not a PNG or JPEG image".to_string()));
    };
    // The size is read from the header first: a small file can ask for a huge picture (ADR 0104, #274b).
    if let Some((width, height)) = kachel_image::header_size(bytes) {
        if width.max(height) > MAX_SIDE {
            return Err(CoverError::Broken(format!("{width} x {height} pixels, the largest side is {MAX_SIDE}")));
        }
    }
    match kachel_image::decode(bytes) {
        Ok(kachel_image::Source::Raster(_)) => Ok(ext),
        Ok(_) => Err(CoverError::Broken("not a PNG or JPEG image".to_string())),
        Err(reason) => Err(CoverError::Broken(reason)),
    }
}

/// `https` only, and no user or password in the address.
fn check_address(url: &str) -> Result<(), CoverError> {
    let Some(rest) = strip_https(url) else { return Err(CoverError::NotHttps) };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err(CoverError::Credentials);
    }
    if authority.is_empty() {
        return Err(CoverError::Network("the address has no host".to_string()));
    }
    Ok(())
}

/// The part of an address after `https://`, when it is an `https` address (the scheme in any letter case).
fn strip_https(url: &str) -> Option<&str> {
    let scheme = url.get(..8)?;
    scheme.eq_ignore_ascii_case("https://").then(|| &url[8..])
}

/// The address that a redirect names, when it is `https` (absolute, or a path of the same host); anything else is
/// refused.
fn redirect_target(current: &str, location: &str) -> Result<String, CoverError> {
    let target = if strip_https(location).is_some() {
        location.to_string()
    } else if location.starts_with('/') && !location.starts_with("//") {
        let rest = strip_https(current).unwrap_or("");
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        format!("https://{host}{location}")
    } else {
        return Err(CoverError::Redirect("the target is not https".to_string()));
    };
    check_address(&target).map_err(|e| match e {
        CoverError::NotHttps => CoverError::Redirect("the target is not https".to_string()),
        CoverError::Credentials => CoverError::Redirect("the target has a user or a password".to_string()),
        other => other,
    })?;
    Ok(target)
}

/// The body of the answer to a GET of `url`, with the redirects of the config and its limits. The ring provider is
/// deprecated by rustls only for post-quantum key exchange, which a picture from the web does not need.
#[allow(deprecated)]
fn fetch(url: &str, config: &Config) -> Result<Vec<u8>, CoverError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .proxy(None)
        .user_agent("kachel")
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::Rustls)
                .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .root_certs(config.roots.clone())
                .build(),
        )
        .build()
        .into();
    // One deadline for the whole load: every hop of a redirect gets only what is left of it.
    let deadline = Instant::now() + config.timeout;
    let mut current = url.to_string();
    let mut hops = 0;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(CoverError::Timeout);
        }
        let request = agent.get(&current).config().timeout_global(Some(remaining)).build();
        let mut response = request.call().map_err(network)?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            let location = response.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
            let Some(location) = location else { return Err(CoverError::Status(status)) };
            if hops == config.max_redirects {
                return Err(CoverError::Redirect("too many redirects".to_string()));
            }
            hops += 1;
            current = redirect_target(&current, &location)?;
            continue;
        }
        if status != 200 {
            return Err(CoverError::Status(status));
        }
        if let Some(length) = response.headers().get("content-length").and_then(|v| v.to_str().ok()) {
            if length.trim().parse::<u64>().is_ok_and(|n| n > config.max_body) {
                return Err(CoverError::TooLarge);
            }
        }
        let mut body = Vec::new();
        response.body_mut().as_reader().take(config.max_body + 1).read_to_end(&mut body).map_err(read_error)?;
        if body.len() as u64 > config.max_body {
            return Err(CoverError::TooLarge);
        }
        return Ok(body);
    }
}

fn network(error: ureq::Error) -> CoverError {
    match error {
        ureq::Error::Timeout(_) => CoverError::Timeout,
        ureq::Error::StatusCode(code) => CoverError::Status(code),
        other => CoverError::Network(other.to_string()),
    }
}

/// A read of the body that fails: the time limit is `Timeout`, whether the client reports it as an io error or as its
/// own.
fn read_error(error: io::Error) -> CoverError {
    let client_timeout =
        matches!(error.get_ref().and_then(|inner| inner.downcast_ref::<ureq::Error>()), Some(ureq::Error::Timeout(_)));
    if client_timeout || error.kind() == io::ErrorKind::TimedOut {
        CoverError::Timeout
    } else {
        CoverError::Network(error.to_string())
    }
}
