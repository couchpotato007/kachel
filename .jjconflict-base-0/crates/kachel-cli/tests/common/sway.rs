//! The headless sway of the tests (ADR 0032): the runtime directory, the display and the IPC socket of a sway that the test
//! started, and the child process and waits it needs. Shared by `wayland_sway.rs` (`common/wayland.rs` re-exports the
//! waits) and by `kachel-lock-test/tests/lock.rs`, which includes this file alone: nothing here may use another item of
//! `common`.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// The longest a single wait may take.
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// A child process that is killed when it is dropped, so that a failing test leaves nothing running.
pub struct Process(pub Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The names in `dir` that start with `prefix`.
pub fn names_in(dir: &Path, prefix: &str) -> Vec<String> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(prefix))
                .collect()
        })
        .unwrap_or_default()
}

/// Polls `check` every 100 ms until it holds; panics with `what` after `TIMEOUT`.
pub fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        sleep(Duration::from_millis(100));
    }
}

/// The sway configuration: the first output is 800 by 600 at the origin, and the desktop is a flat colour (so that the bar is
/// told apart from it on a screenshot). An output that is added later gets no colour: swaybg draws it on the layer Background,
/// where the surface that comes last is on top, so it could cover a background of the shell.
pub const SWAY_CONFIG: &str = "output HEADLESS-1 mode 800x600 pos 0 0
output HEADLESS-1 bg #336699 solid_color
";

/// A headless sway on its own runtime directory, with its display and its IPC socket.
pub struct Sway {
    _process: Process,
    pub dir: PathBuf,
    pub display: String,
    ipc: PathBuf,
}

impl Sway {
    pub fn start(dir: &Path) -> Sway {
        Sway::start_with(dir, "")
    }

    /// Starts sway with `SWAY_CONFIG` and the lines `extra` after it.
    pub fn start_with(dir: &Path, extra: &str) -> Sway {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir).expect("the runtime directory is created");
        // sway refuses a runtime directory that other users can reach.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).expect("the runtime directory is private");
        let config = dir.join("sway.conf");
        fs::write(&config, format!("{SWAY_CONFIG}{extra}")).expect("the sway configuration is written");
        let log = fs::File::create(dir.join("sway.log")).expect("the sway log is created");
        let child = Command::new("sway")
            .arg("-c")
            .arg(&config)
            .env("XDG_RUNTIME_DIR", dir)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_RENDERER", "pixman")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("LIBSEAT_BACKEND", "noop")
            .stdin(Stdio::null())
            .stdout(log.try_clone().expect("the log can be shared"))
            .stderr(log)
            .spawn()
            .expect("sway starts");
        let mut sway =
            Sway { _process: Process(child), dir: dir.to_path_buf(), display: String::new(), ipc: PathBuf::new() };
        wait_for("the sway display", || {
            let display = names_in(dir, "wayland-").into_iter().find(|name| !name.ends_with(".lock"));
            let ipc = names_in(dir, "sway-ipc.").into_iter().find(|name| name.ends_with(".sock"));
            match (display, ipc) {
                (Some(display), Some(ipc)) => {
                    sway.display = display;
                    sway.ipc = dir.join(ipc);
                    true
                }
                _ => false,
            }
        });
        sway
    }

    /// Runs `swaymsg` with the arguments, within ten seconds; its output is returned.
    pub fn msg(&self, args: &[&str]) -> String {
        let out = Command::new("timeout")
            .arg("10")
            .arg("swaymsg")
            .args(args)
            .env("SWAYSOCK", &self.ipc)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .output()
            .expect("swaymsg runs");
        assert!(out.status.success(), "swaymsg {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The screenshot of the output `name` in `format` (`ppm` or `png`), within ten seconds.
    pub fn grim(&self, name: &str, format: &str, file: &Path) {
        let status = Command::new("timeout")
            .arg("10")
            .arg("grim")
            .args(["-o", name, "-t", format])
            .arg(file)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", &self.display)
            .status()
            .expect("grim runs");
        assert!(status.success(), "grim of {name} failed");
    }
}
