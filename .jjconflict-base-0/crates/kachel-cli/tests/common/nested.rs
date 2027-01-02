//! The setup of `scripts/nested-niri.sh` for the tests on a nested niri (ADR 0032 amendment, #260): the directory of a
//! test, the tools that are needed, and `NestedNiri`, which starts the setup and ends it when it is dropped. Shared by
//! `nested_niri.rs` and `clipboard.rs`.

use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::Value as Json;

/// The one implementation of the setup (`scripts/nested-niri.sh`); the tests start it, as an agent does by hand.
pub const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/nested-niri.sh");

/// The sample bar, which every test copies into the setup's directory.
pub const BAR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar");

/// The size of the output of the setup (`scripts/nested-niri.sh`: one output that fills the sway output of 1280 by
/// 800).
pub const OUTPUT_SIZE: (u32, u32) = (1280, 800);

/// The longest the setup may take to be ready: the script's limit of 20 s for each server, and the two servers in turn.
pub const READY: Duration = Duration::from_secs(60);

/// The tests run one at a time.
pub static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Whether every tool of the setup is on PATH; prints the first one that is not (the test is then skipped).
pub fn tools_present() -> bool {
    for tool in ["sway", "grim", "timeout", "niri", "wtype", "setpriv", "dbus-daemon", "dbus-send", "notify-send"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the nested niri runs in the devshell (`nix develop`)");
            return false;
        }
    }
    true
}

/// Whether `name` is an executable on PATH.
pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// A directory of the test, short enough for the sockets of the setup (a unix socket path has at most 107 bytes).
pub fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kn{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// Removes the directory of a test and the stderr file of its setup.
pub fn remove_test_dir(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(dir.with_extension("err"));
}

/// The setup of `scripts/nested-niri.sh` in `dir`, ready (its `env` file is there). Dropping it ends the setup with
/// SIGTERM, and kills it after ten seconds if it has not ended.
pub struct NestedNiri {
    pub child: Child,
    pub dir: PathBuf,
    pub env: Vec<(String, String)>,
}

impl NestedNiri {
    /// The setup in `dir`, which must be new or empty; panics when it does not start.
    pub fn start(dir: &Path) -> NestedNiri {
        NestedNiri::try_start(dir, None).unwrap_or_else(|why| panic!("the setup does not start: {why}"))
    }

    /// The setup in `dir`, with `config` as `NESTED_NIRI_CONFIG` when given. Err with the reason when the script ends
    /// before the setup is ready; its stderr is in the file next to `dir`, named `DIR.err`.
    pub fn try_start(dir: &Path, config: Option<&Path>) -> Result<NestedNiri, String> {
        NestedNiri::try_start_with(dir, config, false)
    }

    /// The setup in `dir` with a private PipeWire and WirePlumber (`scripts/nested-niri.sh --audio`, ADR 0113, #289); panics
    /// when it does not start.
    pub fn start_with_audio(dir: &Path) -> NestedNiri {
        NestedNiri::try_start_with(dir, None, true)
            .unwrap_or_else(|why| panic!("the setup with audio does not start: {why}"))
    }

    /// `try_start`, with the audio of the setup when `audio` is set.
    pub fn try_start_with(dir: &Path, config: Option<&Path>, audio: bool) -> Result<NestedNiri, String> {
        NestedNiri::try_start_on(dir, config, audio, None)
    }

    /// The setup in `dir` whose niri has `system` as its system bus (`DBUS_SYSTEM_BUS_ADDRESS`): the children of niri, such as
    /// a lock that niri starts, inherit it (#310). Panics when the setup does not start.
    pub fn start_on_system_bus(dir: &Path, system: &str) -> NestedNiri {
        NestedNiri::try_start_on(dir, None, false, Some(system))
            .unwrap_or_else(|why| panic!("the setup on the system bus does not start: {why}"))
    }

    /// `try_start_with`, and the system bus of the niri when `system` is given (the script takes it from its environment).
    fn try_start_on(
        dir: &Path,
        config: Option<&Path>,
        audio: bool,
        system: Option<&str>,
    ) -> Result<NestedNiri, String> {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir).expect("the directory of the setup is created");
        let err = dir.with_extension("err");
        let mut command = Command::new("setpriv");
        command.args(["--pdeathsig", "TERM", SCRIPT]);
        if audio {
            command.arg("--audio");
        }
        command.arg(dir).env_remove("NESTED_NIRI_CONFIG").stdin(Stdio::null());
        if let Some(system) = system {
            command.env("DBUS_SYSTEM_BUS_ADDRESS", system);
            // A lock that niri starts draws with the software driver of the tests, as the programs that a test starts do.
            if let Ok(icd) = std::env::var("KACHEL_LAVAPIPE_ICD") {
                command.env("VK_ICD_FILENAMES", icd);
            }
        }
        if let Some(config) = config {
            command.env("NESTED_NIRI_CONFIG", config);
        }
        let child = command
            .stdout(Stdio::null())
            .stderr(fs::File::create(&err).expect("the stderr of the setup is created"))
            .spawn()
            .expect("the setup script starts");
        let mut setup = NestedNiri { child, dir: dir.to_path_buf(), env: Vec::new() };
        let deadline = Instant::now() + READY;
        loop {
            if let Ok(text) = fs::read_to_string(dir.join("env")) {
                setup.env = parse_env(&text);
                return Ok(setup);
            }
            if let Ok(Some(status)) = setup.child.try_wait() {
                return Err(format!("the script ended with {status}: {}", tail(&err)));
            }
            if Instant::now() >= deadline {
                return Err(format!("not ready within {READY:?}: {}", tail(&err)));
            }
            sleep(Duration::from_millis(100));
        }
    }

    /// The value of a variable of the setup's `env` file.
    pub fn var(&self, name: &str) -> &str {
        &self.env.iter().find(|(key, _)| key == name).unwrap_or_else(|| panic!("the setup has no {name}")).1
    }

    /// A command in the setup's environment.
    pub fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        // The setup has no display or sway socket of its own; the ones of the caller are not used (as the script does).
        command.env_remove("DISPLAY").env_remove("SWAYSOCK");
        for (name, value) in &self.env {
            command.env(name, value);
        }
        command
    }

    /// `niri msg -j ARGS`, parsed.
    pub fn niri_json(&self, args: &[&str]) -> Json {
        let out = self.command("niri").args(["msg", "-j"]).args(args).output().expect("niri msg runs");
        assert!(out.status.success(), "niri msg {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).expect("niri msg prints JSON")
    }

    /// `niri msg action ARGS`.
    pub fn niri_action(&self, args: &[&str]) {
        let out = self.command("niri").args(["msg", "action"]).args(args).output().expect("niri msg runs");
        assert!(out.status.success(), "niri msg action {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// The directory of the setup's runtime files (`XDG_RUNTIME_DIR`).
    pub fn runtime_dir(&self) -> PathBuf {
        self.dir.join("run")
    }
}

impl Drop for NestedNiri {
    fn drop(&mut self) {
        // SIGTERM: the script ends niri, sway and the bus in that order, and waits for them.
        unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `export NAME='value'` lines of the `env` file of the setup.
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.strip_prefix("export "))
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            Some((name.to_string(), value.trim_matches('\'').to_string()))
        })
        .collect()
}

/// The last lines of a log, for a message.
pub fn tail(log: &Path) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(30)..].join(" | ")
}

/// Copies `input` with `wl-copy` (extra arguments first, such as `--primary` or `-t image/png`).
pub fn wl_copy(setup: &NestedNiri, args: &[&str], input: &[u8]) {
    let mut child = setup
        .command("wl-copy")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("wl-copy runs");
    child.stdin.take().expect("the stdin of wl-copy").write_all(input).expect("wl-copy takes the input");
    let status = child.wait().expect("wl-copy ends");
    assert!(status.success(), "wl-copy {args:?} ends with {status}");
}

/// The clipboard as `wl-paste` gives it, with `args` (for example `-t image/png` or `-n`).
pub fn wl_paste(setup: &NestedNiri, args: &[&str]) -> Vec<u8> {
    let out = setup.command("wl-paste").args(args).output().expect("wl-paste runs");
    assert!(out.status.success(), "wl-paste {args:?} ends with {}", out.status);
    out.stdout
}

/// A window of the lock tests: a plain red fill (`#ff0000`) over the whole output, with the app id `kachel.test.lock`.
pub const BRIGHT_WINDOW: &str = r#"import "kachel/shell"

component Host()
  Column {
    Window { title = "bright", app_id = "kachel.test.lock", width = 1280px, height = 800px, on_close = fn() end,
      Box { id = "bright", width = 1280px, height = 800px, paint = [Fill(#ff0000ff)] } },
  }
end

pub fn main()
  shell.window(Host {})
end
"#;

/// The child of a test that is killed when it is dropped, so that a failing test leaves no lock or window running.
pub struct Killed(pub Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The command that starts a lock (`kachel lock` or `kachel-lock-test`) on the setup, under `timeout 20`: a lock that holds
/// against expectation fails the test instead of hanging it. The checks come first: the command has the variables of the setup,
/// the socket of the setup exists below its directory, and it is not the socket of the test process.
pub fn lock_command(setup: &NestedNiri, program: &str) -> Command {
    let mut command = setup.command("timeout");
    command.arg("20").arg(program);
    let given = |name: &str| {
        command
            .get_envs()
            .find(|(key, _)| *key == OsStr::new(name))
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned())
    };
    let wayland = setup.var("WAYLAND_DISPLAY").to_string();
    let runtime = setup.var("XDG_RUNTIME_DIR").to_string();
    assert_eq!(
        given("WAYLAND_DISPLAY").as_deref(),
        Some(wayland.as_str()),
        "the lock has the WAYLAND_DISPLAY of the setup"
    );
    assert_eq!(
        given("XDG_RUNTIME_DIR").as_deref(),
        Some(runtime.as_str()),
        "the lock has the XDG_RUNTIME_DIR of the setup"
    );
    let socket = Path::new(&runtime).join(&wayland);
    assert!(socket.starts_with(&setup.dir) && socket.exists(), "the socket of the setup exists: {}", socket.display());
    // The system bus of the lock is the setup's own, a socket that nothing listens on (scripts/nested-niri.sh): never the
    // machine's bus under /run/dbus. A test that wants a bus of its own sets the variable after this call.
    let system = given("DBUS_SYSTEM_BUS_ADDRESS").unwrap_or_default();
    assert!(
        system.starts_with("unix:path=") && system.starts_with(&format!("unix:path={}", setup.dir.display())),
        "the lock has the system bus of the setup, below its directory: {system}"
    );
    let outer = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| Path::new(&dir).join(std::env::var("WAYLAND_DISPLAY").unwrap_or_default()));
    assert!(outer.as_ref() != Some(&socket), "the lock is not started on the display of the test process");
    command
}

/// `kachel run` of `BRIGHT_WINDOW` (written to `dir/main.kl`) on the setup, which must be `kachel` itself or a binary of
/// the same kind. It waits until the window is fullscreen and its centre is red on a screenshot; panics after `READY`.
pub fn start_window(setup: &NestedNiri, kachel: &str, dir: &Path) -> Killed {
    fs::create_dir_all(dir).expect("the directory of the window is created");
    fs::write(dir.join("main.kl"), BRIGHT_WINDOW).expect("the window program is written");
    let child = setup
        .command(kachel)
        .arg("run")
        .arg("--backend=jit")
        .arg(dir)
        .env("VK_ICD_FILENAMES", std::env::var("KACHEL_LAVAPIPE_ICD").expect("KACHEL_LAVAPIPE_ICD is set"))
        .stdout(Stdio::null())
        .stderr(fs::File::create(dir.join("kachel.err")).expect("the stderr log is created"))
        .spawn()
        .expect("kachel runs");
    let window = Killed(child);
    let output = setup
        .niri_json(&["outputs"])
        .as_object()
        .and_then(|map| map.keys().next().cloned())
        .expect("niri has an output");
    let probe = dir.join("probe.ppm");
    let deadline = Instant::now() + READY;
    let mut fullscreen = false;
    loop {
        let shown = setup
            .niri_json(&["windows"])
            .as_array()
            .is_some_and(|ws| ws.iter().any(|w| w["app_id"] == "kachel.test.lock"));
        if shown && !fullscreen {
            // Fullscreen, so that the window covers the output: niri would tile it beside the gaps otherwise.
            setup.niri_action(&["fullscreen-window"]);
            fullscreen = true;
        }
        if shown && fullscreen {
            screenshot(setup, &output, &probe);
            let bytes = fs::read(&probe).expect("the screenshot is read");
            let (width, _, data) = read_ppm(&bytes);
            if near(pixel(data, width, OUTPUT_SIZE.0 as usize / 2, OUTPUT_SIZE.1 as usize / 2), [255, 0, 0]) {
                return window;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the window is not drawn red on the nested niri: {}",
            tail(&dir.join("kachel.err"))
        );
        sleep(Duration::from_millis(200));
    }
}

/// Whether two colours are the same within three per channel.
pub fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (i32::from(*x) - i32::from(y)).abs() <= 3)
}

/// Types `text` into the focused window with `wtype`, on the nested niri, as fast as `wtype` sends it.
pub fn type_text(setup: &NestedNiri, text: &str) {
    let out: Output = setup.command("wtype").arg(text).output().expect("wtype runs");
    assert!(out.status.success(), "wtype failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// `grim` of `output` on the nested niri, as a PPM file.
pub fn screenshot(setup: &NestedNiri, output: &str, file: &Path) {
    let status = setup
        .command("timeout")
        .arg("10")
        .arg("grim")
        .args(["-o", output, "-t", "ppm"])
        .arg(file)
        .status()
        .expect("grim runs");
    assert!(status.success(), "grim of {output} failed");
}

/// A PPM (P6) image: its size and its RGB bytes.
pub fn read_ppm(bytes: &[u8]) -> (usize, usize, &[u8]) {
    let mut at = 0;
    let mut fields = Vec::new();
    while fields.len() < 4 {
        while bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let start = at;
        while !bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        fields.push(String::from_utf8_lossy(&bytes[start..at]).into_owned());
    }
    assert_eq!(fields[0], "P6", "grim wrote a PPM");
    let width = fields[1].parse().expect("a width");
    let height = fields[2].parse().expect("a height");
    (width, height, &bytes[at + 1..])
}

pub fn pixel(data: &[u8], width: usize, x: usize, y: usize) -> [u8; 3] {
    let i = (y * width + x) * 3;
    [data[i], data[i + 1], data[i + 2]]
}

/// The name of the one output of the nested niri, and its logical width.
pub fn the_output(setup: &NestedNiri) -> String {
    let outputs = setup.niri_json(&["outputs"]);
    let (name, output) = outputs.as_object().and_then(|map| map.iter().next()).expect("niri has an output");
    assert_eq!(output["logical"]["width"], OUTPUT_SIZE.0, "the output is as wide as the sway output");
    name.clone()
}

/// A `dbus-daemon` of a test on the socket `dir/bus`: the system bus of a lock, given as `DBUS_SYSTEM_BUS_ADDRESS`. It ends
/// with the guard. Its configuration is the one of `common/bus.rs`, without the services.
pub struct SystemBus {
    pub address: String,
    child: Child,
}

impl SystemBus {
    /// The bus in `dir`, listening when this returns; panics when the daemon does not listen within five seconds.
    pub fn start(dir: &Path) -> SystemBus {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir.join("services")).expect("the directory of the bus is created");
        let socket = dir.join("bus");
        let address = format!("unix:path={}", socket.display());
        let config = dir.join("bus.conf");
        let text = format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN\"\n \
             \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n<busconfig>\n  <type>session</type>\n  \
             <listen>{address}</listen>\n  <servicedir>{}</servicedir>\n  <auth>EXTERNAL</auth>\n  \
             <policy context=\"default\">\n    \
             <allow send_destination=\"*\" eavesdrop=\"true\"/>\n    <allow eavesdrop=\"true\"/>\n    \
             <allow own=\"*\"/>\n  </policy>\n</busconfig>\n",
            dir.join("services").display()
        );
        fs::write(&config, text).expect("the configuration of the bus is written");
        let child = Command::new("dbus-daemon")
            .arg("--nofork")
            .arg(format!("--config-file={}", config.display()))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DBUS_SYSTEM_BUS_ADDRESS")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon starts");
        let bus = SystemBus { address, child };
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::os::unix::net::UnixStream::connect(&socket).is_err() {
            assert!(Instant::now() < deadline, "the bus of the test does not listen");
            sleep(Duration::from_millis(50));
        }
        bus
    }
}

impl Drop for SystemBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
