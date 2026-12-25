//! The pictures of an analysis (M7, ADR 0079, #175). `Image(PATH)` names a PNG, JPEG, WebP or SVG file relative to the
//! project root (ADR 0091). The file is read and decoded once per analysis and path, whatever the number of calls that
//! name it, and the decoded picture goes to the program: a run draws what was checked. A file that cannot be used is
//! E0336 at the call, which the checker reports with the reason given here.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use kachel_image::Source;

/// The pictures of one analysis, by the path as written in `Image(PATH)`: the decoded picture, or why it cannot be used.
#[derive(Default)]
pub(crate) struct ImageFiles {
    /// Whether a picture was asked for since this was last cleared: the package that asked is checked every time.
    pub used: bool,
    results: BTreeMap<String, Result<Source, String>>,
}

impl ImageFiles {
    /// The picture at `path` (relative to `root`, the project root), read and decoded on the first request.
    pub(crate) fn get(&mut self, root: &Path, path: &str) -> Result<Source, String> {
        self.used = true;
        if let Some(done) = self.results.get(path) {
            return done.clone();
        }
        let result = load(root, path);
        self.results.insert(path.to_string(), result.clone());
        result
    }

    /// The pictures that can be used, by the path as written.
    pub(crate) fn decoded(&self) -> BTreeMap<String, Source> {
        self.results.iter().filter_map(|(path, r)| r.as_ref().ok().map(|p| (path.clone(), p.clone()))).collect()
    }
}

/// Reads and decodes one picture. An absolute path, or one that leaves the project root with `..`, is never read.
fn load(root: &Path, path: &str) -> Result<Source, String> {
    let inside = Path::new(path).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if !inside {
        return Err("the path must be relative to the project root and stay in it".into());
    }
    kachel_image::read(root, path)
}
