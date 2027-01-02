//! `kachel/audio` against a private PipeWire and WirePlumber (ADR 0113, #287): `scripts/private-pipewire.sh` starts them with three
//! virtual devices (`speakers`, `headphones`, `mic`); the tests drive them with `wpctl` and `pw-cat` from outside, and read the
//! listing of `kachel_ir::audio::Audio`. Run it in the devshell.
//! Every wait has a limit of 10 seconds and names what it waited for. Each scenario ends its own processes, also when it fails.

use std::fs::File;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use kachel_ir::audio::{Audio, Card, Device, Listing, Plug, Stream};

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

/// The volume and the mute that `wpctl get-volume` shows for an id (two decimals).
fn wpctl_volume(id: u32) -> (f64, bool) {
    let text = wpctl(&["get-volume", &id.to_string()]);
    let volume = text.split_whitespace().nth(1).and_then(|v| v.parse().ok()).expect("a volume in the output of wpctl");
    (volume, text.contains("MUTED"))
}

/// Waits until `wpctl get-volume` of `id` satisfies `check`; panics with `what` after 10 seconds.
fn wait_wpctl(id: u32, what: &str, check: impl Fn(f64, bool) -> bool) {
    wait_until(what, || {
        let (volume, muted) = wpctl_volume(id);
        check(volume, muted)
    });
}

/// `wpctl` shows two decimals.
fn close_wpctl(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.006
}

/// The id of the device called `name`, once the listing has it.
fn id_of(audio: &Audio, name: &str) -> u32 {
    let listing = listing_where(audio, &format!("the device {name}"), |l| l.devices.iter().any(|d| d.name == name));
    device(&listing, name).id
}

/// The objects of `pw-dump`.
fn pw_dump() -> serde_json::Value {
    let out = Command::new("pw-dump").output().expect("pw-dump runs");
    assert!(out.status.success(), "pw-dump failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("pw-dump prints JSON")
}

/// The channel volumes of a node's Props, as `pw-dump` prints them.
fn channel_volumes(id: u32) -> Option<Vec<f64>> {
    let dump = pw_dump();
    let node = dump
        .as_array()?
        .iter()
        .find(|o| o["id"].as_u64() == Some(u64::from(id)) && o["type"] == "PipeWire:Interface:Node")?;
    let props = node["info"]["params"]["Props"].as_array()?;
    let values = props.iter().find_map(|p| p.get("channelVolumes"))?.as_array()?;
    values.iter().map(|v| v.as_f64()).collect()
}

/// The nodes that the links from the output node `from` go to, as `pw-dump` shows them.
fn link_targets(from: u32) -> Vec<u64> {
    let dump = pw_dump();
    dump.as_array()
        .into_iter()
        .flatten()
        .filter(|o| {
            o["type"] == "PipeWire:Interface:Link" && o["info"]["output-node-id"].as_u64() == Some(u64::from(from))
        })
        .filter_map(|o| o["info"]["input-node-id"].as_u64())
        .collect()
}

/// Whether `wpctl inspect` of the default target (`@DEFAULT_AUDIO_SINK@` or the source) names the node `id`.
fn default_is(target: &str, id: u32) -> bool {
    let text = wpctl(&["inspect", target]);
    text.lines().next().is_some_and(|line| line.starts_with(&format!("id {id},")))
}

/// A playback stream of `pw-cat` that plays to the default output until it is dropped.
fn playback_stream() -> KillOnDrop {
    KillOnDrop(
        Command::new("pw-cat")
            .args(["-p", "--raw", "-P"])
            .arg(r#"{ media.name="A song" application.name="Player" application.icon-name="player-icon" }"#)
            .arg("/dev/zero")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("pw-cat runs"),
    )
}

/// Whether `pw-dump` shows the node `id` as running: its format is agreed and it is linked.
fn node_runs(id: u32) -> bool {
    let out = Command::new("pw-dump").arg(id.to_string()).output().expect("pw-dump runs");
    let objects: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    objects.as_array().is_some_and(|all| {
        all.iter().any(|o| o["id"].as_u64() == Some(u64::from(id)) && o["info"]["state"].as_str() == Some("running"))
    })
}

/// A null sink made by `pw-cli` (a node belongs to its client, so the client is kept open until the guard is dropped).
fn make_sink(name: &str, class: &str) -> KillOnDrop {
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
        "create-node adapter {{ factory.name=support.null-audio-sink node.name={name} node.description={name} media.class={class} audio.position=[ FL FR ] }}"
    )
    .and_then(|_| input.flush())
    .expect("pw-cli takes the command");
    maker
}

#[test]
fn a_set_volume_and_mute_reach_pipewire_and_the_listing_at_once() {
    let _serial = serial();
    let dir = scenario_dir("pw-set");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let id = id_of(&audio, "speakers");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);

    audio.set_volume(id, 0.45).expect("the volume is set");
    assert!(close(device(&audio.listing(), "speakers").volume, 0.45), "the listing has the value after the call");
    wait_wpctl(id, "wpctl to show 0.45", |v, _| close_wpctl(v, 0.45));

    audio.set_volume(id, 1.7).expect("the volume is set");
    wait_wpctl(id, "wpctl to show 1.5", |v, _| close_wpctl(v, 1.5));
    assert!(close(device(&audio.listing(), "speakers").volume, 1.5), "1.7 is kept as 1.5");

    audio.set_muted(id, true).expect("the mute is set");
    wait_wpctl(id, "wpctl to show the mute", |_, muted| muted);
    let (volume, _) = wpctl_volume(id);
    assert!(close_wpctl(volume, 1.5), "the mute leaves the volume at 1.5, found {volume}");
    audio.set_muted(id, false).expect("the mute is taken off");
    wait_wpctl(id, "the mute to be off", |_, muted| !muted);
}

#[test]
fn a_set_volume_of_a_playback_stream_reaches_pipewire() {
    let _serial = serial();
    let dir = scenario_dir("pw-stream-volume");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    let player = playback_stream();
    let stream = listing_where(&audio, "the playback stream of pw-cat", |l| !l.streams.is_empty()).streams[0].id;

    // While the stream is set up (its format, the volume WirePlumber gives it), the last writer of the volume wins.
    wait_until("the stream to run", || node_runs(stream));

    audio.set_volume(stream, 0.3).expect("the volume of the stream is set");
    wait_wpctl(stream, "wpctl to show 0.30 for the stream", |v, _| close_wpctl(v, 0.3));
    drop(player);
}

#[test]
fn a_volume_keeps_the_balance_that_was_set_outside() {
    let _serial = serial();
    let dir = scenario_dir("pw-balance");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let id = id_of(&audio, "speakers");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);

    let set = Command::new("pw-cli")
        .args(["set-param", &id.to_string(), "Props", "{ channelVolumes: [0.4, 0.8] }"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("pw-cli runs");
    assert!(set.success(), "pw-cli set-param failed");
    // The volume is the loudest channel (0.8), so the listing reads its cube root (ADR 0113, #330: it was the first, 0.4).
    listing_where(&audio, "the loudest channel 0.8 of speakers in the listing", |l| {
        close(device(l, "speakers").volume, 0.8f64.cbrt())
    });
    wait_until("the channel volumes 0.4 and 0.8 of speakers", || {
        channel_volumes(id).is_some_and(|c| c.len() == 2 && close(c[0], 0.4) && close(c[1], 0.8))
    });

    audio.set_volume(id, 0.5).expect("the volume is set");
    // The loudest channel gets 0.5 cubed; the other keeps its ratio (0.4 / 0.8 of it).
    wait_until("the balance kept: 0.0625 and 0.125", || {
        channel_volumes(id).is_some_and(|c| c.len() == 2 && close(c[0], 0.0625) && close(c[1], 0.125))
    });
}

#[test]
fn a_new_default_output_and_microphone_are_set_and_a_playing_stream_moves() {
    let _serial = serial();
    let dir = scenario_dir("pw-defaults");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let speakers = id_of(&audio, "speakers");
    let headphones = id_of(&audio, "headphones");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    let _second_mic = make_sink("mic2", "Audio/Source/Virtual");
    let mic2 = id_of(&audio, "mic2");

    let player = playback_stream();
    let stream = listing_where(&audio, "the playback stream of pw-cat", |l| !l.streams.is_empty()).streams[0].id;
    wait_until("the stream to play to the first output", || link_targets(stream).contains(&u64::from(speakers)));

    audio.set_default(headphones).expect("the default output is set");
    wait_until("headphones to be the default output", || default_is("@DEFAULT_AUDIO_SINK@", headphones));
    wait_until("the stream to move to headphones", || {
        let targets = link_targets(stream);
        !targets.is_empty() && targets.iter().all(|&node| node == u64::from(headphones))
    });

    audio.set_default(mic2).expect("the default microphone is set");
    wait_until("mic2 to be the default microphone", || default_is("@DEFAULT_AUDIO_SOURCE@", mic2));
    let listing = listing_where(&audio, "mic2 as the default microphone", |l| {
        l.devices.iter().any(|d| d.id == mic2 && d.default)
    });
    assert!(device(&listing, "mic2").input);
    drop(player);
}

/// The volumes of the device `id` in the listings that a listener saw, in their order.
fn volumes_of(seen: &[Listing], id: u32) -> Vec<f64> {
    seen.iter().filter_map(|l| l.devices.iter().find(|d| d.id == id).map(|d| d.volume)).collect()
}

#[test]
fn two_hundred_fast_sets_end_at_the_last_value_and_a_listener_never_goes_back() {
    let _serial = serial();
    let dir = scenario_dir("pw-fast");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let id = id_of(&audio, "speakers");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);

    let (sender, channel) = calloop::channel::channel::<Listing>();
    audio.listen(sender);
    let mut event_loop: calloop::EventLoop<Vec<Listing>> = calloop::EventLoop::try_new().expect("an event loop");
    event_loop
        .handle()
        .insert_source(channel, |event, _, seen: &mut Vec<Listing>| {
            if let calloop::channel::Event::Msg(listing) = event {
                seen.push(listing);
            }
        })
        .expect("the listener is registered");

    let last = 0.2 + 199.0 * 0.001;
    for step in 0..200 {
        audio.set_volume(id, 0.2 + f64::from(step) * 0.001).expect("the volume is set");
    }
    let mut seen = Vec::new();
    let deadline = Instant::now() + LIMIT;
    loop {
        event_loop.dispatch(Some(Duration::from_millis(20)), &mut seen).expect("the event loop runs");
        let shows_last = audio.listing().devices.iter().any(|d| d.id == id && close(d.volume, last));
        if shows_last && close_wpctl(wpctl_volume(id).0, last) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "waited 10 s for the last value {last}; wpctl says {:?}, the listener saw {:?}; the last listing was {:?}",
            wpctl_volume(id),
            volumes_of(&seen, id),
            audio.listing()
        );
    }
    event_loop.dispatch(Some(Duration::from_millis(20)), &mut seen).expect("the event loop runs");

    let volumes = volumes_of(&seen, id);
    let start = volumes.iter().position(|v| close(*v, 0.2)).expect("the listener saw the first set");
    for pair in volumes[start..].windows(2) {
        assert!(pair[1] >= pair[0] - 1e-3, "a listing went back to an older value: {pair:?}");
    }
    assert!(close(*volumes.last().expect("a listing"), last), "the last listing has the last value");
}

#[test]
fn a_set_then_b_then_a_at_once_ends_at_a() {
    let _serial = serial();
    let dir = scenario_dir("pw-aba");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let id = id_of(&audio, "speakers");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);

    audio.set_volume(id, 0.3).expect("the volume is set");
    audio.set_volume(id, 0.6).expect("the volume is set");
    audio.set_volume(id, 0.3).expect("the volume is set");
    wait_wpctl(id, "wpctl to show 0.30 at the end", |v, _| close_wpctl(v, 0.3));
    assert!(close(device(&audio.listing(), "speakers").volume, 0.3), "the listing ends at 0.3 too");
}

#[test]
fn a_set_of_a_gone_id_or_after_a_kill_is_an_error() {
    let _serial = serial();
    let dir = scenario_dir("pw-errors");
    let setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let speakers = id_of(&audio, "speakers");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);

    let maker = make_sink("extra", "Audio/Sink");
    let extra = id_of(&audio, "extra");
    audio.set_volume(extra, 0.5).expect("the sink is there");
    drop(maker);
    listing_where(&audio, "the null sink extra to be gone", |l| l.devices.iter().all(|d| d.name != "extra"));
    assert_eq!(audio.set_volume(extra, 0.5), Err(format!("there is no device or stream with the id {extra}")));

    let pid = setup.pipewire_pid();
    // SAFETY: the pid is the PipeWire process of this setup, started by it and not yet ended.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    listing_where(&audio, "the listing to be disconnected", |l| !l.connected);
    assert_eq!(audio.set_volume(speakers, 0.5), Err("PipeWire is not connected".to_string()));
    assert_eq!(audio.set_muted(speakers, true), Err("PipeWire is not connected".to_string()));
    assert_eq!(audio.set_default(speakers), Err("PipeWire is not connected".to_string()));
}

/// Whether a process is alive (a zombie is not).
fn alive(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|stat| !stat.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z'))
        .unwrap_or(false)
}

/// The WirePlumber of the setup in `dir`: the process whose name is `wireplumber` (or whose executable ends in `/wireplumber` or
/// `/.wireplumber-wrapped`) and whose environment has the runtime directory of the setup. Walks `/proc`: the devshell has no `pgrep`.
fn wireplumber_pid(dir: &Path) -> Option<i32> {
    let wanted = format!("XDG_RUNTIME_DIR={}", dir.join("run").display());
    std::fs::read_dir("/proc").ok()?.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<i32>().ok()).find(
        |&pid| {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let named =
                comm.trim() == "wireplumber" || exe.ends_with("/wireplumber") || exe.ends_with("/.wireplumber-wrapped");
            named
                && std::fs::read(format!("/proc/{pid}/environ"))
                    .is_ok_and(|env| env.split(|&b| b == 0).any(|var| var == wanted.as_bytes()))
        },
    )
}

/// WirePlumber is stopped and started again: the devices are listed again. Whether a volume that was set comes back is a
/// finding, printed for the report (not an assertion).
#[test]
fn a_restarted_wireplumber_brings_the_devices_back() {
    let _serial = serial();
    let dir = scenario_dir("pw-wireplumber");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let id = id_of(&audio, "speakers");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    audio.set_volume(id, 0.3).expect("the volume is set");
    wait_wpctl(id, "wpctl to show 0.30", |v, _| close_wpctl(v, 0.3));

    let pid = wireplumber_pid(&dir).expect("the WirePlumber of the setup");
    // SAFETY: the pid is the WirePlumber of this setup (its environment has the runtime directory of the setup).
    unsafe { libc::kill(pid, libc::SIGTERM) };
    wait_until("WirePlumber to end", || !alive(pid));

    let _restarted = KillOnDrop(
        Command::new("wireplumber")
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("XDG_CONFIG_HOME", dir.join("home/config"))
            .env("HOME", dir.join("home"))
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", dir.join("run/bus").display()))
            .env_remove("PIPEWIRE_RUNTIME_DIR")
            .env_remove("PIPEWIRE_REMOTE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("wireplumber runs"),
    );
    let back = listing_where(&audio, "the three devices after the WirePlumber restart", |l| {
        l.connected && l.devices.len() == 3
    });
    let (outside, _) = wpctl_volume(id);
    eprintln!(
        "finding (h): after WirePlumber was stopped and started, the speakers volume reads {outside:.2} with wpctl and {:.2} in the listing (set to 0.30)",
        device(&back, "speakers").volume
    );
}

/// The test card (`tests/test_card.c`, ADR 0113, #330): a SPA device that exports itself on the private PipeWire with the profile
/// `profile` (0 is off). Compiled with `cc` and `pkg-config` (the devshell has both) into the scenario's directory. It ends with
/// the guard: it asks for PR_SET_PDEATHSIG, so it also ends when this test process does. Its output (one line per accepted set)
/// goes to `test_card.out` in the directory.
fn test_card(dir: &Path, profile: u32) -> KillOnDrop {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/test_card.c");
    let binary = dir.join("test_card");
    let flags = Command::new("pkg-config")
        .args(["--cflags", "--libs", "libpipewire-0.3"])
        .output()
        .expect("pkg-config runs: the tests need the devshell");
    assert!(flags.status.success(), "pkg-config does not find libpipewire-0.3: run the tests in the devshell");
    let built = Command::new("cc")
        .arg("-o")
        .arg(&binary)
        .arg(&source)
        .args(String::from_utf8_lossy(&flags.stdout).split_whitespace())
        .output()
        .expect("cc runs: the tests need the devshell");
    assert!(built.status.success(), "cc of tests/test_card.c failed: {}", String::from_utf8_lossy(&built.stderr));
    let output = File::create(dir.join("test_card.out")).expect("the output file of the test card");
    KillOnDrop(
        Command::new(&binary)
            .arg(profile.to_string())
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(Stdio::null())
            .spawn()
            .expect("the test card runs"),
    )
}

/// The output of the test card so far: one line per accepted set.
fn card_output(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("test_card.out")).unwrap_or_default()
}

/// A null sink made by `pw-cli` on the device `device` (the card) and its card profile device 0, so that it has the ports of
/// that device. The client is kept open until the guard is dropped.
fn make_card_sink(name: &str, device: u32) -> KillOnDrop {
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
        "create-node adapter {{ factory.name=support.null-audio-sink node.name={name} node.description={name} media.class=Audio/Sink audio.position=[ FL FR ] device.id={device} card.profile.device=0 }}"
    )
    .and_then(|_| input.flush())
    .expect("pw-cli takes the command");
    maker
}

/// The card of the test card, once the listing has it.
fn card_named<'a>(listing: &'a Listing, title: &str) -> &'a Card {
    listing.cards.iter().find(|c| c.title == title).unwrap_or_else(|| panic!("no card {title} in {listing:?}"))
}

/// The test card starts off, and WirePlumber chooses a profile for it when it appears (here analog, the best one that is
/// available): the listing shows its profiles at once, and the profile of WirePlumber's choice. Kachel cannot hold a card off
/// before it can set profiles (ADR 0113, #330, run b step 6).
#[test]
fn a_card_is_listed_with_its_profiles_and_wireplumber_chooses_one() {
    let _serial = serial();
    let dir = scenario_dir("pw-card-listed");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let _card = test_card(&dir, 0);
    let listing = listing_where(&audio, "the test card to be listed with WirePlumber's profile", |l| {
        l.cards.iter().any(|c| c.title == "Test Card" && c.profile == Some(1))
    });
    let card = card_named(&listing, "Test Card");
    assert_eq!(card.name, "test_card", "{card:?}");
    let profiles: Vec<(&str, bool)> = card.profiles.iter().map(|p| (p.name.as_str(), p.available)).collect();
    assert_eq!(profiles, vec![("off", true), ("analog", true), ("headset", false)], "{card:?}");
    assert!(listing.devices.iter().all(|d| d.card != Some(card.id)), "no sink of the card yet: {listing:?}");
}

#[test]
fn a_card_with_a_profile_gives_its_sink_the_ports_of_its_profile_device() {
    let _serial = serial();
    let dir = scenario_dir("pw-card-ports");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let _card = test_card(&dir, 1);
    let listing = listing_where(&audio, "the test card with its analog profile", |l| {
        l.cards.iter().any(|c| c.title == "Test Card" && c.profile == Some(1))
    });
    let card_id = card_named(&listing, "Test Card").id;
    let _sink = make_card_sink("card_sink", card_id);
    let listing = listing_where(&audio, "the sink of the card", |l| {
        l.devices.iter().any(|d| d.name == "card_sink" && d.card == Some(card_id))
    });
    let sink = device(&listing, "card_sink");
    let ports: Vec<(&str, Plug, bool)> = sink.ports.iter().map(|p| (p.name.as_str(), p.plug, p.chosen)).collect();
    assert_eq!(
        ports,
        vec![("speaker", Plug::Unknown, true), ("headphones", Plug::Unplugged, false)],
        "the speaker is the chosen port; the headphones are listed, unplugged: {sink:?}"
    );
    assert_eq!(sink.ports[0].title, "Speaker");
}

#[test]
fn a_card_that_leaves_the_list_takes_its_sink_card_with_it() {
    let _serial = serial();
    let dir = scenario_dir("pw-card-gone");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let card = test_card(&dir, 1);
    let listing = listing_where(&audio, "the test card", |l| l.cards.iter().any(|c| c.title == "Test Card"));
    let card_id = card_named(&listing, "Test Card").id;
    let _sink = make_card_sink("card_sink", card_id);
    listing_where(&audio, "the sink of the card", |l| l.devices.iter().any(|d| d.card == Some(card_id)));
    drop(card);
    let listing =
        listing_where(&audio, "the test card to leave the list", |l| l.cards.iter().all(|c| c.title != "Test Card"));
    assert!(listing.devices.iter().all(|d| d.card.is_none() && d.ports.is_empty()), "{listing:?}");
}

#[test]
fn a_profile_set_reaches_the_card_and_the_listing_shows_it_at_once() {
    let _serial = serial();
    let dir = scenario_dir("pw-set-profile");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let _card = test_card(&dir, 1);
    let listing = listing_where(&audio, "the test card with its analog profile", |l| {
        l.cards.iter().any(|c| c.title == "Test Card" && c.profile == Some(1))
    });
    let card_id = card_named(&listing, "Test Card").id;
    // The headset is not available, and it can still be chosen (ADR 0113, #330).
    assert_eq!(audio.set_profile(card_id, 9), Err(format!("the card {card_id} has no profile 9")));
    assert_eq!(audio.set_profile(card_id, 2), Ok(()));
    let listing = audio.listing();
    assert_eq!(card_named(&listing, "Test Card").profile, Some(2), "the set is shown at once: {listing:?}");
    wait_until("the test card to accept the profile 2 with save", || card_output(&dir).contains("profile 2 save=1"));
    // WirePlumber does not keep a profile that is not available: the headset of the test card is (ADR 0113, #330). After the
    // shown time (5 s) the listing is PipeWire's again, which is the analog profile.
    listing_where(&audio, "WirePlumber back on the analog profile 1 after the set of the unavailable profile 2", |l| {
        l.cards.iter().any(|c| c.title == "Test Card" && c.profile == Some(1))
    });
}

#[test]
fn a_port_set_reaches_the_route_of_the_card_and_the_port_is_chosen() {
    let _serial = serial();
    let dir = scenario_dir("pw-set-port");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let _card = test_card(&dir, 1);
    let listing = listing_where(&audio, "the test card with its analog profile", |l| {
        l.cards.iter().any(|c| c.title == "Test Card" && c.profile == Some(1))
    });
    let card_id = card_named(&listing, "Test Card").id;
    let _sink = make_card_sink("card_sink", card_id);
    let listing = listing_where(&audio, "the sink of the card with its speaker chosen", |l| {
        l.devices.iter().any(|d| d.name == "card_sink" && d.ports.iter().any(|p| p.chosen && p.name == "speaker"))
    });
    let sink_id = device(&listing, "card_sink").id;
    assert_eq!(audio.set_port(sink_id, 3), Err(format!("the device {sink_id} has no port 3")));
    // The headphones are unplugged, and they can still be chosen.
    assert_eq!(audio.set_port(sink_id, 1), Ok(()));
    let chosen = |l: &Listing| -> Vec<String> {
        device(l, "card_sink").ports.iter().filter(|p| p.chosen).map(|p| p.name.clone()).collect()
    };
    assert_eq!(chosen(&audio.listing()), vec!["headphones".to_string()], "the set is shown at once");
    wait_until("the test card to accept the route 1 without volumes", || {
        card_output(&dir).contains("route 1 device=0 save=1 volumes=none")
    });
    listing_where(&audio, "the headphones to be the chosen port of the sink", |l| {
        chosen(l) == vec!["headphones".to_string()]
    });
}

#[test]
fn a_balance_set_reaches_the_channels_of_the_device_and_the_listing_shows_it_at_once() {
    let _serial = serial();
    let dir = scenario_dir("pw-set-balance");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let id = id_of(&audio, "speakers");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    let set = Command::new("pw-cli")
        .args(["set-param", &id.to_string(), "Props", "{ channelVolumes: [0.5, 0.5] }"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("pw-cli runs");
    assert!(set.success(), "pw-cli set-param failed");
    let balance_is = |l: &Listing, want: f64| device(l, "speakers").balance.is_some_and(|b| close(b, want));
    listing_where(&audio, "the even balance of speakers", |l| balance_is(l, 0.0));

    assert!(audio.set_balance(999_999, 0.5).is_err(), "a device that is not there is refused");
    assert_eq!(audio.set_balance(id, 1.0), Ok(()));
    assert!(balance_is(&audio.listing(), 1.0), "the balance is shown at once");
    // The loudest channel keeps the volume of 0.5; the left one is silent.
    wait_until("the balance 1.0: channels 0.0 and 0.5", || {
        channel_volumes(id).is_some_and(|c| c.len() == 2 && close(c[0], 0.0) && close(c[1], 0.5))
    });
    listing_where(&audio, "the balance 1.0 of speakers from its channels", |l| balance_is(l, 1.0));

    assert_eq!(audio.set_balance(id, -0.5), Ok(()));
    // The right side is turned down to (1 - 0.5) cubed of the loud level: 0.0625 (ADR 0113, #330; it was 0.25).
    wait_until("the balance -0.5: channels 0.5 and 0.0625", || {
        channel_volumes(id).is_some_and(|c| c.len() == 2 && close(c[0], 0.5) && close(c[1], 0.0625))
    });
    listing_where(&audio, "the balance -0.5 of speakers", |l| balance_is(l, -0.5));
}

/// Whether the links of `from` exist and all of them go to `to` (a stereo stream has one link per channel).
fn links_all_to(from: u32, to: u32) -> bool {
    let targets = link_targets(from);
    !targets.is_empty() && targets.iter().all(|&target| target == u64::from(to))
}

/// The device of a stream in the listing, and whether it follows the default.
fn stream_device_of(audio: &Audio, stream: u32) -> (Option<u32>, bool) {
    let listing = audio.listing();
    let stream = listing.streams.iter().find(|s| s.id == stream).expect("the stream is listed");
    (stream.device, stream.follows)
}

#[test]
fn a_playing_stream_is_moved_to_headphones_and_follows_the_default_again() {
    let _serial = serial();
    let dir = scenario_dir("pw-stream-device");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let speakers = id_of(&audio, "speakers");
    let headphones = id_of(&audio, "headphones");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    let player = playback_stream();
    let stream = listing_where(&audio, "the playback stream of pw-cat", |l| !l.streams.is_empty()).streams[0].id;
    wait_until("the stream on the default output", || links_all_to(stream, speakers));
    assert_eq!(stream_device_of(&audio, stream), (Some(speakers), true), "it follows the default");

    // An explicit device: shown at once, and the links say so.
    assert_eq!(audio.set_stream_device(stream, Some(headphones)), Ok(()));
    assert_eq!(stream_device_of(&audio, stream), (Some(headphones), false), "shown at once");
    wait_until("the stream on headphones", || links_all_to(stream, headphones));
    assert_eq!(stream_device_of(&audio, stream), (Some(headphones), false));

    // The default changes: the stream keeps its own device.
    audio.set_default(headphones).expect("the default output is set");
    wait_until("the default to be headphones", || default_is("@DEFAULT_AUDIO_SINK@", headphones));
    assert_eq!(audio.set_stream_device(stream, Some(speakers)), Ok(()));
    wait_until("the stream on speakers", || links_all_to(stream, speakers));
    audio.set_default(headphones).expect("the default output is kept");
    assert_eq!(stream_device_of(&audio, stream), (Some(speakers), false), "the default did not move the stream");

    // None: the stream follows the default again, which is headphones.
    assert_eq!(audio.set_stream_device(stream, None), Ok(()));
    wait_until("the stream back on the default", || links_all_to(stream, headphones));
    assert_eq!(stream_device_of(&audio, stream), (Some(headphones), true));
    drop(player);
}

#[test]
fn a_recording_stream_reads_its_microphone() {
    let _serial = serial();
    let dir = scenario_dir("pw-record-device");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let mic = id_of(&audio, "mic");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    let _recorder = KillOnDrop(
        Command::new("pw-cat")
            .args(["-r", "--raw", "-P"])
            .arg(r#"{ media.name="Recording" application.name="Recorder" }"#)
            .arg("/dev/null")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("pw-cat runs"),
    );
    let stream =
        listing_where(&audio, "the recording stream of pw-cat", |l| l.streams.iter().any(|s| s.recording)).streams;
    let recording = stream.iter().find(|s| s.recording).expect("a recording stream").id;
    wait_until("the recording stream on the microphone", || stream_device_of(&audio, recording) == (Some(mic), true));
}

#[test]
fn the_volume_of_the_sink_of_a_card_goes_to_its_route_and_the_card_line_shows_it() {
    let _serial = serial();
    let dir = scenario_dir("pw-card-volume");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let _card = test_card(&dir, 1);
    let listing = listing_where(&audio, "the test card with its analog profile", |l| {
        l.cards.iter().any(|c| c.title == "Test Card" && c.profile == Some(1))
    });
    let card_id = card_named(&listing, "Test Card").id;
    let _sink = make_card_sink("card_sink", card_id);
    listing_where(&audio, "the sink of the card with its speaker chosen", |l| {
        l.devices.iter().any(|d| d.name == "card_sink" && d.ports.iter().any(|p| p.chosen && p.name == "speaker"))
    });
    let sink_id = device(&audio.listing(), "card_sink").id;
    audio.set_volume(sink_id, 0.5).expect("the volume of the sink is set");
    // The volume 0.5 is 0.125 linear: the route of the sink carries it, as its line in the card's output shows.
    wait_until("the card line with the volume 0.125 of the sink", || card_output(&dir).contains("volumes=0.125"));
}

#[test]
fn a_profile_off_reaches_the_card_and_a_volume_of_its_sink_goes_to_no_route_while_it_is_held() {
    let _serial = serial();
    let dir = scenario_dir("pw-card-off");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let _card = test_card(&dir, 1);
    let listing = listing_where(&audio, "the test card with its analog profile", |l| {
        l.cards.iter().any(|c| c.title == "Test Card" && c.profile == Some(1))
    });
    let card_id = card_named(&listing, "Test Card").id;
    let _sink = make_card_sink("card_sink", card_id);
    listing_where(&audio, "the sink of the card with its speaker chosen", |l| {
        l.devices.iter().any(|d| d.name == "card_sink" && d.ports.iter().any(|p| p.chosen))
    });
    let sink_id = device(&audio.listing(), "card_sink").id;
    assert_eq!(audio.set_profile(card_id, 0), Ok(()));
    wait_until("the card line of the profile 0 with save", || card_output(&dir).contains("profile 0 save=1"));
    // WirePlumber either holds the off profile or goes back to analog: it differs from run to run (#330). Only a held off
    // profile has no route, so the volume of the sink must not get a route line then.
    std::thread::sleep(Duration::from_secs(2));
    let held = audio.listing().cards.iter().any(|c| c.id == card_id && c.profile == Some(0));
    if held {
        let routes_before = card_output(&dir).matches("route ").count();
        audio.set_volume(sink_id, 0.3).expect("the volume of the sink is set");
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(card_output(&dir).matches("route ").count(), routes_before, "no route line: {}", card_output(&dir));
    }
}

#[test]
fn a_volume_of_zero_keeps_the_balance_and_the_next_volume_has_it() {
    let _serial = serial();
    let dir = scenario_dir("pw-zero-balance");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let id = id_of(&audio, "speakers");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    let set = Command::new("pw-cli")
        .args(["set-param", &id.to_string(), "Props", "{ channelVolumes: [0.5, 0.5] }"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("pw-cli runs");
    assert!(set.success(), "pw-cli set-param failed");
    audio.set_balance(id, -0.5).expect("the balance is set");
    wait_until("the balance -0.5: channels 0.5 and 0.0625", || {
        channel_volumes(id).is_some_and(|c| c.len() == 2 && close(c[0], 0.5) && close(c[1], 0.0625))
    });
    audio.set_volume(id, 0.0).expect("the volume is set to zero");
    wait_until("the channels at zero", || channel_volumes(id).is_some_and(|c| c.iter().all(|&v| close(v, 0.0))));
    listing_where(&audio, "the balance -0.5 kept at volume zero", |l| {
        device(l, "speakers").balance.is_some_and(|b| close(b, -0.5))
    });
    // The next volume keeps the balance: 0.5 is 0.125 linear, the right side 0.125 of the left.
    audio.set_volume(id, 0.5).expect("the volume is set");
    wait_until("the channels 0.125 and 0.015625: the balance kept", || {
        channel_volumes(id).is_some_and(|c| c.len() == 2 && close(c[0], 0.125) && close(c[1], 0.015625))
    });
    listing_where(&audio, "the balance -0.5 after the volume", |l| {
        device(l, "speakers").balance.is_some_and(|b| close(b, -0.5))
    });
}

#[test]
fn a_mic_has_no_balance_and_a_balance_set_above_one_reads_one() {
    let _serial = serial();
    let dir = scenario_dir("pw-mic-balance");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let speakers = id_of(&audio, "speakers");
    let listing = listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    assert_eq!(device(&listing, "mic").balance, None, "the mic is mono: it has no left and right channel");
    audio.set_volume(speakers, 0.5).expect("the volume is set");
    assert_eq!(audio.set_balance(speakers, 5.0), Ok(()), "a balance above 1 is limited, not refused");
    wait_until("the channels of a balance of 1: the left is silent", || {
        channel_volumes(speakers).is_some_and(|c| c.len() == 2 && close(c[0], 0.0) && close(c[1], 0.125))
    });
    listing_where(&audio, "the balance 1 of speakers", |l| {
        device(l, "speakers").balance.is_some_and(|b| close(b, 1.0))
    });
}

#[test]
fn a_killed_pipewire_empties_the_cards_the_ports_the_streams_and_the_wants() {
    let _serial = serial();
    let dir = scenario_dir("pw-kill-all");
    let setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let _card = test_card(&dir, 1);
    let listing = listing_where(&audio, "the test card with its analog profile", |l| {
        l.cards.iter().any(|c| c.title == "Test Card" && c.profile == Some(1))
    });
    let card_id = card_named(&listing, "Test Card").id;
    let _sink = make_card_sink("card_sink", card_id);
    listing_where(&audio, "the sink of the card with its speaker chosen", |l| {
        l.devices.iter().any(|d| d.name == "card_sink" && d.ports.iter().any(|p| p.chosen))
    });
    let player = playback_stream();
    listing_where(&audio, "the playback stream of pw-cat", |l| !l.streams.is_empty());
    // A set under way when PipeWire goes: it is a wanted value until the kill.
    let _ = audio.set_profile(card_id, 2);
    let pid = setup.pipewire_pid();
    // SAFETY: the pid is the PipeWire process of this setup, started by it and not yet ended.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let gone = listing_where(&audio, "the listing to be disconnected", |l| !l.connected);
    assert!(gone.cards.is_empty() && gone.devices.is_empty() && gone.streams.is_empty(), "{gone:?}");
    assert_eq!(audio.set_profile(card_id, 1), Err("PipeWire is not connected".to_string()));
    drop(player);
}

// The spectrum (#355): a reader is a channel of frames that a small event loop of the test reads.

/// A reader of the spectrum: the frames of the thread, read by an event loop of the test.
struct Reader {
    key: u64,
    events: calloop::EventLoop<'static, Vec<kachel_ir::audio::SpectrumFrame>>,
    frames: Vec<kachel_ir::audio::SpectrumFrame>,
}

impl Reader {
    /// Starts a reader of `bands` bands at `rate` a second on the running thread.
    fn start(audio: &Audio, bands: usize, rate: u32) -> Reader {
        let (sender, receiver) = calloop::channel::channel::<kachel_ir::audio::SpectrumFrame>();
        let events = calloop::EventLoop::try_new().expect("an event loop");
        events
            .handle()
            .insert_source(receiver, |event, _, frames: &mut Vec<kachel_ir::audio::SpectrumFrame>| {
                if let calloop::channel::Event::Msg(frame) = event {
                    frames.push(frame);
                }
            })
            .expect("the channel is a source of the loop");
        let key = audio.spectrum_listen(bands, rate, sender);
        Reader { key, events, frames: Vec::new() }
    }

    /// Reads the frames that come in for up to `wait`, and keeps the newest one only.
    fn pump(&mut self, wait: Duration) {
        self.events.dispatch(Some(wait), &mut self.frames).expect("the event loop runs");
        if let Some(newest) = self.frames.pop() {
            self.frames.clear();
            self.frames.push(newest);
        }
    }

    /// The newest values, once `check` holds for them; panics with `what` after 10 seconds.
    fn values_where(&mut self, what: &str, check: impl Fn(&[f64]) -> bool) -> Vec<f64> {
        let deadline = Instant::now() + LIMIT;
        loop {
            self.pump(Duration::from_millis(50));
            if let Some(frame) = self.frames.last() {
                if check(&frame.values) {
                    return frame.values.clone();
                }
            }
            let last = self.frames.last().map(|f| f.values.clone());
            assert!(Instant::now() < deadline, "waited 10 s for {what}; the last values were {last:?}");
        }
    }
}

/// A raw file of 32-bit floats at 48 kHz, mono: a sine of `hz` at `amplitude` for `seconds`.
fn tone_file(dir: &Path, hz: f64, amplitude: f64, seconds: f64) -> PathBuf {
    let path = dir.join(format!("tone-{hz}.raw"));
    let mut bytes = Vec::new();
    for i in 0..(seconds * 48_000.0) as usize {
        let sample = amplitude * (2.0 * std::f64::consts::PI * hz * i as f64 / 48_000.0).sin();
        bytes.extend((sample as f32).to_le_bytes());
    }
    std::fs::write(&path, bytes).expect("the tone file is written");
    path
}

/// A `pw-cat` that plays the raw tone file to the default output, until it ends or is dropped.
fn tone_play(file: &Path) -> KillOnDrop {
    KillOnDrop(
        Command::new("pw-cat")
            .args(["-p", "--raw", "--format", "f32", "--rate", "48000", "--channels", "1", "-P"])
            .arg(r#"{ media.name="Tone" application.name="Tone" }"#)
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("pw-cat runs"),
    )
}

/// The ids of the nodes that `pw-dump` shows under the name of the spectrum's stream.
fn spectrum_nodes() -> Vec<u32> {
    pw_dump()
        .as_array()
        .expect("pw-dump prints a list")
        .iter()
        .filter(|o| o["info"]["props"]["node.name"] == "kachel-spectrum")
        .filter_map(|o| o["id"].as_u64().map(|id| id as u32))
        .collect()
}

/// A tone of 1000 Hz is in its band of the spectrum, the band is the loudest one, and the values fall to zero when it ends.
#[test]
fn a_tone_is_in_its_band_and_the_values_come_to_rest() {
    let _serial = serial();
    let dir = scenario_dir("pw-spectrum-tone");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    let tone = tone_file(&dir, 1000.0, 0.5, 4.0);
    let mut reader = Reader::start(&audio, 8, 30);
    let _play = tone_play(&tone);
    let wanted = kachel_ir::audio::spectrum::band_edges(8)
        .windows(2)
        .position(|edge| 1000.0 >= edge[0] && 1000.0 < edge[1])
        .expect("1000 Hz is in a band");
    let values = reader.values_where("the tone to be the loudest band", |v| {
        v.iter().enumerate().all(|(b, level)| b == wanted || *level < v[wanted]) && v[wanted] > 0.5
    });
    assert!(values[wanted] > 0.5, "the tone is in band {wanted}: {values:?}");
    drop(_play);
    // After the tone ends the values fall at 2.0 a second: from about one to zero in under a second.
    reader.values_where("the values to come to rest at zero", |v| v.iter().all(|level| *level == 0.0));
}

/// The stream of the spectrum exists while a reader does, and it goes within a second after the last one.
#[test]
fn the_spectrum_stream_exists_only_while_a_reader_does() {
    let _serial = serial();
    let dir = scenario_dir("pw-spectrum-reader");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    assert!(spectrum_nodes().is_empty(), "no stream before the first reader: {:?}", spectrum_nodes());
    let mut reader = Reader::start(&audio, 4, 10);
    wait_until("the stream of the spectrum to exist", || !spectrum_nodes().is_empty());
    // Silence sends no frame (the values are zero already, as the cell of a program starts with them): the reader only runs.
    reader.pump(Duration::from_millis(200));
    audio.spectrum_unlisten(reader.key);
    let ended = Instant::now();
    wait_until("the stream of the spectrum to end", || spectrum_nodes().is_empty());
    assert!(ended.elapsed() < Duration::from_secs(2), "the stream ended after {:?}", ended.elapsed());
}

/// Kachel's own stream is not listed as a stream of a program, while the reader runs.
#[test]
fn the_spectrum_stream_is_not_listed() {
    let _serial = serial();
    let dir = scenario_dir("pw-spectrum-listed");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    listing_where(&audio, "the three devices", |l| l.connected && l.devices.len() == 3);
    let mut reader = Reader::start(&audio, 4, 10);
    wait_until("the stream of the spectrum to exist", || !spectrum_nodes().is_empty());
    // Silence sends no frame (the values are zero already, as the cell of a program starts with them): the reader only runs.
    reader.pump(Duration::from_millis(200));
    let own = spectrum_nodes();
    // The thread learns the node of its own stream a turn later than PipeWire lists it: the lists are checked within 10 s.
    let listing = listing_where(&audio, "the own stream to be left out of the streams", |l| {
        l.streams.iter().all(|s| !own.contains(&s.id))
    });
    assert!(listing.streams.iter().all(|s| !own.contains(&s.id)), "the own stream {own:?} is listed");
    audio.spectrum_unlisten(reader.key);
}

/// The values go on after the default output is changed: the stream follows the default, as the playing stream does.
#[test]
fn the_spectrum_follows_a_new_default_output() {
    let _serial = serial();
    let dir = scenario_dir("pw-spectrum-default");
    let _setup = Setup::start(&dir);
    let audio = Audio::new().expect("the service");
    audio.ensure_started().expect("the thread");
    let headphones = id_of(&audio, "headphones");
    let tone = tone_file(&dir, 440.0, 0.5, 30.0);
    let mut reader = Reader::start(&audio, 8, 30);
    let _play = tone_play(&tone);
    let wanted = kachel_ir::audio::spectrum::band_edges(8)
        .windows(2)
        .position(|edge| 440.0 >= edge[0] && 440.0 < edge[1])
        .expect("440 Hz is in a band");
    reader.values_where("the tone before the change", |v| v[wanted] > 0.5);
    audio.set_default(headphones).expect("the default output is set");
    wait_until("the headphones to be the default output", || default_is("@DEFAULT_AUDIO_SINK@", headphones));
    reader.values_where("the tone after the change", |v| v[wanted] > 0.5);
}
