//! The real D-Bus at the CLI seam (ADR 0102, point 7, #262 part C). Each test starts a private `dbus-daemon` of its
//! own, in a directory of its own, and a service of the test on it (`org.example.A`, with `Echo`, `Fixed`, `Fail`,
//! `Slow` and `Hang`). The programs are `kachel` runs that call the service on the private bus; the bus of the machine
//! is never reached: every test sets both bus addresses, and a test without a bus sets them to a path that does not
//! exist.

mod common;

use std::fs;
use std::future::poll_fn;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use common::{flag, NO_BUS};
use zbus::export::futures_core::Stream;
use zbus::wire::{Array, Dict, Signature, Structure, Variant};
use zbus::{Connection, MessageStream};

/// The name of the service of the test, and its object, interface and the names of its methods.
const SERVICE: &str = "org.example.A";
const TARGET: &str =
    r#"{bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"}"#;

/// The directories of the buses of this process: each test has one of its own.
static NEXT_BUS: AtomicUsize = AtomicUsize::new(0);

/// A `dbus-daemon` of the test, with its own configuration and socket. The daemon ends with the guard; `stop` ends it
/// before that (a bus that ends).
struct PrivateBus {
    dir: PathBuf,
    address: String,
    daemon: Option<Child>,
}

impl PrivateBus {
    fn start() -> PrivateBus {
        let n = NEXT_BUS.fetch_add(1, Ordering::Relaxed);
        // The socket's path is short: a path longer than 108 bytes is no socket.
        let dir = std::env::temp_dir().join(format!("kd-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the directory is made");
        let socket = dir.join("bus");
        let address = format!("unix:path={}", socket.display());
        let config = dir.join("bus.conf");
        let text = format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN\"\n \
             \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n<busconfig>\n  <type>session</type>\n  \
             <listen>{address}</listen>\n  <auth>EXTERNAL</auth>\n  <policy context=\"default\">\n    \
             <allow send_destination=\"*\" eavesdrop=\"true\"/>\n    <allow eavesdrop=\"true\"/>\n    \
             <allow own=\"*\"/>\n  </policy>\n</busconfig>\n"
        );
        fs::write(&config, text).expect("the configuration is written");
        let daemon = Command::new("dbus-daemon")
            .arg("--nofork")
            .arg(format!("--config-file={}", config.display()))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env("DBUS_SYSTEM_BUS_ADDRESS", NO_BUS)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon of the devshell starts");
        let mut bus = PrivateBus { dir, address, daemon: Some(daemon) };
        wait_until(|| socket.exists(), "the private bus listens");
        bus.daemon.as_mut().expect("the daemon runs");
        bus
    }

    /// Ends the daemon: the connections of the bus end, and the bus is not there any more.
    fn stop(&mut self) {
        if let Some(mut daemon) = self.daemon.take() {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Waits until `condition` holds, for at most 2 s on the real clock. Panics with `what` when the time is up.
fn wait_until(condition: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !condition() {
        assert!(Instant::now() < deadline, "{what} did not happen within 2 s");
        thread::sleep(Duration::from_millis(10));
    }
}

/// The service of the test on `bus`: it owns `org.example.A` and answers the methods of the test. It is ready when this
/// returns. Each call is written to `log` as `METHOD SENDER`, when it arrives.
fn start_service(bus: &PrivateBus, log: PathBuf) {
    let address = bus.address.clone();
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("the service connects");
            let owned: (String, u32) = (SERVICE.to_string(), 0);
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &owned,
                )
                .await
                .expect("the service owns its name");
            ready.send(()).expect("the test waits for the service");
            serve(connection, log).await;
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("the service is ready within 2 s");
}

/// Answers the calls that arrive on `connection`, one by one; a slow method answers on a thread of its own, so that the
/// others are answered meanwhile.
async fn serve(connection: Connection, log: PathBuf) {
    let mut stream = MessageStream::from(&connection);
    while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
        let Ok(message) = message else { return };
        let header = message.header();
        if message.message_type() != zbus::message::Type::MethodCall {
            continue;
        }
        let method = header.member().map(|m| m.to_string()).unwrap_or_default();
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        append(&log, &format!("{method} {sender}"));
        match method.as_str() {
            "Echo" => {
                let body = message.body();
                let fields: Structure = body.deserialize().expect("the arguments are read");
                connection.reply(&header, &fields).await.expect("the answer is sent");
            }
            "Fixed" => {
                let fields = fixed();
                connection.reply(&header, &fields).await.expect("the answer is sent");
            }
            "Fail" => {
                connection.reply_error(&header, "org.example.E", &"boom").await.expect("the error is sent");
            }
            "Slow" => {
                let connection = connection.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(300));
                    zbus::block_on(async {
                        connection.reply(&message.header(), &"slow").await.expect("the answer is sent");
                    });
                });
            }
            // A method that never answers: the call ends at its limit, or with the bus.
            _ => {}
        }
    }
}

/// The values the service answers to `Fixed`, typed by the service itself: each one is read back by kachel. The
/// descriptor is a file of the test, which the bus passes on.
fn fixed() -> Structure<'static> {
    let mut bytes = Array::new(&Signature::U8);
    for b in [1u8, 2, 255] {
        bytes.append(Variant::U8(b)).expect("a byte");
    }
    let mut ints = Array::new(&Signature::I32);
    ints.append(Variant::I32(-1)).expect("an int");
    let mut dict = Dict::new(&Signature::Str, &Signature::Variant);
    dict.add("k", Variant::I32(4)).expect("an entry");
    let file = fs::File::create(std::env::temp_dir().join(format!("kd-fd-{}", std::process::id())))
        .expect("the descriptor's file is created");
    let mut inner = Structure::builder();
    inner.push_value(Variant::Str("a".into()));
    inner.push_value(Variant::Array(ints));
    let mut answer = Structure::builder();
    answer.push_value(Variant::U64((1u64 << 63) | 5));
    answer.push_value(Variant::Array(Array::new(&Signature::U8)));
    answer.push_value(Variant::Array(Array::new(&Signature::Str)));
    answer.push_value(Variant::Dict(Dict::new(&Signature::Str, &Signature::Variant)));
    answer.push_value(Variant::Fd(zbus::wire::Fd::from(std::os::fd::OwnedFd::from(file))));
    answer.push_value(Variant::Array(bytes));
    answer.push_value(Variant::Structure(inner.build().expect("a struct")));
    answer.push_value(Variant::Dict(dict));
    answer.build().expect("the answer is built")
}

fn append(path: &Path, line: &str) {
    let mut file = fs::OpenOptions::new().create(true).append(true).open(path).expect("the log opens");
    writeln!(file, "{line}").expect("the log is written");
}

/// The lines of the service's log that name `method`.
fn calls_of(log: &Path, method: &str) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.split(' ').next() == Some(method))
        .map(str::to_string)
        .collect()
}

/// A directory of a test, with its program and the log of the service.
fn scratch(name: &str, program: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dbus_{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    dir
}

/// Runs `kachel` with `args` in `dir` on `address` for the session bus, and returns its output.
fn run_on(dir: &Path, backend: &str, bus: &str, args: &[&str]) -> std::process::Output {
    common::kachel()
        .args(["run", &flag(backend)])
        .args(args)
        .arg("main.kl")
        .env("DBUS_SESSION_BUS_ADDRESS", bus)
        .current_dir(dir)
        .output()
        .expect("kachel runs")
}

/// The helpers of every program: `show` prints a value with its nesting, and `show_result` prints a call's answer.
const SHOW: &str = r#"import "kachel/dbus"

fn show(indent: string, v: dbus.Value)
  match v
    dbus.Bool(b) => print("{indent}bool {b}")
    dbus.Byte(n) => print("{indent}byte {n}")
    dbus.Int16(n) => print("{indent}int16 {n}")
    dbus.UInt16(n) => print("{indent}uint16 {n}")
    dbus.Int32(n) => print("{indent}int32 {n}")
    dbus.UInt32(n) => print("{indent}uint32 {n}")
    dbus.Int64(n) => print("{indent}int64 {n}")
    dbus.UInt64(n) => print("{indent}uint64 {n}")
    dbus.Double(d) => print("{indent}double {d}")
    dbus.Str(s) => print("{indent}str {s}")
    dbus.Path(p) => print("{indent}path {p}")
    dbus.Signature(s) => print("{indent}signature {s}")
    dbus.Bytes(b) => print("{indent}bytes {dbus.bytes_len(b)}")
    dbus.Fd(n) => print("{indent}fd {n}")
    dbus.Array(sig, items) => show_array(indent, sig, items)
    dbus.Dict(ks, vs, entries) => show_dict(indent, ks, vs, entries)
    dbus.Struct(fields) => show_fields(indent, fields)
    dbus.Variant(inner) => show_inner(indent, inner)
  end
end

fn show_array(indent: string, sig: string, items: [dbus.Value])
  print("{indent}array {sig} {len(items)}")
  for item in items do show(indent .. "  ", item) end
end

fn show_fields(indent: string, fields: [dbus.Value])
  print("{indent}struct {len(fields)}")
  for field in fields do show(indent .. "  ", field) end
end

fn show_dict(indent: string, ks: string, vs: string, entries: [(dbus.Value, dbus.Value)])
  print("{indent}dict {ks} {vs} {len(entries)}")
  for (k, v) in entries do
    show(indent .. "  ", k)
    show(indent .. "  ", v)
  end
end

fn show_inner(indent: string, inner: dbus.Value)
  print("{indent}variant")
  show(indent .. "  ", inner)
end

fn show_result(result: Result[[dbus.Value], dbus.Error])
  match result
    Ok(values) => for v in values do show("", v) end
    Err(error) => print("{error.name}: {error.message}")
  end
end
"#;

#[test]
fn every_type_goes_to_the_service_and_back() {
    for backend in common::BACKENDS {
        let mut bus = PrivateBus::start();
        let log = bus.dir.join("calls.log");
        start_service(&bus, log.clone());
        let program = format!(
            r#"{SHOW}
pub fn main()
  dbus.call({TARGET}, "Echo", [dbus.Bool(true), dbus.Byte(7), dbus.Int16(-300), dbus.UInt16(65000),
    dbus.Int32(-5), dbus.UInt32(4000000000), dbus.Int64(-9000000000), dbus.UInt64(9000000000), dbus.Double(1.5),
    dbus.Str("héllo"), dbus.Path("/a/b"), dbus.Signature("a\{{sv}}"), dbus.Array("i", [dbus.Int32(1), dbus.Int32(2)]),
    dbus.Array("s", []), dbus.Dict("s", "v", []), dbus.Dict("s", "v", [(dbus.Str("k"), dbus.Variant(dbus.Int32(4)))]),
    dbus.Struct([dbus.Int32(1), dbus.Struct([dbus.Str("n")])]), dbus.Variant(dbus.Variant(dbus.Int32(9)))],
    fn(r) show_result(r) end)
end
"#
        );
        let dir = scratch("roundtrip", &program);
        let output = run_on(&dir, backend, &bus.address, &["--real", "dbus"]);
        assert!(
            output.status.success(),
            "{backend}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = "bool true\nbyte 7\nint16 -300\nuint16 65000\nint32 -5\nuint32 4000000000\nint64 -9000000000\n\
            uint64 9000000000\ndouble 1.5\nstr héllo\npath /a/b\nsignature a{sv}\narray i 2\n  int32 1\n  int32 2\n\
            array s 0\ndict s v 0\ndict s v 1\n  str k\n  variant\n    int32 4\n\
            struct 2\n  int32 1\n  struct 1\n    str n\nvariant\n  variant\n    int32 9\n";
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{backend}: each value comes back as it went");
        assert_eq!(calls_of(&log, "Echo").len(), 1, "{backend}: the service got one call");
        bus.stop();
    }
}

#[test]
fn the_service_answers_every_type_and_kachel_reads_it() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let log = bus.dir.join("calls.log");
        start_service(&bus, log.clone());
        let program = format!(
            r#"{SHOW}
pub fn main()
  dbus.call({TARGET}, "Fixed", [], fn(r) show_result(r) end)
end
"#
        );
        let dir = scratch("fixed", &program);
        let output = run_on(&dir, backend, &bus.address, &["--real", "dbus"]);
        assert!(output.status.success(), "{backend}: {}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        // The descriptor is a number of this process, and it is closed when the reply is read: its number is printed.
        let fd_line = text.lines().find(|line| line.starts_with("fd ")).expect("the descriptor is shown");
        let expected = format!(
            "uint64 9223372036854775807\nbytes 0\narray s 0\ndict s v 0\n{fd_line}\nbytes 3\n\
             struct 2\n  str a\n  array i 1\n    int32 -1\ndict s v 1\n  str k\n  variant\n    int32 4\n"
        );
        assert_eq!(text, expected, "{backend}: each value is read as its type");
    }
}

#[test]
fn an_answer_that_comes_after_the_limit_is_dropped() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log.clone());
    let program = format!(
        r#"{SHOW}
import "std/time"

pub fn main()
  dbus.call_within({TARGET}, "Slow", [], 100ms, fn(r) show_result(r) end)
  time.after(800ms, fn() print("end") end)
end
"#
    );
    let dir = scratch("late", &program);
    let output = run_on(&dir, "interp", &bus.address, &["--real", "dbus"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    // The service answers after 300 ms, the limit is 100 ms: the call is `NoReply`, the late answer is not shown.
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "org.freedesktop.DBus.Error.NoReply: the call did not answer within its limit\nend\n"
    );
}

#[test]
fn twenty_calls_are_open_at_once() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log.clone());
    let program = format!(
        r#"{SHOW}
pub fn main()
  for i in range(0, 20) do
    dbus.call({TARGET}, "Slow", [], fn(r) show_result(r) end)
  end
end
"#
    );
    let dir = scratch("twenty", &program);
    let start = Instant::now();
    let output = run_on(&dir, "jit", &bus.address, &["--real", "dbus"]);
    let elapsed = start.elapsed();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "str slow\n".repeat(20), "each call is answered once");
    assert_eq!(calls_of(&log, "Slow").len(), 20, "the service got the twenty calls");
    // Twenty answers of 300 ms in turn would take 6 s: the calls are open together.
    assert!(elapsed < Duration::from_secs(4), "the run took {elapsed:?}: the calls wait for each other");
}

#[test]
fn calls_reach_the_service_in_the_order_they_were_made() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log.clone());
    // The service never answers these methods; its log has them in the order they arrived.
    // The arguments are together larger than the buffer of the socket, so calls also wait to be written.
    let text = "x".repeat(20_000);
    let program = format!(
        r#"import "kachel/dbus"

pub fn main()
  let text = "{text}"
  for i in range(0, 100) do
    dbus.call_within({TARGET}, "M{{i}}", [dbus.Str(text)], 2s, fn(r) end)
  end
end
"#
    );
    let dir = scratch("order", &program);
    let output = run_on(&dir, "interp", &bus.address, &["--real", "dbus"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = fs::read_to_string(&log).expect("the service has a log");
    let arrived: Vec<&str> = text.lines().filter_map(|line| line.split(' ').next()).collect();
    let made: Vec<String> = (0..100).map(|i| format!("M{i}")).collect();
    assert_eq!(arrived, made);
}

#[test]
fn a_service_error_is_named_and_carries_its_first_string() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log);
    let program = format!(
        r#"{SHOW}
pub fn main()
  dbus.call({TARGET}, "Fail", [], fn(r) show_result(r) end)
  dbus.call({{bus = dbus.Session, service = "org.example.Missing", path = "/x", interface = "org.example.Iface"}},
    "Echo", [], fn(r) show_result(r) end)
end
"#
    );
    let dir = scratch("errors", &program);
    let output = run_on(&dir, "interp", &bus.address, &["--real", "dbus"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(text.contains("org.example.E: boom\n"), "the service's own error: {text}");
    assert!(
        text.contains("org.freedesktop.DBus.Error.ServiceUnknown: "),
        "a name that no service owns is ServiceUnknown: {text}"
    );
}

#[test]
fn a_bus_that_ends_answers_the_open_call_and_the_next_one_disconnected() {
    let mut bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log.clone());
    let program = format!(
        r#"{SHOW}
pub fn main()
  dbus.call({TARGET}, "Hang", [], fn(r)
    show_result(r)
    dbus.call({TARGET}, "Echo", [], fn(r2) show_result(r2) end)
  end)
end
"#
    );
    let dir = scratch("ends", &program);
    let child = common::kachel()
        .args(["run", "--real", "dbus", "main.kl"])
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("kachel runs");
    wait_until(|| !calls_of(&log, "Hang").is_empty(), "the service gets the hanging call");
    bus.stop();
    let output = child.wait_with_output().expect("kachel ends");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "two answers: {text}");
    assert!(lines[0].starts_with("org.freedesktop.DBus.Error.Disconnected: "), "the open call: {text}");
    assert!(lines[1].starts_with("org.freedesktop.DBus.Error.Disconnected: "), "the next call: {text}");
}

#[test]
fn a_bus_that_is_not_there_answers_disconnected_with_the_address() {
    let program = format!(
        r#"{SHOW}
pub fn main()
  dbus.call({TARGET}, "Echo", [], fn(r) show_result(r) end)
end
"#
    );
    let dir = scratch("absent", &program);
    let output = run_on(&dir, "interp", NO_BUS, &["--real", "dbus"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        text.starts_with("org.freedesktop.DBus.Error.Disconnected: cannot connect to the session bus at `"),
        "{text}"
    );
}

#[test]
fn a_headless_run_never_connects_although_the_address_is_set() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log.clone());
    let program = format!(
        r#"{SHOW}
pub fn main()
  dbus.call({TARGET}, "Echo", [dbus.Str("x")], fn(r) show_result(r) end)
end
"#
    );
    let dir = scratch("headless", &program);
    let output = run_on(&dir, "interp", &bus.address, &["--headless"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        text.starts_with("org.freedesktop.DBus.Error.Disconnected: no D-Bus connection: run with `--real dbus`"),
        "{text}"
    );
    assert!(calls_of(&log, "Echo").is_empty(), "the service never got a call");
}

#[test]
fn a_run_that_never_calls_opens_no_connection() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log);
    let program = r#"import "std/time"

pub fn main()
  time.after(1000ms, fn() print("done") end)
end
"#;
    let dir = scratch("silent", program);
    // The number of connections is counted by the bus itself: a client of the test counts the unique names it lists.
    let client = bus_client(&bus.address);
    let before = unique_names(&client);
    let child = common::kachel()
        .args(["run", "--real", "dbus", "main.kl"])
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("kachel runs");
    thread::sleep(Duration::from_millis(300));
    let during = unique_names(&client);
    // The threads of the calls are named `kachel-dbus-call` (the kernel keeps 15 bytes of the name): there is none.
    let calling = fs::read_dir(format!("/proc/{}/task", child.id()))
        .map(|tasks| {
            tasks
                .filter_map(Result::ok)
                .filter(|task| {
                    fs::read_to_string(task.path().join("comm")).unwrap_or_default().starts_with("kachel-dbus")
                })
                .count()
        })
        .unwrap_or(0);
    assert_eq!(calling, 0, "a run that never calls starts no thread for a call");
    let output = child.wait_with_output().expect("kachel ends");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");
    assert_eq!(during, before, "a run that never calls makes no connection to the bus");
}

/// A connection of the test to `address`, which lists the names of the bus.
fn bus_client(address: &str) -> Connection {
    zbus::block_on(async { zbus::connection::Builder::address(address).build().await.expect("the test connects") })
}

/// The number of unique names on the bus, which is the number of its connections.
fn unique_names(client: &Connection) -> usize {
    zbus::block_on(async {
        let message = client
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "ListNames",
                &(),
            )
            .await
            .expect("the names are listed");
        let names: Vec<String> = message.body().deserialize().expect("the names are read");
        names.iter().filter(|name| name.starts_with(':')).count()
    })
}

/// Starts `kachel run` with `args` on the program of `dir` with the stdout piped, and sends its lines to the returned
/// channel as they come.
fn run_streaming(dir: &Path, bus: &str, args: &[&str]) -> (Child, mpsc::Receiver<String>) {
    let errors = fs::File::create(dir.join("stderr.txt")).expect("the stderr file is made");
    let mut child = common::kachel()
        .args(["run", "--real", "dbus"])
        .args(args)
        .arg("main.kl")
        .env("DBUS_SESSION_BUS_ADDRESS", bus)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(errors)
        .spawn()
        .expect("kachel runs");
    let stdout = child.stdout.take().expect("the stdout is piped");
    let (lines_tx, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines_tx.send(line).is_err() {
                return;
            }
        }
    });
    (child, lines)
}

/// The line that starts with `prefix`, from `lines`, for at most 2 s on the real clock.
fn line_starting(lines: &mpsc::Receiver<String>, prefix: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(line) = lines.recv_timeout(left) else {
            panic!("no line `{prefix}` within 2 s; the lines were {seen:?}");
        };
        if line.starts_with(prefix) {
            return line;
        }
        seen.push(line);
    }
}

#[test]
fn a_descriptor_that_comes_in_is_closed_when_its_answer_is_read() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log);
    let program = format!(
        r#"{SHOW}
import "std/time"

pub fn main()
  dbus.call({TARGET}, "Fixed", [], fn(r) show_result(r) end)
  time.after(1000ms, fn() print("end") end)
end
"#
    );
    let dir = scratch("descriptor", &program);
    let (mut child, lines) = run_streaming(&dir, &bus.address, &[]);
    let fd = line_starting(&lines, "fd ");
    let number = fd.trim_start_matches("fd ");
    // The program is still running: the number of the descriptor is not a descriptor of the process any more, or it is
    // a descriptor of something else. The file the service sent is not open in the process.
    let link = fs::read_link(format!("/proc/{}/fd/{number}", child.id())).ok();
    let open_file = link.map(|path| path.display().to_string()).unwrap_or_default();
    assert!(!open_file.contains("kd-fd-"), "the descriptor {number} is still open: {open_file}");
    assert_eq!(line_starting(&lines, "end"), "end");
    let status = child.wait().expect("kachel ends");
    assert!(status.success());
}

#[test]
fn an_edit_reloads_the_program_and_keeps_the_connection() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log.clone());
    // The reload runs from a surface on: the bar of the program is what the shell watches (ADR 0034).
    let bar = r#"import "kachel/shell"

component Bar()
  Text { text = "bar" }
end
"#;
    let first = format!(
        r#"{bar}
{SHOW}
pub fn main()
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 40px}}, Bar {{}})
  dbus.call({TARGET}, "Hang", [], fn(r) print("old answered") end)
end
"#
    );
    let dir = scratch("reload", &first);
    let (mut child, lines) = run_streaming(&dir, &bus.address, &["--headless"]);
    wait_until(|| !calls_of(&log, "Hang").is_empty(), "the service gets the hanging call");
    let second = format!(
        r#"{bar}
{SHOW}
pub fn main()
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 40px}}, Bar {{}})
  dbus.call({TARGET}, "Echo", [dbus.Str("x")], fn(r) show_result(r) end)
end
"#
    );
    // The watch of the project starts with the first frame of the bar: the edit comes after it.
    thread::sleep(Duration::from_millis(500));
    fs::write(dir.join("main.kl"), second).expect("the edit is written");
    // The new program answers its call: the bus of the first call and of the second one is the same connection.
    assert_eq!(line_starting(&lines, "str x"), "str x");
    let _ = child.kill();
    let _ = child.wait();
    let hang = calls_of(&log, "Hang");
    let echo = calls_of(&log, "Echo");
    assert_eq!(echo.len(), 1, "the new program made its call: {echo:?}");
    let sender_of = |line: &String| line.split(' ').nth(1).unwrap_or_default().to_string();
    assert_eq!(sender_of(&hang[0]), sender_of(&echo[0]), "the connection is kept over the reload");
    // The call of the old program is never answered by the bus: its callback is not called.
    assert!(!lines.try_iter().any(|line| line == "old answered"), "the old callback runs after the reload");
}

#[test]
fn a_run_without_flags_connects_at_its_first_call() {
    let bus = PrivateBus::start();
    let log = bus.dir.join("calls.log");
    start_service(&bus, log.clone());
    let program = format!(
        r#"{SHOW}
pub fn main()
  dbus.call({TARGET}, "Echo", [dbus.Str("x")], fn(r) show_result(r) end)
end
"#
    );
    let dir = scratch("default", &program);
    // No `--real`: a run that is not headless, has no snapshot and has no fake connects to the bus by itself.
    let output = common::kachel()
        .args(["run", "main.kl"])
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .current_dir(&dir)
        .output()
        .expect("kachel runs");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "str x\n");
    assert_eq!(calls_of(&log, "Echo").len(), 1, "the service got the call");
}
