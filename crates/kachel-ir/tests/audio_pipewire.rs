//! `kachel/audio` against a private PipeWire and WirePlumber (ADR 0113, #287): `scripts/private-pipewire.sh` starts them with three
//! virtual devices (`speakers`, `headphones`, `mic`); the tests drive them with `wpctl` and `pw-cat` from outside, and read the
//! listing of `kachel_ir::audio::Audio`. Run it in the devshell.
//! Every wait has a limit of 10 seconds and names what it waited for. Each scenario ends its own processes, also when it fails.

use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use kachel_ir::audio::{Audio, Device, Listing, Stream};

/// The limit of every wait.
const LIMIT: Duration = Duration::from_secs(10);

/// The scenarios share the environment of the process (the runtime directory), so they run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A child process that ends when it is dropped, also when the test fails.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A PipeWire of its own on the runtime directory and the configuration of a setup (the virtual devices are in the configuration,
/// as `scripts/audio-servers.sh` writes it), for the scenarios that restart or start late.
fn start_pipewire(dir: &Path) -> Child {
    Command::new("pipewire")
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("XDG_CONFIG_HOME", dir.join("home/config"))
        .env("HOME", dir.join("home"))
        .env_remove("PIPEWIRE_RUNTIME_DIR")
        .env_remove("PIPEWIRE_REMOTE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("pipewire runs")
}

/// The directory of a scenario: fresh, under cargo's target tmp directory (on disk, not in RAM).
fn scenario_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/private-pipewire.sh")
}

/// The private PipeWire of a scenario: the setup script, which ends the processes it started when it is dropped.
struct Setup {
    dir: PathBuf,
    child: Child,
}

impl Setup {
    /// Starts the setup in `dir` and waits until it is ready (its `env` file is written last).
    fn start(dir: &Path) -> Setup {
        let child = Command::new(script())
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the setup script starts");
        let setup = Setup { dir: dir.to_path_buf(), child };
        wait_until("the private PipeWire setup to be ready", || setup.dir.join("env").exists());
        // The environment of the test process: the runtime directory of the setup, and no caller's PipeWire.
        std::env::set_var("XDG_RUNTIME_DIR", dir.join("run"));
        std::env::remove_var("PIPEWIRE_RUNTIME_DIR");
        std::env::remove_var("PIPEWIRE_REMOTE");
        setup
    }

    /// The PipeWire process of the setup.
    fn pipewire_pid(&self) -> i32 {
        std::fs::read_to_string(self.dir.join("pipewire.pid"))
            .expect("the pid file of PipeWire")
            .trim()
            .parse()
            .expect("a pid")
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        // SIGTERM first: the script ends WirePlumber, PipeWire and the bus, then exits.
        // SAFETY: the pid is the child's own; a process that has ended is not signalled again.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Polls `ready` every 50 ms for at most 10 seconds; panics with what it waited for.
fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !ready() {
        assert!(Instant::now() < deadline, "waited 10 s for {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until the listing satisfies `check`, and returns it; panics with `what` after 10 seconds.
fn listing_where(audio: &Audio, what: &str, check: impl Fn(&Listing) -> bool) -> Listing {
    let deadline = Instant::now() + LIMIT;
    loop {
        let listing = audio.listing();
        if check(&listing) {
            return listing;
        }
        assert!(Instant::now() < deadline, "waited 10 s for {what}; the last listing was {listing:?}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn device<'a>(listing: &'a Listing, name: &str) -> &'a Device {
    listing.devices.iter().find(|d| d.name == name).unwrap_or_else(|| panic!("no device {name} in {listing:?}"))
}

fn wpctl(args: &[&str]) -> String {
    let out = Command::new("wpctl").args(args).output().expect("wpctl runs");
    assert!(out.status.success(), "wpctl {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

/// The three devices with their volume and the default, and the changes made from outside: a volume, a mute, the default, a
/// stream that comes and goes, a null sink that is created and destroyed.
#[test]
fn devices_and_controls_follow_the_private_pipewire() {
    let _serial = serial();
    let dir = scenario_dir("pw-controls");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");

    // WirePlumber names the defaults a moment after the devices.
    let listing = listing_where(&audio, "the three virtual devices and the defaults", |l| {
        l.connected
            && ["speakers", "headphones", "mic"].iter().all(|n| l.devices.iter().any(|d| d.name == *n))
            && [false, true].iter().all(|input| l.devices.iter().any(|d| d.input == *input && d.default))
    });
    let speakers = device(&listing, "speakers").clone();
    let headphones = device(&listing, "headphones").clone();
    let mic = device(&listing, "mic").clone();
    assert!(!speakers.input && !headphones.input && mic.input, "{listing:?}");
    assert_eq!(listing.devices.iter().filter(|d| !d.input && d.default).count(), 1, "one default output: {listing:?}");
    assert!(mic.default, "the only microphone is the default: {listing:?}");
    assert!(close(speakers.volume, 1.0) && !speakers.muted, "{speakers:?}");

    // A volume from outside, and the number that wpctl shows is the number that the listing has.
    wpctl(&["set-volume", &speakers.id.to_string(), "0.4"]);
    listing_where(&audio, "the volume 0.4 of speakers", |l| close(device(l, "speakers").volume, 0.4));

    // Above one: the limit of wpctl is raised for this call, and the listing keeps the value (not limited to 100 %).
    wpctl(&["set-volume", "-l", "1.5", &speakers.id.to_string(), "1.4"]);
    listing_where(&audio, "the volume 1.4 of speakers", |l| close(device(l, "speakers").volume, 1.4));

    wpctl(&["set-mute", &speakers.id.to_string(), "1"]);
    listing_where(&audio, "speakers muted", |l| device(l, "speakers").muted);
    wpctl(&["set-mute", &speakers.id.to_string(), "0"]);
    listing_where(&audio, "speakers not muted", |l| !device(l, "speakers").muted);

    wpctl(&["set-default", &headphones.id.to_string()]);
    listing_where(&audio, "headphones to be the default output", |l| {
        device(l, "headphones").default && !device(l, "speakers").default
    });

    // A playback stream that comes and goes.
    let player = KillOnDrop(
        Command::new("pw-cat")
            .args(["-p", "--raw", "-P"])
            .arg(r#"{ media.name="A song" application.name="Player" application.icon-name="player-icon" }"#)
            .arg("/dev/zero")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("pw-cat runs"),
    );
    let stream = listing_where(&audio, "the playback stream of pw-cat", |l| !l.streams.is_empty()).streams[0].clone();
    assert!(!stream.recording && !stream.listens, "{stream:?}");
    // The texts come from the node's info: the registry gives only a part of the properties.
    let named = listing_where(&audio, "the title and the binary of pw-cat", |l| {
        l.streams.iter().any(|s| s.id == stream.id && s.title == "A song" && !s.binary.is_empty())
    });
    let named = named.streams.iter().find(|s| s.id == stream.id).expect("the stream");
    assert_eq!((named.app.as_str(), named.icon.as_str()), ("Player", "player-icon"), "{named:?}");
    drop(player);
    listing_where(&audio, "the playback stream to go", |l| l.streams.iter().all(|s: &Stream| s.id != stream.id));

    // A recording of what an output plays only listens; a recording of the microphone does not.
    for (properties, listens) in [("{ stream.capture.sink=true }", true), ("{ }", false)] {
        let recorder = KillOnDrop(
            Command::new("pw-cat")
                .args(["-r", "--raw", "-P", properties, "/dev/null"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("pw-cat runs"),
        );
        let what = format!("the recording with {properties}");
        listing_where(&audio, &what, |l| {
            l.streams.iter().any(|s| s.recording && s.listens == listens && !s.binary.is_empty())
        });
        drop(recorder);
        listing_where(&audio, "the recording to go", |l| l.streams.is_empty());
    }

    // A null sink that is made while the service watches, and gone when the client that made it ends: a node belongs to its
    // client, so `pw-cli` is kept open on a pipe and killed to remove the node.
    let mut maker = KillOnDrop(
        Command::new("pw-cli")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("pw-cli runs"),
    );
    let input = maker.0.stdin.as_mut().expect("the input of pw-cli");
    writeln!(
        input,
        "create-node adapter {{ factory.name=support.null-audio-sink node.name=extra node.description=Extra media.class=Audio/Sink audio.position=[ FL FR ] }}"
    )
    .and_then(|_| input.flush())
    .expect("pw-cli takes the command");
    listing_where(&audio, "the new null sink extra", |l| l.devices.iter().any(|d| d.name == "extra"));
    drop(maker);
    listing_where(&audio, "the null sink extra to be gone", |l| l.devices.iter().all(|d| d.name != "extra"));
}

/// PipeWire is killed: the listing is empty and not connected; a new PipeWire brings the devices back without a restart of
/// the service.
#[test]
fn killed_pipewire_empties_the_listing_and_a_new_one_brings_it_back() {
    let _serial = serial();
    let dir = scenario_dir("pw-killed");
    let setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    listing_where(&audio, "the devices before the kill", |l| l.connected && l.devices.len() == 3);

    let pid = setup.pipewire_pid();
    // SAFETY: the pid is the PipeWire process of this setup, started by it and not yet ended.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    listing_where(&audio, "the listing to be empty and not connected", |l| {
        !l.connected && l.devices.is_empty() && l.streams.is_empty()
    });

    // A new PipeWire on the same runtime directory and configuration.
    let _restarted = KillOnDrop(start_pipewire(&dir));
    let back = listing_where(&audio, "the three devices after the restart", |l| l.connected && l.devices.len() == 3);
    assert!(back.devices.iter().any(|d| d.name == "speakers"), "{back:?}");
}

/// No PipeWire at the start (no socket at all): the listing is empty and not connected; when PipeWire comes, the devices come.
#[test]
fn a_service_started_before_pipewire_waits_for_it() {
    let _serial = serial();
    let dir = scenario_dir("pw-late");
    let setup = Setup::start(&dir);
    // The daemon ends and its socket is removed: the state of a session without PipeWire.
    let pid = setup.pipewire_pid();
    // SAFETY: the pid is the PipeWire process of this setup, not yet ended.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    drop(setup);
    for name in ["pipewire-0", "pipewire-0.lock"] {
        let _ = std::fs::remove_file(dir.join("run").join(name));
    }
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    thread::sleep(Duration::from_millis(500));
    let before = audio.listing();
    assert!(!before.connected && before.devices.is_empty(), "{before:?}");

    let _late = KillOnDrop(start_pipewire(&dir));
    listing_where(&audio, "the devices once PipeWire comes", |l| l.connected && l.devices.len() == 3);
}

/// A socket that outlives its server, as systemd's `pipewire.socket` does: it hands every client on to the real PipeWire, and
/// `cut` ends the connections without any change in the directory.
struct LastingSocket {
    ends: Arc<Mutex<Vec<UnixStream>>>,
}

impl LastingSocket {
    fn listen(at: &Path, real: PathBuf) -> LastingSocket {
        let listener = UnixListener::bind(at).expect("the lasting socket");
        let ends = Arc::new(Mutex::new(Vec::new()));
        let kept = ends.clone();
        thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let server = UnixStream::connect(&real).expect("the real PipeWire");
                kept.lock().unwrap().extend([client.try_clone().unwrap(), server.try_clone().unwrap()]);
                for (mut from, mut to) in [(client.try_clone().unwrap(), server.try_clone().unwrap()), (server, client)]
                {
                    thread::spawn(move || std::io::copy(&mut from, &mut to));
                }
            }
        });
        LastingSocket { ends }
    }

    fn cut(&self) {
        for end in self.ends.lock().unwrap().drain(..) {
            let _ = end.shutdown(Shutdown::Both);
        }
    }
}

/// PipeWire is restarted under systemd: the socket stays, so nothing changes in the runtime directory, and the service connects
/// again all the same.
#[test]
fn a_lost_connection_is_made_again_when_the_socket_stays() {
    let _serial = serial();
    let dir = scenario_dir("pw-lasting");
    let _setup = Setup::start(&dir);
    let front = dir.join("front");
    std::fs::create_dir(&front).expect("the directory of the lasting socket");
    let socket = LastingSocket::listen(&front.join("pipewire-0"), dir.join("run/pipewire-0"));
    std::env::set_var("PIPEWIRE_RUNTIME_DIR", &front);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    for round in ["at first", "after the first cut", "after the second cut"] {
        listing_where(&audio, &format!("the three devices {round}"), |l| l.connected && l.devices.len() == 3);
        socket.cut();
        listing_where(&audio, "the listing to be empty", |l| !l.connected && l.devices.is_empty());
    }
    std::env::remove_var("PIPEWIRE_RUNTIME_DIR");
}

/// A library that does not exist: one open error, an empty listing, and no retry.
#[test]
fn a_missing_library_leaves_the_listing_empty() {
    let _serial = serial();
    let audio = Audio::with_library("libpipewire-that-does-not-exist-0.so").expect("the service");
    audio.ensure_started().expect("the thread");
    wait_until("the open error of the library", || audio.open_error().is_some());
    let error = audio.open_error().expect("the error");
    assert!(error.contains("libpipewire-that-does-not-exist-0.so"), "{error}");
    let listing = audio.listing();
    assert!(!listing.connected && listing.devices.is_empty() && listing.streams.is_empty(), "{listing:?}");
}
