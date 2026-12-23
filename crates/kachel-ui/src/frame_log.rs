//! The frame log of a run (`KACHEL_FRAME_LOG`, #126): one JSON line per frame that drew a surface, with the time and the
//! CPU time of the frame, the CPU time of its presents (#128), and the surfaces it drew, each with whether it was presented. `scripts/panel-motion.sh` reads it; see `docs/guides/tools.md`.
//! Without a log nothing here runs: the shell times no frame and allocates nothing for the log.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use crate::LayoutPass;

/// Set once W0016 is printed: a run prints it once, also across the generations of a hot reload.
static WARNED: AtomicBool = AtomicBool::new(false);

/// The frame log of a shell: its file, the surfaces that the frame being drawn has drawn so far, in drawing order (with
/// whether each was presented), and the CPU time of the presents of that frame.
pub(crate) struct FrameLog {
    file: File,
    path: PathBuf,
    surfaces: Vec<(String, LayoutPass, bool, usize, &'static str)>,
    present_us: f64,
}

impl FrameLog {
    /// Opens `path` for appending, creating it. A file that cannot be opened prints W0016 (once) and gives None: the run goes
    /// on without the log.
    pub(crate) fn open(path: &Path) -> Option<FrameLog> {
        match OpenOptions::new().create(true).append(true).open(path) {
            Ok(file) => Some(FrameLog { file, path: path.to_path_buf(), surfaces: Vec::new(), present_us: 0.0 }),
            Err(e) => {
                warn(path, &e.to_string());
                None
            }
        }
    }

    /// Forgets the surfaces and the presents of the last frame, before a new one is drawn.
    pub(crate) fn begin_frame(&mut self) {
        self.surfaces.clear();
        self.present_us = 0.0;
    }

    /// Notes that the surface `name` was drawn with `pass` in the frame being drawn; `presented` tells whether it was
    /// presented (#128: an unchanged surface is not), `nodes` is the number of nodes the program changed in it, and
    /// `texture` is how the panel was drawn as a texture: `none`, `drawn` or `moved` (M7-05).
    pub(crate) fn drawn(&mut self, name: &str, pass: LayoutPass, presented: bool, nodes: usize, texture: &'static str) {
        self.surfaces.push((name.to_string(), pass, presented, nodes, texture));
    }

    /// Adds `us` microseconds of CPU time of a present to the frame being drawn (#128).
    pub(crate) fn add_present(&mut self, us: f64) {
        self.present_us += us;
    }

    /// Writes the line of the frame that started at `t` ms and took `wall_us` and `cpu_us`, with the CPU time of its presents
    /// and the surfaces it drew, in one write. A frame that drew no surface writes nothing. Returns false when the file cannot
    /// be written: the warning is printed, and the caller drops the log.
    pub(crate) fn finish_frame(&mut self, t: i64, wall_us: f64, cpu_us: f64) -> bool {
        if self.surfaces.is_empty() {
            return true;
        }
        let surfaces: Vec<_> = self
            .surfaces
            .drain(..)
            .map(|(name, pass, presented, nodes, texture)| {
                json!({"name": name, "layout": pass.name(), "presented": presented, "nodes": nodes, "texture": texture})
            })
            .collect();
        let line = json!({
            "t": t,
            "wall_us": round1(wall_us),
            "cpu_us": round1(cpu_us),
            "present_us": round1(self.present_us),
            "surfaces": surfaces,
        });
        let mut text = line.to_string();
        text.push('\n');
        match self.file.write_all(text.as_bytes()) {
            Ok(()) => true,
            Err(e) => {
                warn(&self.path, &e.to_string());
                false
            }
        }
    }
}

/// The CPU time of the calling thread in microseconds (`CLOCK_THREAD_CPUTIME_ID`, #126): a present on Wayland may block
/// on the compositor, so the CPU time is kept apart from the wall time.
pub(crate) fn thread_cpu_us() -> f64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` is a valid, writable `timespec`, and CLOCK_THREAD_CPUTIME_ID is a clock that every Linux thread has.
    let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    if status != 0 {
        return 0.0;
    }
    time.tv_sec as f64 * 1e6 + time.tv_nsec as f64 / 1e3
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// W0016 on stderr (#126), once per run.
fn warn(path: &Path, cause: &str) {
    if !WARNED.swap(true, Ordering::Relaxed) {
        kachel_ir::logged_eprintln!("warning[W0016]: cannot write the frame log `{}`: {cause}", path.display());
    }
}
