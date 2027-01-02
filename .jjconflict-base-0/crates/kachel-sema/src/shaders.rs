//! The shader files of an analysis (M7, ADR 0079). A `Shader(PATH, PARAMS)` names a `.wgsl` file relative to the
//! project root; the file is read and compiled once per analysis and use, whatever the number of calls that name it.
//! A file used as a paint and as an effect is compiled once for each use (#174). Its
//! diagnostics (E0337, E0340) are reported in the `.wgsl` file, once; a file that cannot be read is E0336 at the call,
//! which the checker reports.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path};
use std::sync::Arc;

use kachel_diag::{span_of, Diagnostic, Severity};
use kachel_shader::{Compiled, ErrorKind, Use};

use crate::load::{join_display, normal_path};

/// Why a shader file could not be used at a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileFail {
    /// The file cannot be read: E0336, the reason is the text of the error.
    Read(String),
    /// The file is read but is not a valid shader; its diagnostic is already reported in the file.
    Invalid,
}

/// The shader files of one analysis, by the path as written in `Shader(PATH)`.
#[derive(Default)]
pub(crate) struct ShaderFiles {
    /// Whether a file was asked for since this was last cleared: the package that asked is checked every time.
    pub used: bool,
    /// The result of each file and use, read at its first call.
    results: BTreeMap<(String, Use), Result<Arc<Compiled>, FileFail>>,
    /// The diagnostics of the `.wgsl` files (E0337, E0340), one per file.
    pub diags: Vec<Diagnostic>,
    /// The files whose syntax error (E0337) is reported: a file used as a paint and as an effect is reported once.
    reported: BTreeSet<String>,
}

impl ShaderFiles {
    /// The compiled file at `path` (relative to `root`, the project root) for `use_`, read and checked on the first
    /// request.
    /// `root_display` is the display path of the project root, for the diagnostics of the file.
    pub(crate) fn get(
        &mut self,
        root: &Path,
        root_display: &str,
        path: &str,
        use_: Use,
    ) -> Result<Arc<Compiled>, FileFail> {
        self.used = true;
        let key = (path.to_string(), use_);
        if let Some(done) = self.results.get(&key) {
            return done.clone();
        }
        let result = self.load(root, root_display, path, use_);
        self.results.insert(key, result.clone());
        result
    }

    fn load(&mut self, root: &Path, root_display: &str, path: &str, use_: Use) -> Result<Arc<Compiled>, FileFail> {
        // An absolute path, or one that leaves the project root with `..`, is never read (E0336 at the call).
        let inside = Path::new(path).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        if !inside {
            return Err(FileFail::Read("the path must be relative to the project root and stay in it".into()));
        }
        let text = fs::read(root.join(path))
            .map_err(|e| FileFail::Read(e.to_string()))
            .and_then(|b| String::from_utf8(b).map_err(|_| FileFail::Read("not valid UTF-8".into())))?;
        match kachel_shader::compile(&text, use_) {
            Ok(compiled) => Ok(Arc::new(compiled)),
            Err(e) => {
                let code = match e.kind {
                    ErrorKind::Wgsl => "E0337",
                    ErrorKind::WrongKind => "E0340",
                };
                // A syntax error (E0337) of a file is reported once, however many uses read it; E0340 is per use (#174).
                // The file is one whatever the spelling of its path: `./a.wgsl` and `a.wgsl` are the same (#182).
                let repeated = matches!(e.kind, ErrorKind::Wgsl) && !self.reported.insert(normal_path(path));
                if !repeated {
                    let file = join_display(&[root_display, &normal_path(path)]);
                    self.diags.push(Diagnostic {
                        code: code.into(),
                        severity: Severity::Error,
                        message: e.message,
                        file,
                        span: span_of(&text, e.range),
                        labels: vec![],
                        notes: vec![],
                        fixes: vec![],
                    });
                }
                Err(FileFail::Invalid)
            }
        }
    }

    /// The compiled files that passed, by the path as written and the use.
    pub(crate) fn compiled(&self) -> BTreeMap<(String, Use), Arc<Compiled>> {
        self.results.iter().filter_map(|(k, r)| r.as_ref().ok().map(|c| (k.clone(), c.clone()))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One broken file used as a paint and as an effect is one diagnostic (E0337), in the file, not one per use.
    #[test]
    fn a_broken_file_used_as_a_paint_and_as_an_effect_is_reported_once() {
        let dir = std::env::temp_dir().join(format!("kachel-sema-shaders-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("broken.wgsl"), "fn paint(in: Input) -> vec4f {\n    return nothing;\n}\n").expect("a file");
        let mut files = ShaderFiles::default();
        assert!(files.get(&dir, "project", "broken.wgsl", Use::Paint).is_err());
        assert!(files.get(&dir, "project", "broken.wgsl", Use::Effect).is_err());
        let codes: Vec<&str> = files.diags.iter().map(|d| d.code.as_str()).collect();
        fs::remove_dir_all(&dir).expect("the directory is removed");
        assert_eq!(codes, ["E0337"], "one diagnostic for the file");
    }

    /// The same file named with another spelling of its path (`./broken.wgsl`) is still one file: one diagnostic.
    #[test]
    fn a_broken_file_named_with_two_spellings_of_its_path_is_reported_once() {
        let dir = std::env::temp_dir().join(format!("kachel-sema-shaders-spelling-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a directory");
        fs::write(dir.join("broken.wgsl"), "fn paint(in: Input) -> vec4f {\n    return nothing;\n}\n").expect("a file");
        let mut files = ShaderFiles::default();
        assert!(files.get(&dir, "project", "broken.wgsl", Use::Paint).is_err());
        assert!(files.get(&dir, "project", "./broken.wgsl", Use::Effect).is_err());
        let codes: Vec<&str> = files.diags.iter().map(|d| d.code.as_str()).collect();
        fs::remove_dir_all(&dir).expect("the directory is removed");
        assert_eq!(codes, ["E0337"], "one diagnostic for the file, whatever the spelling of its path");
    }
}
