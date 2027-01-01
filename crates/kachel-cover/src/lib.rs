//! The covers of the media players (ADR 0104, #274): a picture at an `https` address is loaded once into a cache of the
//! user, and only a PNG or a JPEG that `kachel-image` decodes is kept. Blocking: the caller runs it on its own thread.
//!
//! The web client is `kachel-http` (ADR 0125): no cookies, no referrer, no proxy from the environment, and
//! `User-Agent: kachel`; its redirects are checked there, at most 3, each one `https`.

mod cache;

use std::path::PathBuf;
use std::time::Duration;
use ureq::tls::RootCerts;

/// The most bytes of a picture that is loaded (counted while reading).
pub const MAX_BODY: u64 = 4 << 20;
/// The time of a whole load, from the request to the last byte of the body.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest side of a picture in pixels; a picture with a larger header is refused before it is decoded.
pub const MAX_SIDE: u32 = 4096;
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

/// The body of the answer to a GET of `url`, from `kachel-http` with the time and size limits of the config. Only a
/// status of 200 is a picture.
fn fetch(url: &str, config: &Config) -> Result<Vec<u8>, CoverError> {
    let http = kachel_http::Config { roots: config.roots.clone(), lookup: None };
    let limits = kachel_http::Limits { time: config.timeout, size: config.max_body };
    let answer = kachel_http::get(url, &[], limits, &http).map_err(cover_error)?;
    if answer.status != 200 {
        return Err(CoverError::Status(answer.status));
    }
    Ok(answer.body)
}

/// The cover's reason of a failed request.
fn cover_error(failure: kachel_http::Failure) -> CoverError {
    use kachel_http::Failure;
    match failure {
        Failure::NotAllowed(reason) => CoverError::Redirect(reason),
        Failure::TimedOut => CoverError::Timeout,
        Failure::TooLarge => CoverError::TooLarge,
        Failure::Invalid(reason) | Failure::NoConnection(reason) | Failure::NotTrusted(reason) => {
            CoverError::Network(reason)
        }
    }
}
