//! `kachel/region` (#353) on the private bus (ADR 0102, point 7). A stand-in of timedate1 and locale1 owns their names on the
//! private bus. The program sets the zone, and the test plays systemd: it points the zone file of the system (`/etc/localtime`,
//! here `KACHEL_LOCALTIME`) at the new zone and announces `PropertiesChanged`. The clock of the program must follow, and the
//! region must say the zone. The real systemd is never reached, and a real change on a real machine is not checked here.

mod common;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::bus::PrivateBus;
use common::{WithBackend, NO_BUS, PROGRAM_BACKENDS};
use zbus::Variant as Value;

/// What the stand-in knows: the zone it reports, and the zones that were asked for by `SetTimezone`, in order.
#[derive(Default)]
struct Shared {
    zone: String,
    requests: Vec<String>,
}

/// timedate1 of the stand-in: the zone, the network time (off, and not changeable here), and the zones it lists.
struct Timedate(Arc<Mutex<Shared>>);

#[zbus::interface(name = "org.freedesktop.timedate1")]
impl Timedate {
    #[zbus(property)]
    fn timezone(&self) -> String {
        self.0.lock().expect("the state is held").zone.clone()
    }

    #[zbus(property, name = "CanNTP")]
    fn can_ntp(&self) -> bool {
        true
    }

    #[zbus(property, name = "NTP")]
    fn ntp(&self) -> bool {
        false
    }

    #[zbus(property, name = "NTPSynchronized")]
    fn ntp_synchronized(&self) -> bool {
        false
    }

    fn list_timezones(&self) -> Vec<String> {
        vec!["Asia/Tokyo".to_string(), "Europe/Berlin".to_string()]
    }

    fn set_timezone(&self, name: String, _interactive: bool) -> zbus::fdo::Result<()> {
        self.0.lock().expect("the state is held").requests.push(name);
        Ok(())
    }

    #[zbus(name = "SetNTP")]
    fn set_ntp(&self, _on: bool, _interactive: bool) -> zbus::fdo::Result<()> {
        Ok(())
    }
}

/// locale1 of the stand-in: the language and one format.
struct Locale;

#[zbus::interface(name = "org.freedesktop.locale1")]
impl Locale {
    #[zbus(property)]
    fn locale(&self) -> Vec<String> {
        vec!["LANG=de_DE.UTF-8".to_string(), "LC_TIME=de_DE.UTF-8".to_string()]
    }
}

/// The program: it starts the region, sets the zone, and prints the clock's text and the region's zone, every 50 ms.
const PROGRAM: &str = r#"import "kachel/region"
import "std/time"

-- A Time kept in a state: its text follows a change of the zone (ADR 0025, #338).
state moment = time.current()
derived text = time.format(moment, "%Z %z")

fn report()
  print("{text} {region.zone()}")
  time.after(50ms, fn() report() end)
end

pub fn main()
  region.start()
  region.set_zone("Asia/Tokyo", fn(r) match r
    Ok(_) => print("set ok")
    Err(p) => print("set failed: {p.text}")
  end end)
  report()
end
"#;

/// A directory of one test with the program and the zone files of the system (`zoneinfo/<zone>`).
fn project(name: &str, backend: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("region_{name}_{backend}"));
    let _ = fs::remove_dir_all(&dir);
    for zone in ["Asia/Tokyo", "Europe/Berlin"] {
        let file = dir.join("zoneinfo").join(zone);
        fs::create_dir_all(file.parent().expect("a directory")).expect("a directory");
        fs::write(&file, b"TZif").expect("a zone file");
    }
    fs::create_dir_all(dir.join("plain")).expect("a directory");
    fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
    dir
}

/// Points `dir/localtime` at the zone `zone`, by a new link renamed over the old one (as systemd does).
fn point_to(dir: &Path, zone: &str) {
    let next = dir.join("localtime.next");
    let _ = fs::remove_file(&next);
    symlink(dir.join("zoneinfo").join(zone), &next).expect("a link is made");
    fs::rename(&next, dir.join("localtime")).expect("the link is replaced");
}

/// The stand-in of timedate1 and locale1 on the private bus, kept alive by the returned connection.
fn stand_in(bus: &PrivateBus, shared: Arc<Mutex<Shared>>) -> zbus::Connection {
    zbus::block_on(async {
        zbus::connection::Builder::address(bus.address.as_str())
            .name("org.freedesktop.timedate1")
            .serve_at("/org/freedesktop/timedate1", Timedate(shared))
            .name("org.freedesktop.locale1")
            .serve_at("/org/freedesktop/locale1", Locale)
            .build()
            .await
            .expect("the stand-in connects")
    })
}

/// What systemd announces after a change of the zone: `PropertiesChanged` of timedate1 with the new zone.
fn announce(connection: &zbus::Connection, zone: &str) {
    let mut changed: HashMap<&str, Value> = HashMap::new();
    changed.insert("Timezone", Value::from(zone));
    let body = ("org.freedesktop.timedate1", changed, Vec::<&str>::new());
    zbus::block_on(connection.emit_signal(
        None::<&str>,
        "/org/freedesktop/timedate1",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        &body,
    ))
    .expect("the signal is sent");
}

/// A `kachel run` of the program on the private bus, whose lines are read by a thread.
struct Run {
    child: Child,
    lines: Receiver<String>,
}

impl Run {
    fn start(dir: &Path, backend: &str, system: &str) -> Run {
        let errors = fs::File::create(dir.join("stderr.txt")).expect("the stderr file is made");
        let mut command = common::kachel();
        command
            // `fs=plain` is a system without the NixOS marker of a fixed zone, whatever the machine of the test is.
            .args(["run", "--real", "dbus", "--fake", "fs=plain"])
            .with_backend(backend)
            .arg("main.kl")
            .current_dir(dir)
            .env("KACHEL_LOCALTIME", dir.join("localtime"))
            .env("DBUS_SESSION_BUS_ADDRESS", NO_BUS)
            .env("DBUS_SYSTEM_BUS_ADDRESS", system)
            .env_remove("TZ")
            .stdout(Stdio::piped())
            .stderr(errors);
        let mut child = command.spawn().expect("kachel runs");
        let stdout = child.stdout.take().expect("the stdout is piped");
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        Run { child, lines }
    }

    /// Reads lines until one is `want`, and returns the lines read; the test fails after 20 s.
    fn until(&self, want: &str) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("the line {want:?} did not come; the lines were {seen:?}"));
            let done = line == want;
            seen.push(line);
            if done {
                return seen;
            }
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_clock_and_the_region_follow_the_zone_that_timedate1_sets() {
    let bus = PrivateBus::start();
    for backend in PROGRAM_BACKENDS {
        let dir = project("follow", backend);
        point_to(&dir, "Europe/Berlin");
        let shared = Arc::new(Mutex::new(Shared { zone: "Europe/Berlin".to_string(), requests: Vec::new() }));
        let connection = stand_in(&bus, shared.clone());
        let run = Run::start(&dir, backend, &bus.address);

        // The call reached the service. Its answer comes before the first report with a zone, so it is waited for first:
        // `until` drops the lines before the one it wants.
        run.until("set ok");
        assert_eq!(shared.lock().expect("the state is held").requests, ["Asia/Tokyo"], "{backend}: the zone asked for");

        // The program's zone and clock before the change: the zone of the system. The values follow the service, not the call.
        run.until("CET +0100 Europe/Berlin");

        // What systemd does for the change: the link moves, the
        // property changes, and PropertiesChanged is sent.
        point_to(&dir, "Asia/Tokyo");
        shared.lock().expect("the state is held").zone = "Asia/Tokyo".to_string();
        announce(&connection, "Asia/Tokyo");

        // The clock and the region both follow.
        run.until("JST +0900 Asia/Tokyo");
        drop(run);
        drop(connection);
    }
}

/// The fake logs the calls of the package (ADR 0121): the two changes with their arguments, `interactive` included.
#[test]
fn the_log_of_the_fake_holds_the_changes_of_the_region() {
    let case = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/run/region");
    for backend in PROGRAM_BACKENDS {
        let log = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("region_log_{backend}.jsonl"));
        let _ = fs::remove_file(&log);
        let output = common::kachel()
            .args(["run"])
            .with_backend(backend)
            .args(["--fake", "time=clock.json", "--fake", "dbus=dbus.json", "--fake", "fs=plain", "--fake-log"])
            .arg(&log)
            .arg("main.kl")
            .current_dir(&case)
            .output()
            .expect("kachel runs");
        assert!(output.status.success(), "{backend}: the run succeeds: {}", String::from_utf8_lossy(&output.stderr));
        let recorded = fs::read_to_string(&log).expect("the log exists");
        for wanted in [
            "\"method\":\"SetTimezone\",\"args\":[{\"Str\":\"Asia/Tokyo\"},{\"Bool\":true}]",
            "\"method\":\"SetNTP\",\"args\":[{\"Bool\":true},{\"Bool\":true}]",
        ] {
            assert_eq!(recorded.matches(wanted).count(), 1, "{backend}: one {wanted} in {recorded}");
        }
    }
}
