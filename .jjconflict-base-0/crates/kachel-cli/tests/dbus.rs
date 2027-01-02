//! The real D-Bus at the CLI seam (ADR 0102, point 7, #262 part C). Each test starts a private `dbus-daemon` of its
//! own, in a directory of its own, and a service of the test on it (`org.example.A`, with `Echo`, `Fixed`, `Fail`,
//! `Slow` and `Hang`). The programs are `kachel` runs that call the service on the private bus; the bus of the machine
//! is never reached: every test sets both bus addresses, and a test without a bus sets them to a path that does not
//! exist.

mod common;

use std::fs;
use std::future::poll_fn;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use common::bus::{
    line_starting, run_streaming, run_streaming_mode, run_streaming_on, wait_until, PrivateBus, Running,
};
use common::{WithBackend, NO_BUS};
use zbus::export::futures_core::Stream;
use zbus::wire::{Array, Dict, Signature, Structure, Variant};
use zbus::{Connection, MessageStream};

/// The name of the service of the test, and its object, interface and the names of its methods.
const SERVICE: &str = "org.example.A";
const TARGET: &str =
    r#"{bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"}"#;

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
            // The description of the object of the test; another object has none (an error, not a silence).
            "Introspect" => {
                if header.path().map(|p| p.as_str()) == Some(PATH) {
                    connection.reply(&header, &INTROSPECTION).await.expect("the answer is sent");
                } else {
                    connection
                        .reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &"no description here")
                        .await
                        .expect("the error is sent");
                }
            }
            // A method that never answers: the call ends at its limit, or with the bus.
            _ => {}
        }
    }
}

/// The description that the service answers to `Introspect` on its object (`kachel dbus --service`, #264).
const INTROSPECTION: &str = r#"<node>
  <interface name="org.example.Iface">
    <method name="Echo">
      <arg name="text" type="s" direction="in"/>
      <arg type="s" direction="out"/>
    </method>
  </interface>
</node>"#;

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

/// A directory of a test, with its program and the log of the service. It has the number of the process in its name:
/// two copies of this binary may run the same test at once (the final run of #265 does), and they must not share a
/// program.
fn scratch(name: &str, program: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dbus_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    dir
}

/// Runs `kachel` with `args` in `dir` on `address` for the session bus, and returns its output.
fn run_on(dir: &Path, backend: &str, bus: &str, args: &[&str]) -> std::process::Output {
    common::kachel()
        .args(["run"])
        .with_backend(backend)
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
    for backend in common::PROGRAM_BACKENDS {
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
    for backend in common::PROGRAM_BACKENDS {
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
    let _ = line_starting(&lines, "fd ");
    // The program is still running. The bus thread closes the descriptor when its message is dropped, and that can be
    // after the callback has printed the number: the message is also in the unfiltered stream of the connection (zbus's
    // reader broadcasts every reply to it, `socket_reader.rs`), which the thread drops when it next polls the stream.
    // So the file is waited for, bounded; a descriptor that stays open is failed with the descriptors of the process.
    // The number the program is given means nothing in the process (ADR 0116), so the descriptors are looked for by
    // their file, in all of `/proc/PID/fd`.
    let deadline = Instant::now() + Duration::from_secs(5);
    let open_files = || descriptors_to(child.id(), "kd-fd-");
    while !open_files().is_empty() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let open_now = open_files();
    assert!(open_now.is_empty(), "the descriptor is still open after 5 s: {open_now:?}");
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

/// The object and the interfaces of the services that change a property (`start_props`).
const PATH: &str = "/org/example/A";
const OTHER_PATH: &str = "/org/example/B";
const IFACE: &str = "org.example.Iface";
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";
/// The second service of the signal tests: it owns `org.example.B`.
const SERVICE_B: &str = "org.example.B";

/// A service of the test that owns `name` and has the property `Title` on `PATH`, which starts as `title`. Its methods
/// take one string: `Set` changes the title and announces it, `Invalidate` changes it and announces only its name,
/// `Ping` emits the signal `Ping` on `PATH` and `PingOther` on `OTHER_PATH`, and `Quit` answers and ends the service
/// (its connection closes, so its name is free). It is ready when this returns; join the handle to wait for its end.
fn start_props(bus: &PrivateBus, name: &'static str, title: &'static str) -> thread::JoinHandle<()> {
    let address = bus.address.clone();
    let (ready, started) = mpsc::channel();
    let handle = thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("the service connects");
            // The stream is made before the name is asked for: a call that comes after the name is owned is kept for it.
            let stream = MessageStream::from(&connection);
            let owned: (String, u32) = (name.to_string(), 0);
            let reply = connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &owned,
                )
                .await
                .expect("the service asks for its name");
            // 1 is the primary owner: a name that another connection still owns is no name of this service.
            let owner: u32 = reply.body().deserialize().expect("the reply is read");
            assert_eq!(owner, 1, "the service owns its name");
            ready.send(()).expect("the test waits for the service");
            props_loop(connection, stream, title.to_string()).await;
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("the service is ready within 2 s");
    handle
}

/// Answers the methods of a props service until `Quit`, or until its bus ends.
async fn props_loop(connection: Connection, mut stream: MessageStream, mut title: String) {
    while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
        let Ok(message) = message else { return };
        if message.message_type() != zbus::message::Type::MethodCall {
            continue;
        }
        let header = message.header();
        let member = header.member().map(|m| m.to_string()).unwrap_or_default();
        match member.as_str() {
            "Get" => {
                let (_, property): (String, String) = message.body().deserialize().expect("the arguments are read");
                if property == "Title" {
                    let mut answer = Structure::builder();
                    // `Get` answers a variant (`v`), not the bare value.
                    answer.push_value(Variant::Variant(Box::new(Variant::Str(title.as_str().into()))));
                    let answer = answer.build().expect("the answer is built");
                    connection.reply(&header, &answer).await.expect("the answer is sent");
                } else {
                    let error = "org.freedesktop.DBus.Error.UnknownProperty";
                    connection.reply_error(&header, error, &"no such property").await.expect("the error is sent");
                }
            }
            "Set" | "Invalidate" => {
                let text: String = message.body().deserialize().expect("the argument is read");
                title = text.clone();
                let value = if member == "Set" { Some(text.as_str()) } else { None };
                announce(&connection, value).await;
                connection.reply(&header, &()).await.expect("the answer is sent");
            }
            "Ping" | "PingOther" => {
                let text: String = message.body().deserialize().expect("the argument is read");
                let path = if member == "Ping" { PATH } else { OTHER_PATH };
                let mut body = Structure::builder();
                body.push_value(Variant::Str(text.as_str().into()));
                let body = body.build().expect("the signal is built");
                connection.emit_signal(None::<&str>, path, IFACE, "Ping", &body).await.expect("the signal is sent");
                connection.reply(&header, &()).await.expect("the answer is sent");
            }
            "Quit" => {
                connection.reply(&header, &()).await.expect("the answer is sent");
                return;
            }
            _ => {}
        }
    }
}

/// Sends `PropertiesChanged` for `Title` of `PATH`: with its value, or with the name only (invalidated).
async fn announce(connection: &Connection, value: Option<&str>) {
    let mut changed = Dict::new(&Signature::Str, &Signature::Variant);
    let mut invalidated = Array::new(&Signature::Str);
    match value {
        Some(text) => changed.add("Title", Variant::Str(text.into())).expect("an entry"),
        None => invalidated.append(Variant::Str("Title".into())).expect("a name"),
    }
    let mut body = Structure::builder();
    body.push_value(Variant::Str(IFACE.into()));
    body.push_value(Variant::Dict(changed));
    body.push_value(Variant::Array(invalidated));
    let body = body.build().expect("the change is built");
    connection
        .emit_signal(None::<&str>, PATH, PROPERTIES_IFACE, "PropertiesChanged", &body)
        .await
        .expect("the change is sent");
}

/// Calls `member` with `text` on `service` of the bus of `client` (the test is the caller), and waits for the answer.
fn call_service(client: &Connection, service: &str, path: &str, member: &str, text: &str) {
    zbus::block_on(async {
        client.call_method(Some(service), path, Some(IFACE), member, &text).await.expect("the service answers");
    });
}

/// Ends the props service `service`, and waits until its thread has ended.
fn quit(client: &Connection, service: &str, handle: thread::JoinHandle<()>) {
    call_service(client, service, PATH, "Quit", "");
    handle.join().expect("the service ends");
    // The daemon takes the name away when the connection is closed, which may come a moment after the thread's end.
    wait_until(|| !has_name(client, service), "the name is free");
}

/// Whether `name` is on the bus of `client`.
fn has_name(client: &Connection, name: &str) -> bool {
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
        names.iter().any(|n| n == name)
    })
}

/// The lines of `lines` up to and including the first one that starts with `prefix`, for at most 2 s on the real clock.
/// A test compares them as a whole, so a line that comes too many is seen.
fn lines_until(lines: &mpsc::Receiver<String>, prefix: &str) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut got = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(line) = lines.recv_timeout(left) else {
            panic!("no line `{prefix}` within 2 s; the lines were {got:?}");
        };
        let done = line.starts_with(prefix);
        got.push(line);
        if done {
            return got;
        }
    }
}

/// The helpers of the programs that read a property: `text_of` shows a value as text, or `none`.
const TEXT: &str = r#"import "kachel/dbus"
import "kachel/shell"

fn text_of(value: Option[dbus.Value]): string
  match value
    Some(v) => show_text(dbus.as_string(v))
    None => "none"
  end
end

fn show_text(text: Option[string]): string
  match text
    Some(s) => s
    None => "not text"
  end
end
"#;

/// A program that prints each change of the title of `PATH` on the session bus.
fn title_program() -> String {
    format!(
        r#"{TEXT}
pub fn main()
  shell.on_change(fn() text_of(dbus.property({TARGET}, "Title")) end, fn(t) print("title {{t}}") end)
end
"#
    )
}

/// A program that prints each change of the number of names on the session bus.
fn names_program() -> String {
    format!(
        r#"{TEXT}
pub fn main()
  shell.on_change(fn() len(dbus.names(dbus.Session)) end, fn(n) print("names {{n}}") end)
end
"#
    )
}

#[test]
fn a_property_follows_its_changes_on_the_real_bus() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let client = bus_client(&bus.address);
        let service = start_props(&bus, SERVICE, "one");
        let dir = scratch(&format!("property_{backend}"), &title_program());
        let (mut child, lines) = run_streaming_mode(&dir, &bus.address, NO_BUS, backend, &[]);
        assert_eq!(lines_until(&lines, "title one"), vec!["title one"], "{backend}: the first read");
        call_service(&client, SERVICE, PATH, "Set", "x");
        assert_eq!(lines_until(&lines, "title x"), vec!["title x"], "{backend}: a change with its value");
        call_service(&client, SERVICE, PATH, "Set", "x");
        call_service(&client, SERVICE, PATH, "Invalidate", "z");
        assert_eq!(
            lines_until(&lines, "title z"),
            vec!["title z"],
            "{backend}: an equal value is no change, and an invalidated name is read again"
        );
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        quit(&client, SERVICE, service);
    }
}

#[test]
fn a_service_that_goes_leaves_no_value_and_its_return_is_read_again() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let client = bus_client(&bus.address);
        let first = start_props(&bus, SERVICE, "one");
        let dir = scratch(&format!("goes_{backend}"), &title_program());
        let (mut child, lines) = run_streaming_mode(&dir, &bus.address, NO_BUS, backend, &[]);
        assert_eq!(lines_until(&lines, "title one"), vec!["title one"], "{backend}: the first read");
        quit(&client, SERVICE, first);
        assert_eq!(lines_until(&lines, "title none"), vec!["title none"], "{backend}: the service went");
        let second = start_props(&bus, SERVICE, "two");
        assert_eq!(lines_until(&lines, "title two"), vec!["title two"], "{backend}: the service came back");
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        quit(&client, SERVICE, second);
    }
}

#[test]
fn names_follow_the_bus_and_a_service_that_comes_and_goes_changes_them() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let client = bus_client(&bus.address);
        let dir = scratch(&format!("names_{backend}"), &names_program());
        let (mut child, lines) = run_streaming_mode(&dir, &bus.address, NO_BUS, backend, &[]);
        // The bus itself is a well-known name: one name at the start.
        assert_eq!(lines_until(&lines, "names 1"), vec!["names 1"], "{backend}: the bus lists its own name");
        let service = start_props(&bus, SERVICE, "one");
        assert_eq!(lines_until(&lines, "names 2"), vec!["names 2"], "{backend}: the service is a name");
        quit(&client, SERVICE, service);
        assert_eq!(lines_until(&lines, "names 1"), vec!["names 1"], "{backend}: the name is gone");
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
    }
}

#[test]
fn a_signal_reaches_each_handler_that_matches_it_once() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let client = bus_client(&bus.address);
        let service_a = start_props(&bus, SERVICE, "one");
        let service_b = start_props(&bus, SERVICE_B, "two");
        let program = format!(
            r#"{TEXT}
pub fn main()
  dbus.on_signal({{bus = dbus.Session, service = "org.example.A", path = "/org/example/A",
    interface = "org.example.Iface", name = "Ping"}}, fn(s) print("a {{s.path}} {{s.name}} {{len(s.args)}}") end)
  dbus.on_signal({{bus = dbus.Session, service = "org.example.B", path = "", interface = "", name = ""}},
    fn(s) print("b {{s.name}}") end)
  dbus.on_signal({{bus = dbus.Session, service = "", path = "", interface = "", name = "Ping"}},
    fn(s) print("any {{s.path}}") end)
end
"#
        );
        let dir = scratch(&format!("signals_{backend}"), &program);
        let (mut child, lines) = run_streaming_mode(&dir, &bus.address, NO_BUS, backend, &[]);
        // Let the program start its matches before the first signal: its first handler's line is the signal's first.
        thread::sleep(Duration::from_millis(300));
        call_service(&client, SERVICE, PATH, "Ping", "x");
        assert_eq!(
            lines_until(&lines, "any /org/example/A"),
            vec!["a /org/example/A Ping 1", "any /org/example/A"],
            "{backend}: the sender and the path are matched, each handler once"
        );
        call_service(&client, SERVICE_B, PATH, "Ping", "y");
        assert_eq!(
            lines_until(&lines, "any /org/example/A"),
            vec!["b Ping", "any /org/example/A"],
            "{backend}: a signal of B reaches only the handlers that match B"
        );
        call_service(&client, SERVICE, PATH, "PingOther", "z");
        assert_eq!(
            lines_until(&lines, "any /org/example/B"),
            vec!["any /org/example/B"],
            "{backend}: another path is matched by no handler of a path"
        );
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        quit(&client, SERVICE, service_a);
        quit(&client, SERVICE_B, service_b);
    }
}

#[test]
fn a_bus_that_ends_leaves_the_values_absent_and_the_program_waits_for_its_sources() {
    for backend in common::BACKENDS {
        let mut bus = PrivateBus::start();
        let service = start_props(&bus, SERVICE, "one");
        let dir = scratch(&format!("bus_ends_{backend}"), &title_program());
        let (mut child, lines) = run_streaming_mode(&dir, &bus.address, NO_BUS, backend, &[]);
        assert_eq!(lines_until(&lines, "title one"), vec!["title one"], "{backend}: the first read");
        bus.stop();
        assert_eq!(lines_until(&lines, "title none"), vec!["title none"], "{backend}: the bus is gone");
        thread::sleep(Duration::from_millis(200));
        assert!(child.try_wait().expect("the child is asked").is_none(), "{backend}: the open source keeps the run");
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        let _ = service.join();
    }
}

#[test]
fn a_bus_that_cannot_be_reached_warns_once_with_its_address_and_the_values_are_none() {
    for backend in common::BACKENDS {
        let missing = "unix:path=/nonexistent-kachel-bus/bus";
        let program = format!(
            r#"{TEXT}
pub fn main()
  shell.on_change(fn() text_of(dbus.property({TARGET}, "Title")) end, fn(t) print("title {{t}}") end)
  shell.on_change(fn() len(dbus.names(dbus.Session)) end, fn(n) print("names {{n}}") end)
end
"#
        );
        let dir = scratch(&format!("unreachable_{backend}"), &program);
        let (mut child, lines) = run_streaming_mode(&dir, missing, NO_BUS, backend, &[]);
        let errors = dir.join("stderr.txt");
        wait_until(
            || fs::read_to_string(&errors).unwrap_or_default().contains("warning[W0021]"),
            "the warning is written",
        );
        thread::sleep(Duration::from_millis(200));
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        let text = fs::read_to_string(&errors).unwrap_or_default();
        assert_eq!(text.matches("warning[W0021]").count(), 1, "{backend}: once per bus: {text}");
        assert!(
            text.contains("cannot connect to the session bus at `unix:path=/nonexistent-kachel-bus/bus`"),
            "{backend}: the warning gives the address: {text}"
        );
        assert!(lines.try_iter().next().is_none(), "{backend}: no value is printed");
    }
}

#[test]
fn a_service_that_is_not_on_the_bus_is_not_started_by_a_read() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let marker = bus.dir.join("started");
        let activatable =
            format!("[D-BUS Service]\nName=org.example.Lazy\nExec=/bin/sh -c \"touch {}\"\n", marker.display());
        fs::write(bus.dir.join("services").join("org.example.Lazy.service"), activatable).expect("the file is written");
        let program = format!(
            r#"{TEXT}
pub fn main()
  shell.on_change(fn() text_of(dbus.property({{bus = dbus.Session, service = "org.example.Lazy",
    path = "/org/example/A", interface = "org.example.Iface"}}, "Title")) end, fn(t) print("lazy {{t}}") end)
  shell.on_change(fn() len(dbus.names(dbus.Session)) end, fn(n) print("names {{n}}") end)
end
"#
        );
        let dir = scratch(&format!("lazy_{backend}"), &program);
        let (mut child, lines) = run_streaming_mode(&dir, &bus.address, NO_BUS, backend, &[]);
        assert_eq!(lines_until(&lines, "names 1"), vec!["names 1"], "{backend}: the names are read");
        thread::sleep(Duration::from_millis(300));
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        assert!(!marker.exists(), "{backend}: the read did not start the service");
        assert!(lines.try_iter().next().is_none(), "{backend}: a service that is not there has no value");
    }
}

/// The number of match rules on `client`'s bus that name `needle`, over all connections of the bus (the daemon's
/// `Debug.Stats.GetAllMatchRules`, which answers `a{sas}`: the rules of each unique name).
fn match_rules_naming(client: &Connection, needle: &str) -> usize {
    zbus::block_on(async {
        let all = client
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus.Debug.Stats"),
                "GetAllMatchRules",
                &(),
            )
            .await
            .expect("the match rules are listed");
        let rules: std::collections::HashMap<String, Vec<String>> =
            all.body().deserialize().expect("the rules are read");
        rules.values().flatten().filter(|rule| rule.contains(needle)).count()
    })
}

/// A shell with a component that reads the property `Title` of `org.example.A`, shown until 500 ms, then gone. The
/// component is destroyed with its branch, and its source ends its match (SPEC 9.1).
const RELEASED_SHELL: &str = r#"import "kachel/dbus"
import "kachel/shell"
import "std/time"

state shown = true

fn title(): string
  match dbus.property({bus = dbus.Session, service = "org.example.A", path = "/a", interface = "org.example.Iface"}, "Title")
    Some(v) => match dbus.as_string(v)
      Some(s) => s
      None => "not text"
    end
    None => "none"
  end
end

component Reader({})
  Text { id = "title", text = title() }
end

pub fn main()
  time.after(500ms, fn() shown = false end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px},
    Column { if shown then Reader {} else Text { id = "gone", text = "gone" } end })
end
"#;

#[test]
fn a_released_source_ends_its_match_on_the_real_bus() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let client = bus_client(&bus.address);
        let dir = scratch(&format!("released_{backend}"), RELEASED_SHELL);
        let mut child = common::kachel()
            .args(["run", "--headless", "--real", "dbus"])
            .with_backend(backend)
            .arg("main.kl")
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("kachel runs");
        wait_until(|| match_rules_naming(&client, "org.example.A") == 2, "the reader has its two matches");
        wait_until(|| match_rules_naming(&client, "org.example.A") == 0, "the released source ends its matches");
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
    }
}

/// A headless shell that prints each change of the title of `org.example.A`. `edition` is a comment: an edit that changes
/// it reloads the program (ADR 0034) and starts its sources again.
fn reload_program(edition: u32) -> String {
    format!(
        r#"-- edition {edition}
import "kachel/dbus"
import "kachel/shell"

fn title(): string
  match dbus.property({TARGET}, "Title")
    Some(v) => match dbus.as_string(v)
      Some(s) => s
      None => "not text"
    end
    None => "none"
  end
end

component Reader({{}})
  Text {{ id = "title", text = title() }}
end

pub fn main()
  shell.on_change(fn() title() end, fn(t) print("title {{t}}") end)
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 30px}}, Reader {{}})
end
"#
    )
}

#[test]
fn a_reload_makes_the_matches_again_and_ends_the_old_ones_on_the_real_bus() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let client = bus_client(&bus.address);
        let service = start_props(&bus, SERVICE, "one");
        let dir = scratch(&format!("reload_{backend}"), &reload_program(1));
        let (mut child, lines) = run_streaming_mode(&dir, &bus.address, NO_BUS, backend, &["--headless"]);
        assert_eq!(lines_until(&lines, "title one"), vec!["title one"], "{backend}: the first read");
        assert_eq!(match_rules_naming(&client, "org.example.A"), 2, "{backend}: the reader has its two matches");
        // The watch of the project starts with the first frame of the bar: the edit comes after it.
        thread::sleep(Duration::from_millis(500));
        fs::write(dir.join("main.kl"), reload_program(2)).expect("the edit is written");
        assert_eq!(lines_until(&lines, "title one"), vec!["title one"], "{backend}: the reloaded program reads again");
        thread::sleep(Duration::from_millis(200));
        assert_eq!(
            match_rules_naming(&client, "org.example.A"),
            2,
            "{backend}: the old matches are ended, the new ones are made, and no more"
        );
        call_service(&client, SERVICE, PATH, "Set", "x");
        assert_eq!(lines_until(&lines, "title x"), vec!["title x"], "{backend}: a change is seen after the reload");
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        quit(&client, SERVICE, service);
    }
}

#[test]
fn a_read_that_fails_is_none_and_the_run_goes_on_on_the_real_bus() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let client = bus_client(&bus.address);
        let service = start_props(&bus, SERVICE, "one");
        // `Missing` is no property of the service: its read fails, and its value is none. The line shows both sources.
        let program = format!(
            r#"{TEXT}
fn title_text(): string
  text_of(dbus.property({TARGET}, "Title"))
end

fn missing_text(): string
  text_of(dbus.property({TARGET}, "Missing"))
end

pub fn main()
  shell.on_change(fn() "{{title_text()}} / {{missing_text()}}" end, fn(s) print("pair {{s}}") end)
end
"#
        );
        let dir = scratch(&format!("failed_read_{backend}"), &program);
        let (mut child, lines) = run_streaming_mode(&dir, &bus.address, NO_BUS, backend, &[]);
        assert_eq!(lines_until(&lines, "pair one / none"), vec!["pair one / none"], "{backend}: a failed read is none");
        call_service(&client, SERVICE, PATH, "Set", "x");
        assert_eq!(lines_until(&lines, "pair x / none"), vec!["pair x / none"], "{backend}: the run goes on");
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        let errors = fs::read_to_string(dir.join("stderr.txt")).unwrap_or_default();
        assert!(!errors.contains("panicked"), "{backend}: no panic: {errors}");
        quit(&client, SERVICE, service);
    }
}

/// `kachel dbus --service` asks the service on the bus for its description and makes the package from it (#264).
#[test]
fn kachel_dbus_makes_a_package_from_the_description_of_a_service() {
    let bus = PrivateBus::start();
    start_service(&bus, scratch_log("introspect_ok"));
    let output = common::kachel()
        .args(["dbus", "--service", SERVICE, "--path", PATH])
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .output()
        .expect("kachel runs");
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(
        text.contains("pub fn echo(object: Object, text: string, callback: fn(Result[string, dbus.Error]) -> ()): ()"),
        "{text}"
    );
    assert!(text.contains("\"org.example.Iface\""), "{text}");
}

/// A service that is not on the bus, an object with no description, and no bus at all are E0045, each with the D-Bus
/// error of its answer (#264).
#[test]
fn kachel_dbus_gives_e0045_when_there_is_no_description() {
    let bus = PrivateBus::start();
    start_service(&bus, scratch_log("introspect_none"));
    let absent = common::kachel()
        .args(["dbus", "--service", "org.example.Absent", "--path", PATH])
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .output()
        .expect("kachel runs");
    assert_eq!(absent.status.code(), Some(1));
    let text = String::from_utf8_lossy(&absent.stdout).to_string();
    assert!(text.contains("E0045") && text.contains("org.freedesktop.DBus.Error.ServiceUnknown"), "{text}");

    let plain = common::kachel()
        .args(["dbus", "--service", SERVICE, "--path", "/org/example/Plain"])
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .output()
        .expect("kachel runs");
    let text = String::from_utf8_lossy(&plain.stdout).to_string();
    assert!(text.contains("E0045") && text.contains("UnknownMethod") && text.contains("no description here"), "{text}");

    let none = common::kachel().args(["dbus", "--service", SERVICE, "--path", PATH]).output().expect("kachel runs");
    assert_eq!(none.status.code(), Some(1));
    let text = String::from_utf8_lossy(&none.stdout).to_string();
    assert!(text.contains("E0045") && text.contains("org.freedesktop.DBus.Error.Disconnected"), "{text}");
}

/// The log of a test's service: a file of its own in the test's target directory.
fn scratch_log(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dbus_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    dir.join("calls.log")
}

// Serving on the real bus (ADR 0102, #265, part B): a program owns a name and serves an object on the private bus. The
// clients are the test's own connection, and other `kachel` programs.

/// The name, path and interface of the object that the programs of the serving tests serve.
const SERVED: &str = "org.example.Notes";
const SERVED_PATH: &str = "/org/example/Notes";
const SERVED_IFACE: &str = "org.example.Notes";

/// The eighteen values of the every-type test, as a caller sends them: their D-Bus signatures, in order.
const EIGHTEEN: [&str; 18] =
    ["b", "y", "n", "q", "i", "u", "x", "t", "d", "s", "o", "g", "ai", "as", "a{sv}", "a{sv}", "(i(s))", "v"];

/// The served object of the serving tests: `Mix` (an int and a text, and their answer), `Fail` (a named error), `Boom`
/// (a handler that panics), `Echo` (the eighteen values, there and back), `Relay` (a call of its own name), `Fire` (a
/// signal and a changed property), and the property `Version` with the signal `Changed`. The program owns `SERVED`.
const NOTES: &str = r#"import "kachel/dbus"

fn mix(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  match dbus.as_int(call.args[0])
    Some(x) => match dbus.as_string(call.args[1])
      Some(y) => Ok([dbus.Int32(x + 1), dbus.Str("{y}!")])
      None => Err({name = "org.example.Notes.Error.Text", message = "no text"})
    end
    None => Err({name = "org.example.Notes.Error.Number", message = "no number"})
  end
end

fn fail(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  Err({name = "org.example.Notes.Error.Busy", message = "try later"})
end

fn boom(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  panic("the handler of Boom")
end

fn echo(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  Ok(call.args)
end

fn show(r: Result[[dbus.Value], dbus.Error])
  match r
    Ok(values) => print("inner ok {len(values)}")
    Err(e) => print("inner {e.name}")
  end
end

fn relay(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  dbus.call({bus = dbus.Session, service = "org.example.Notes", path = "/org/example/Notes",
    interface = "org.example.Notes"}, "Mix", [dbus.Int32(1), dbus.Str("inner")], fn(r) show(r) end)
  Ok([dbus.Str("relayed")])
end

fn fire(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  dbus.emit("/org/example/Notes", "org.example.Notes", "Changed", [dbus.Int32(5)])
  dbus.set_property("/org/example/Notes", "org.example.Notes", "Version", dbus.Str("2"))
  Ok([])
end

pub fn main()
  dbus.own("org.example.Notes")
  dbus.serve("/org/example/Notes", {name = "org.example.Notes", methods = [
      {name = "Mix", takes = [("x", "i"), ("y", "s")], gives = [("sum", "i"), ("text", "s")], handle = mix},
      {name = "Fail", takes = [], gives = [], handle = fail},
      {name = "Boom", takes = [], gives = [], handle = boom},
      {name = "Echo", takes = ECHO, gives = ECHO, handle = echo},
      {name = "Relay", takes = [], gives = [("answer", "s")], handle = relay},
      {name = "Fire", takes = [], gives = [], handle = fire}],
    properties = [{name = "Version", value = dbus.Str("1")}],
    signals = [{name = "Changed", args = [("value", "i")]}]})
end
"#;

/// The program of the serving tests, with its `Echo` declared for the eighteen values.
fn notes_program() -> String {
    // A `{` in a kachel string starts an interpolation, so the signatures with braces are escaped.
    let pairs: Vec<String> =
        EIGHTEEN.iter().enumerate().map(|(i, sig)| format!("(\"v{i}\", \"{}\")", sig.replace('{', "\\{"))).collect();
    NOTES.replace("ECHO", &format!("[{}]", pairs.join(", ")))
}

/// A program that takes `SERVED` (or, for `edition` 3, another name that keeps it alive) and serves `Hello`, which
/// answers the edition. Its bar keeps the shell alive, so the edits of its file reload it.
fn edition_program(edition: u32) -> String {
    let name = if edition == 3 { "org.example.Other" } else { SERVED };
    format!(
        r#"-- edition {edition}
import "kachel/dbus"
import "kachel/shell"

fn hello(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  Ok([dbus.Int32({edition})])
end

component Bar()
  Text {{ text = "bar" }}
end

pub fn main()
  print("edition {edition}")
  dbus.own("{name}")
  dbus.serve("/org/example/Notes", {{name = "org.example.Notes", methods = [
      {{name = "Hello", takes = [], gives = [("edition", "i")], handle = hello}}],
    properties = [], signals = []}})
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 40px}}, Bar {{}})
end
"#
    )
}

/// The unique name that owns `name` on the bus of `client`, if one does.
fn owner_of(client: &Connection, name: &str) -> Option<String> {
    zbus::block_on(async {
        let reply = client
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetNameOwner",
                &name,
            )
            .await
            .ok()?;
        reply.body().deserialize::<String>().ok()
    })
}

/// Asks the bus for `name` without flags (`RequestName`): 1 is the owner, 2 the queue, 4 the owner already.
fn request_name(client: &Connection, name: &str) -> u32 {
    zbus::block_on(async {
        let reply = client
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "RequestName",
                &(name, 0u32),
            )
            .await
            .expect("the name is requested");
        reply.body().deserialize::<u32>().expect("the answer is a number")
    })
}

/// Gives `name` back to the bus (`ReleaseName`).
fn release_name(client: &Connection, name: &str) {
    zbus::block_on(async {
        client
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "ReleaseName",
                &name,
            )
            .await
            .expect("the name is released");
    });
}

/// The error name of a failed call: the name of its error, or the standard one.
fn error_name(error: zbus::Error) -> String {
    use zbus::DBusError as _;
    match error {
        zbus::Error::MethodError(name, _, _) => name.to_string(),
        zbus::Error::FDO(error) => error.name().to_string(),
        other => format!("{other}"),
    }
}

/// Calls `member` of the served object with `body` from the test's connection.
fn ask<B: serde::Serialize + zbus::DynamicType>(
    client: &Connection,
    path: &str,
    interface: &str,
    member: &str,
    body: &B,
) -> zbus::Result<zbus::Message> {
    zbus::block_on(client.call_method(Some(SERVED), path, Some(interface), member, body))
}

#[test]
fn a_served_method_is_answered_on_the_real_bus_and_its_errors_are_named() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("serve_answers", &notes_program());
    let (_program, _lines) = run_streaming(&dir, &bus.address, &[]);
    wait_until(|| owner_of(&client, SERVED).is_some(), "the program owns its name");
    let answer = ask(&client, SERVED_PATH, SERVED_IFACE, "Mix", &(4i32, "hi")).expect("Mix answers");
    let (sum, text): (i32, String) = answer.body().deserialize().expect("the answer is read");
    assert_eq!((sum, text.as_str()), (5, "hi!"));
    let failed = ask(&client, SERVED_PATH, SERVED_IFACE, "Fail", &()).expect_err("Fail is an error");
    assert_eq!(error_name(failed), "org.example.Notes.Error.Busy");
    let wrong = ask(&client, SERVED_PATH, SERVED_IFACE, "Mix", &"not a number").expect_err("the arguments are wrong");
    assert_eq!(error_name(wrong), "org.freedesktop.DBus.Error.InvalidArgs");
    let unknown = ask(&client, SERVED_PATH, SERVED_IFACE, "Nope", &()).expect_err("there is no such method");
    assert_eq!(error_name(unknown), "org.freedesktop.DBus.Error.UnknownMethod");
    let object = zbus::block_on(client.call_method(Some(SERVED), "/nope", Some(SERVED_IFACE), "Mix", &(1i32, "x")));
    assert_eq!(error_name(object.expect_err("there is no such object")), "org.freedesktop.DBus.Error.UnknownObject");
    let boom = ask(&client, SERVED_PATH, SERVED_IFACE, "Boom", &()).expect_err("the handler panics");
    assert_eq!(error_name(boom), "org.freedesktop.DBus.Error.Failed", "a panic is answered, not silent");
    let again = ask(&client, SERVED_PATH, SERVED_IFACE, "Mix", &(9i32, "after")).expect("the next call is answered");
    let (sum, text): (i32, String) = again.body().deserialize().expect("the answer is read");
    assert_eq!((sum, text.as_str()), (10, "after!"), "the shell goes on after the panic");
}

#[test]
fn every_d_bus_type_goes_to_the_served_method_and_back() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("serve_every_type", &notes_program());
    let (_program, _lines) = run_streaming(&dir, &bus.address, &[]);
    wait_until(|| owner_of(&client, SERVED).is_some(), "the program owns its name");
    let caller = format!(
        r#"{SHOW}
pub fn main()
  dbus.call({{bus = dbus.Session, service = "{SERVED}", path = "{SERVED_PATH}", interface = "{SERVED_IFACE}"}}, "Echo",
    [dbus.Bool(true), dbus.Byte(7), dbus.Int16(-300), dbus.UInt16(65000),
    dbus.Int32(-5), dbus.UInt32(4000000000), dbus.Int64(-9000000000), dbus.UInt64(9000000000), dbus.Double(1.5),
    dbus.Str("héllo"), dbus.Path("/a/b"), dbus.Signature("a\{{sv}}"), dbus.Array("i", [dbus.Int32(1), dbus.Int32(2)]),
    dbus.Array("s", []), dbus.Dict("s", "v", []), dbus.Dict("s", "v", [(dbus.Str("k"), dbus.Variant(dbus.Int32(4)))]),
    dbus.Struct([dbus.Int32(1), dbus.Struct([dbus.Str("n")])]), dbus.Variant(dbus.Variant(dbus.Int32(9)))],
    fn(r) show_result(r) end)
end
"#
    );
    let caller_dir = scratch("serve_every_type_caller", &caller);
    let output = run_on(&caller_dir, "interp", &bus.address, &["--real", "dbus"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let expected = "bool true\nbyte 7\nint16 -300\nuint16 65000\nint32 -5\nuint32 4000000000\nint64 -9000000000\n\
        uint64 9000000000\ndouble 1.5\nstr héllo\npath /a/b\nsignature a{sv}\narray i 2\n  int32 1\n  int32 2\n\
        array s 0\ndict s v 0\ndict s v 1\n  str k\n  variant\n    int32 4\n\
        struct 2\n  int32 1\n  struct 1\n    str n\nvariant\n  variant\n    int32 9\n";
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "each value comes back as it went");
}

#[test]
fn a_signal_and_a_changed_property_reach_a_client_in_that_order() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("serve_signal", &notes_program());
    let (_program, _lines) = run_streaming(&dir, &bus.address, &[]);
    wait_until(|| owner_of(&client, SERVED).is_some(), "the program owns its name");
    let listener = bus_client(&bus.address);
    zbus::block_on(async {
        listener
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "AddMatch",
                &format!("type='signal',path='{SERVED_PATH}'").as_str(),
            )
            .await
            .expect("the match is added");
    });
    // A stream drops the signals that come while no one polls it (zbus broadcasts to the active receivers only), so the
    // thread polls it once, and the test calls `Fire` after that.
    let (ready, started) = mpsc::channel();
    let (heard, signals) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async {
            let mut stream = MessageStream::from(&listener);
            poll_fn(|cx| {
                let _ = Pin::new(&mut stream).poll_next(cx);
                std::task::Poll::Ready(())
            })
            .await;
            let _ = ready.send(());
            while let Some(Ok(message)) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let header = message.header();
                let member = header.member().map(|m| m.to_string()).unwrap_or_default();
                let interface = header.interface().map(|i| i.to_string()).unwrap_or_default();
                let _ = heard.send(format!("{interface} {member}"));
            }
        });
    });
    started.recv_timeout(Duration::from_secs(10)).expect("the listener is active within 10 s");
    ask(&client, SERVED_PATH, SERVED_IFACE, "Fire", &()).expect("Fire answers");
    let first = signals.recv_timeout(Duration::from_secs(2)).expect("the signal arrives");
    let second = signals.recv_timeout(Duration::from_secs(2)).expect("the changed property arrives");
    assert_eq!(first, format!("{SERVED_IFACE} Changed"));
    assert_eq!(second, "org.freedesktop.DBus.Properties PropertiesChanged");
}

/// The signals of a burst, and the length of each one's text: together they are far more than a socket takes at once.
const BURST_SIGNALS: usize = 40;
const BURST_TEXT: usize = 200_000;

/// A program that serves `Burst`. The method emits `BURST_SIGNALS` signals `Chunk`, each with an index and a long text,
/// and then answers `done`.
fn burst_program() -> String {
    let text = "x".repeat(BURST_TEXT);
    let source = r#"import "kachel/dbus"

fn burst(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  for i in range(0, BURST_SIGNALS) do
    dbus.emit("/org/example/Notes", "org.example.Notes", "Chunk", [dbus.Int32(i), dbus.Str("TEXT")])
  end
  Ok([dbus.Str("done")])
end

pub fn main()
  dbus.own("org.example.Notes")
  dbus.serve("/org/example/Notes", {name = "org.example.Notes", methods = [
      {name = "Burst", takes = [], gives = [("answer", "s")], handle = burst}],
    properties = [], signals = [{name = "Chunk", args = [("index", "i"), ("text", "s")]}]})
end
"#;
    source.replace("BURST_SIGNALS", &BURST_SIGNALS.to_string()).replace("TEXT", &text)
}

#[test]
fn a_burst_of_signals_is_read_in_order_and_the_reply_comes_after_them() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("serve_burst", &burst_program());
    let (_program, _lines) = run_streaming(&dir, &bus.address, &[]);
    wait_until(|| owner_of(&client, SERVED).is_some(), "the program owns its name");
    // One connection reads the signals and sends the call: there is no order between two connections, so the reply
    // can only come after the signals when both are read from the same connection, in the order the bus gave them.
    let rule = format!("type='signal',path='{SERVED_PATH}',interface='{SERVED_IFACE}'");
    zbus::block_on(client.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "AddMatch",
        &rule.as_str(),
    ))
    .expect("the match is added");
    let mut stream = MessageStream::from(&client);
    stream.set_max_queued(std::num::NonZeroUsize::new(256).expect("the capacity is not zero"));
    // A thread polls the stream once, which makes it active, and tells the test; then it waits 500 ms before it reads
    // again, so that the burst is sent while nobody reads. Then it hands each message over.
    let (ready, started) = mpsc::channel();
    let (handed, messages) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            poll_fn(|cx| {
                let _ = Pin::new(&mut stream).poll_next(cx);
                std::task::Poll::Ready(())
            })
            .await;
            let _ = ready.send(());
            thread::sleep(Duration::from_millis(500));
            loop {
                match poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                    Some(Ok(message)) => {
                        if handed.send(message).is_err() {
                            return;
                        }
                    }
                    _ => return,
                }
            }
        });
    });
    started.recv_timeout(Duration::from_secs(10)).expect("the stream is active within 10 s");
    let call = zbus::Message::method_call(SERVED_PATH, "Burst")
        .destination(SERVED)
        .interface(SERVED_IFACE)
        .build(&())
        .expect("the call is built");
    let serial = call.primary_header().serial_num();
    zbus::block_on(client.send(&call)).expect("the call is sent");
    // Each message of the connection is read in order, until the reply with the serial of the call. The signals before
    // it are the burst, in the order they were sent, and none of them comes after the reply.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut indexes = Vec::new();
    let reply = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let message = messages.recv_timeout(left).expect("the reply comes within 10 s");
        let header = message.header();
        if header.reply_serial() == Some(serial) {
            break message;
        }
        let is_chunk = header.member().is_some_and(|m| m.as_str() == "Chunk")
            && header.interface().is_some_and(|i| i.as_str() == SERVED_IFACE);
        if is_chunk {
            let (index, text): (i32, String) = message.body().deserialize().expect("the arguments of the signal");
            assert_eq!(text.len(), BURST_TEXT, "the text of signal {index} is whole");
            indexes.push(index);
        }
    };
    let text: String = reply.body().deserialize().expect("the answer is text");
    assert_eq!(text, "done", "the reply is the answer of Burst");
    assert_eq!(indexes, (0..BURST_SIGNALS as i32).collect::<Vec<_>>(), "all signals, in the order they were sent");
}

#[test]
fn properties_and_introspection_are_answered_on_the_real_bus() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("serve_properties", &notes_program());
    let (_program, _lines) = run_streaming(&dir, &bus.address, &[]);
    wait_until(|| owner_of(&client, SERVED).is_some(), "the program owns its name");
    let props = "org.freedesktop.DBus.Properties";
    let version = ask(&client, SERVED_PATH, props, "Get", &(SERVED_IFACE, "Version")).expect("Get answers");
    let body = version.body();
    let value: zbus::wire::Variant = body.deserialize().expect("the value is a variant");
    assert!(format!("{value:?}").contains("\"1\""), "Version is 1: {value:?}");
    let all = ask(&client, SERVED_PATH, props, "GetAll", &(SERVED_IFACE,)).expect("GetAll answers");
    let body = all.body();
    let props_of: std::collections::HashMap<String, zbus::wire::Variant> =
        body.deserialize().expect("GetAll answers a dict of variants");
    assert!(props_of.contains_key("Version"), "GetAll lists the property");
    let read_only =
        ask(&client, SERVED_PATH, props, "Set", &(SERVED_IFACE, "Version", zbus::wire::Variant::Str("2".into())));
    assert_eq!(
        error_name(read_only.expect_err("a property is read-only")),
        "org.freedesktop.DBus.Error.PropertyReadOnly"
    );
    let xml = ask(&client, SERVED_PATH, "org.freedesktop.DBus.Introspectable", "Introspect", &()).expect("Introspect");
    let text: String = xml.body().deserialize().expect("the XML is text");
    assert!(text.starts_with("<!DOCTYPE node"), "the document type comes first");
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(&text, options).expect("the description is well formed XML");
    assert_eq!(doc.root_element().tag_name().name(), "node");
    assert_eq!(describe(&doc, SERVED_IFACE), expected_notes_interface(), "the served interface, as parsed");
}

/// The members of the interface `name` of an introspection document, one line each: a method or a signal or a property
/// with its name, then its arguments (`in`, `out` or `-` for a signal, the name and the type).
fn describe(doc: &roxmltree::Document, name: &str) -> Vec<String> {
    let interface = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("interface") && n.attribute("name") == Some(name))
        .unwrap_or_else(|| panic!("the description has no interface {name}"));
    let mut lines = Vec::new();
    for member in interface.children().filter(|n| n.is_element()) {
        let member_name = member.attribute("name").unwrap_or_default();
        match member.tag_name().name() {
            "property" => lines.push(format!(
                "property {member_name} {} {}",
                member.attribute("type").unwrap_or_default(),
                member.attribute("access").unwrap_or_default()
            )),
            kind => {
                lines.push(format!("{kind} {member_name}"));
                for arg in member.children().filter(|n| n.has_tag_name("arg")) {
                    lines.push(format!(
                        "  {} {} {}",
                        arg.attribute("direction").unwrap_or("-"),
                        arg.attribute("name").unwrap_or_default(),
                        arg.attribute("type").unwrap_or_default()
                    ));
                }
            }
        }
    }
    lines
}

/// The members of the served interface of `NOTES`, as `describe` gives them.
fn expected_notes_interface() -> Vec<String> {
    let mut lines = vec![
        "method Mix".to_string(),
        "  in x i".to_string(),
        "  in y s".to_string(),
        "  out sum i".to_string(),
        "  out text s".to_string(),
        "method Fail".to_string(),
        "method Boom".to_string(),
        "method Echo".to_string(),
    ];
    for (i, sig) in EIGHTEEN.iter().enumerate() {
        lines.push(format!("  in v{i} {sig}"));
    }
    for (i, sig) in EIGHTEEN.iter().enumerate() {
        lines.push(format!("  out v{i} {sig}"));
    }
    lines.extend(
        ["method Relay", "  out answer s", "method Fire", "property Version s read", "signal Changed", "  - value i"]
            .map(String::from),
    );
    lines
}

/// A program that waits for `SERVED` (or `name`) and says nothing else: it keeps the run alive by its name.
fn waiting_program(name: &str) -> String {
    format!(
        r#"import "kachel/dbus"

pub fn main()
  dbus.own("{name}")
end
"#
    )
}

#[test]
fn a_taken_name_is_waited_for_with_a_warning_and_taken_over_when_it_is_free() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    // The test's own connection owns the name first, as another program does.
    assert_eq!(request_name(&client, "org.example.Taken"), 1, "the test owns the name first");
    let dir = scratch("serve_taken", &waiting_program("org.example.Taken"));
    let (_program, _lines) = run_streaming(&dir, &bus.address, &[]);
    let stderr = dir.join("stderr.txt");
    wait_until(
        || fs::read_to_string(&stderr).unwrap_or_default().contains("warning[W0022]"),
        "the program warns that the name is taken",
    );
    let text = fs::read_to_string(&stderr).expect("the stderr is read");
    assert!(
        text.contains(
            "the name `org.example.Taken` belongs to another program; the shell takes it over when it is free"
        ),
        "{text}"
    );
    let owner_before = owner_of(&client, "org.example.Taken");
    assert_eq!(owner_before, owner_of(&client, "org.example.Taken"), "the other program keeps the name meanwhile");
    release_name(&client, "org.example.Taken");
    wait_until(
        || owner_of(&client, "org.example.Taken").is_some_and(|owner| Some(owner) != owner_before),
        "the program takes the name over",
    );
    assert_eq!(
        fs::read_to_string(&stderr).unwrap_or_default().matches("W0022").count(),
        1,
        "the wait is announced once"
    );
}

#[test]
fn a_second_program_does_not_take_a_name_from_the_first() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let first_dir = scratch("serve_first", &notes_program());
    let (_first, _first_lines) = run_streaming(&first_dir, &bus.address, &[]);
    wait_until(|| owner_of(&client, SERVED).is_some(), "the first program owns its name");
    let first_owner = owner_of(&client, SERVED);
    let second_dir = scratch("serve_second", &waiting_program(SERVED));
    let (_second, _second_lines) = run_streaming(&second_dir, &bus.address, &[]);
    let stderr = second_dir.join("stderr.txt");
    wait_until(
        || fs::read_to_string(&stderr).unwrap_or_default().contains("warning[W0022]"),
        "the second program warns that the name is taken",
    );
    assert_eq!(owner_of(&client, SERVED), first_owner, "the first program keeps its name");
    let answer = ask(&client, SERVED_PATH, SERVED_IFACE, "Mix", &(1i32, "still")).expect("the first program answers");
    let (sum, text): (i32, String) = answer.body().deserialize().expect("the answer is read");
    assert_eq!((sum, text.as_str()), (2, "still!"));
}

#[test]
fn a_program_that_calls_its_own_name_gets_the_answer_of_that_call() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("serve_relay", &notes_program());
    let (_program, lines) = run_streaming(&dir, &bus.address, &[]);
    wait_until(|| owner_of(&client, SERVED).is_some(), "the program owns its name");
    let answer = ask(&client, SERVED_PATH, SERVED_IFACE, "Relay", &()).expect("Relay answers at once");
    let text: String = answer.body().deserialize().expect("the answer is read");
    assert_eq!(text, "relayed");
    assert_eq!(line_starting(&lines, "inner ok 2"), "inner ok 2", "the handler's call of its own name is answered");
}

/// Writes `text` to the program of `dir` once, and waits until `done` holds (or 5 s pass). The callers wait for the
/// program to answer first, so it was compiled from the text before the edit. A save between that compile and the start
/// of the project watch is checked when the watch starts (#265), so the edit is not lost and needs no second write.
fn edit_until(dir: &Path, text: &str, done: impl Fn() -> bool, what: &str) {
    fs::write(dir.join("main.kl"), text).expect("the edit is written");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen within 5 s");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Calls `Hello` of the served object until `stop`, from a connection of its own, and returns the answers in order.
fn hello_loop(
    address: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    answers: std::sync::Arc<std::sync::Mutex<Vec<Result<i32, String>>>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let client = bus_client(&address);
        while !stop.load(Ordering::Relaxed) {
            let reply = zbus::block_on(client.call_method(Some(SERVED), SERVED_PATH, Some(SERVED_IFACE), "Hello", &()));
            let answer = match reply {
                Ok(message) => message.body().deserialize::<i32>().map_err(|e| e.to_string()),
                Err(error) => Err(error_name(error)),
            };
            answers.lock().expect("the answers are not poisoned").push(answer);
            thread::sleep(Duration::from_millis(2));
        }
    })
}

#[test]
fn a_call_during_a_reload_is_answered_and_the_name_stays_owned_until_an_edit_drops_it() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("serve_reload", &edition_program(1));
    let (mut program, lines) = run_streaming(&dir, &bus.address, &["--headless"]);
    assert_eq!(line_starting(&lines, "edition 1"), "edition 1");
    wait_until(|| owner_of(&client, SERVED).is_some(), "the program owns its name");
    // From here on, a change of the owner of the name is news; there is none in the reloads that keep the name.
    let listener = bus_client(&bus.address);
    zbus::block_on(async {
        listener
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "AddMatch",
                &format!("type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{SERVED}'")
                    .as_str(),
            )
            .await
            .expect("the match is added");
    });
    let (changed, owner_changes) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async {
            let mut stream = MessageStream::from(&listener);
            while let Some(Ok(message)) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let _ = changed.send(format!("{:?}", message.body()));
            }
        });
    });
    let owner = owner_of(&client, SERVED);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answers = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls = hello_loop(bus.address.clone(), std::sync::Arc::clone(&stop), std::sync::Arc::clone(&answers));
    let seen = |value: i32| answers.lock().expect("not poisoned").contains(&Ok(value));
    wait_until(|| seen(1), "the first edition answers");
    edit_until(&dir, &edition_program(2), || seen(2), "the second edition answers");
    assert_eq!(line_starting(&lines, "edition 2"), "edition 2");
    stop.store(true, Ordering::Relaxed);
    calls.join().expect("the calls end");
    let answers = answers.lock().expect("not poisoned").clone();
    let errors: Vec<&Result<i32, String>> = answers.iter().filter(|a| a.is_err()).collect();
    assert!(errors.is_empty(), "every call is answered without an error: {errors:?}");
    let first_two = answers.iter().position(|a| *a == Ok(2)).expect("the second edition answered");
    assert!(answers[..first_two].iter().all(|a| *a == Ok(1) || *a == Ok(2)));
    assert!(answers[first_two..].iter().all(|a| *a == Ok(2)), "after the reload only the new edition answers");
    assert_eq!(owner_of(&client, SERVED), owner, "the owner of the name never changes");
    assert!(owner_changes.try_iter().next().is_none(), "no owner change of the name is seen during the reloads");
    // The third edition does not own the name: the bus takes it away, and it is free for another program.
    edit_until(&dir, &edition_program(3), || owner_of(&client, SERVED).is_none(), "the edit drops the name");
    assert_eq!(line_starting(&lines, "edition 3"), "edition 3");
    // The name is free once the edit has dropped it: asking for it then does not queue this connection behind an owner.
    assert_eq!(request_name(&client, SERVED), 1, "the name is free for another program");
    release_name(&client, SERVED);
    let _ = program.kill();
    let _ = program.wait();
}

#[test]
fn a_reload_that_does_not_compile_keeps_the_old_program_answering() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("serve_broken_reload", &edition_program(1));
    let (_program, lines) = run_streaming(&dir, &bus.address, &["--headless"]);
    assert_eq!(line_starting(&lines, "edition 1"), "edition 1");
    wait_until(|| owner_of(&client, SERVED).is_some(), "the program owns its name");
    let stderr = dir.join("stderr.txt");
    let broken = "pub fn main()\n  let x = \n";
    edit_until(
        &dir,
        broken,
        || fs::read_to_string(&stderr).unwrap_or_default().contains("error["),
        "the failed check is reported",
    );
    let answer = ask(&client, SERVED_PATH, SERVED_IFACE, "Hello", &()).expect("the old program answers");
    assert_eq!(answer.body().deserialize::<i32>().expect("the answer is a number"), 1, "the first edition still runs");
}

/// The target of `dbus.System`: the service of the test on the system bus.
const SYSTEM_TARGET: &str =
    r#"{bus = dbus.System, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"}"#;

/// A program that names the system bus: it reads the title of the service there and calls `Set` on it (`dbus.System`,
/// ADR 0102). The answer says whether the call was answered.
fn system_program() -> String {
    format!(
        r#"{TEXT}
pub fn main()
  shell.on_change(fn() text_of(dbus.property({SYSTEM_TARGET}, "Title")) end, fn(t) print("title {{t}}") end)
  dbus.call({SYSTEM_TARGET}, "Set", [dbus.Str("from kachel")], fn(r) answered(r) end)
end

fn answered(result: Result[[dbus.Value], dbus.Error]): ()
  match result
    Ok(_) => print("answer ok")
    Err(error) => print("answer failed {{error.name}}")
  end
end
"#
    )
}

#[test]
fn a_program_that_names_dbus_system_calls_and_reads_the_system_bus() {
    for backend in common::BACKENDS {
        // The system bus is a private bus of the test with the service; the session bus is a path that does not exist,
        // so a call or a read that goes to the session bus finds no service and fails.
        let system = PrivateBus::start();
        let client = bus_client(&system.address);
        let service = start_props(&system, SERVICE, "one");
        let dir = scratch(&format!("system_{backend}"), &system_program());
        let (mut child, lines) = run_streaming_mode(&dir, NO_BUS, &system.address, backend, &[]);
        let mut seen = lines_until(&lines, "title from kachel");
        if !seen.iter().any(|line| line.starts_with("answer")) {
            seen.extend(lines_until(&lines, "answer"));
        }
        assert!(seen.contains(&"answer ok".to_string()), "{backend}: the call reached the system bus: {seen:?}");
        child.kill().expect("kachel is stopped");
        child.wait().expect("kachel ends");
        quit(&client, SERVICE, service);
    }
}

/// The served program of the change test (ADR 0110, #277, part C2): it owns `SERVED` and serves `Hello`, which answers 1, and
/// its bar is an element of `main`, so the shell changes to compiled code.
const OWNED: &str = r#"import "kachel/dbus"
import "kachel/shell"

fn hello(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  Ok([dbus.Int32(1)])
end

pub fn main()
  dbus.own("org.example.Notes")
  dbus.serve("/org/example/Notes", {name = "org.example.Notes", methods = [
      {name = "Hello", takes = [], gives = [("edition", "i")], handle = hello}],
    properties = [], signals = []})
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Text { text = "bar" })
end
"#;

/// The `Hello` of the served object of `OWNED`, as its answer.
fn hello_of(client: &Connection) -> i32 {
    let reply = ask(client, SERVED_PATH, SERVED_IFACE, "Hello", &()).expect("Hello is answered");
    reply.body().deserialize::<i32>().expect("the answer is read")
}

/// Waits, for up to 10 s, until `name` has an owner on the bus of `client`.
fn wait_for_owner(client: &Connection, name: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while owner_of(client, name).is_none() {
        assert!(Instant::now() < deadline, "{name} is owned within 10 s");
        thread::sleep(Duration::from_millis(10));
    }
}

/// (a): the name that the shell owns and the object it serves are there before and after the change, and the name is never
/// seen without an owner while the change runs (ADR 0110, #277, part C2). A watcher asks for the owner in a loop meanwhile.
#[test]
fn a_name_and_the_object_it_serves_are_kept_across_the_change() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("owned_change", OWNED);
    let live = common::live::Live::start_on_bus(&dir, OWNED, Some("ask"), &bus.address);
    wait_for_owner(&client, SERVED);
    assert_eq!(hello_of(&client), 1, "the object answers before the change");
    let watcher = client.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let lost = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (stop_w, lost_w) = (stop.clone(), lost.clone());
    let polling = thread::spawn(move || {
        while !stop_w.load(Ordering::Relaxed) {
            if owner_of(&watcher, SERVED).is_none() {
                lost_w.fetch_add(1, Ordering::Relaxed);
            }
            thread::sleep(Duration::from_millis(2));
        }
    });
    live.change_now();
    stop.store(true, Ordering::Relaxed);
    polling.join().expect("the watcher ends");
    assert_eq!(lost.load(Ordering::Relaxed), 0, "the name is never without an owner while the change runs");
    assert!(owner_of(&client, SERVED).is_some(), "the name is still owned after the change");
    assert_eq!(hello_of(&client), 1, "the object answers after the change");
}

/// The program of (b) (ADR 0110, #277, part C2): at its start it calls `Hold` on a name that the test owns, and its callback
/// prints the answer. Its bar is an element of `main`.
const HELD: &str = r#"import "kachel/dbus"
import "kachel/shell"

fn answered(r: Result[[dbus.Value], dbus.Error]): ()
  match r
    Ok(_) => print("answer ok")
    Err(error) => print("answer failed {error.name}")
  end
end

pub fn main()
  dbus.call({bus = dbus.Session, service = "org.example.Held", path = "/org/example/Held",
    interface = "org.example.Held"}, "Hold", [], fn(r) answered(r) end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Text { text = "bar" })
end
"#;

/// (b): a call that is open at the change, and answered after it, runs its callback exactly once, with the answer (ADR 0110,
/// #277, part C2). The test owns the name, takes the call and keeps it unanswered until the change is done.
#[test]
fn an_open_call_answered_after_the_change_runs_its_callback_once() {
    let bus = PrivateBus::start();
    let server = zbus::block_on(async {
        zbus::connection::Builder::address(bus.address.as_str()).build().await.expect("the service connects")
    });
    // The stream is made before the name is asked for (as `start_props` does): the call of the shell is kept for it.
    let mut stream = MessageStream::from(&server);
    zbus::block_on(server.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "RequestName",
        &("org.example.Held", 0u32),
    ))
    .expect("the name is requested");
    let dir = scratch("open_call", HELD);
    let live = common::live::Live::start_on_bus(&dir, HELD, Some("ask"), &bus.address);
    // The shell calls `Hold` when it starts: the test takes the call and keeps it open.
    let call = loop {
        let message = zbus::block_on(poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)))
            .expect("the bus keeps the stream open")
            .expect("the message is read");
        if message.header().member().is_some_and(|member| member.as_str() == "Hold") {
            break message;
        }
    };
    live.change_now();
    assert!(
        !live.lines().iter().any(|l| l.starts_with("answer")),
        "the call is open at the change: {:?}",
        live.lines()
    );
    zbus::block_on(server.reply(&call.header(), &"held")).expect("the answer is sent");
    live.wait_for(|| live.lines().iter().any(|l| l.starts_with("answer")), "the answer is printed");
    thread::sleep(Duration::from_millis(300));
    let answers: Vec<String> = live.lines().into_iter().filter(|l| l.starts_with("answer")).collect();
    assert_eq!(answers, vec!["answer ok".to_string()], "the callback runs once, with the answer");
}

// Serving on the system bus, and methods that answer later (#297).

/// The name and the path of the registrar of the test on the system bus, and the agent's interface it calls back.
const REGISTRAR: &str = "org.example.Reg";
const AGENT_IFACE: &str = "org.example.Agent";

/// The program of the system-bus test: it serves the agent on the system bus, with no name of its own, and gives its path to
/// the registrar. `Confirm` answers 300 ms later, by `time.after`; `Quick` answers at once.
const AGENT: &str = r#"import "kachel/dbus"
import "std/time"

fn confirm(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  time.after(300ms, fn() answer(Ok([dbus.Str("confirmed")])) end)
end

fn quick(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  answer(Ok([dbus.Str("quick")]))
end

pub fn main()
  dbus.serve_on(dbus.System, "/org/example/Agent", {name = "org.example.Agent", methods = [], properties = [], signals = []},
    [{name = "Confirm", takes = [("what", "s")], gives = [("answer", "s")], handle = confirm},
     {name = "Quick", takes = [], gives = [("answer", "s")], handle = quick}])
  dbus.call({bus = dbus.System, service = "org.example.Reg", path = "/org/example/Reg", interface = "org.example.Reg"},
    "Register", [dbus.Str("/org/example/Agent")], fn(r) print("registered") end)
end
"#;

/// The text of a reply of the registrar's call: its string, or the name of its error.
fn reply_text(reply: zbus::Result<zbus::Message>) -> String {
    match reply {
        Ok(message) => message.body().deserialize::<String>().unwrap_or_else(|why| format!("unreadable {why}")),
        Err(error) => error_name(error),
    }
}

/// The registrar of the test on `address`: it owns `org.example.Reg`. On `Register` it calls the sender back at the path it
/// gave, `Confirm` and `Quick` at once, and sends each answer on `results` as it comes.
fn start_registrar(address: String, results: mpsc::Sender<(&'static str, String)>) {
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("the registrar connects");
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &(REGISTRAR, 0u32),
                )
                .await
                .expect("the registrar owns its name");
            let mut stream = MessageStream::from(&connection);
            ready.send(()).expect("the test waits for the registrar");
            loop {
                let Some(Ok(message)) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await else {
                    break;
                };
                if message.header().member().is_none_or(|member| member.as_str() != "Register") {
                    continue;
                }
                let path: String = message.body().deserialize().expect("the path is a string");
                let sender = message.header().sender().expect("the call has a sender").to_string();
                connection.reply(&message.header(), &()).await.expect("Register is answered");
                let (calling, results_later) = (connection.clone(), results.clone());
                let (sender_later, path_later) = (sender.clone(), path.clone());
                thread::spawn(move || {
                    zbus::block_on(async move {
                        let reply = calling
                            .call_method(
                                Some(sender_later.as_str()),
                                path_later.as_str(),
                                Some(AGENT_IFACE),
                                "Confirm",
                                &("x",),
                            )
                            .await;
                        let _ = results_later.send(("confirm", reply_text(reply)));
                    })
                });
                let quick =
                    connection.call_method(Some(sender.as_str()), path.as_str(), Some(AGENT_IFACE), "Quick", &()).await;
                let _ = results.send(("quick", reply_text(quick)));
            }
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("the registrar is ready within 2 s");
}

/// A program serves an object on the system bus without a name, the caller learns its unique name from the
/// call that registers it, and a method that answers later by `time.after` answers after a call that is answered at once.
#[test]
fn a_later_answer_on_the_system_bus_reaches_its_caller_after_an_answer_at_once() {
    let system = PrivateBus::start();
    let (results_tx, results) = mpsc::channel();
    start_registrar(system.address.clone(), results_tx);
    let dir = scratch("system_later", AGENT);
    let (mut child, _lines) = run_streaming_on(&dir, NO_BUS, &system.address, &[]);
    let first = results.recv_timeout(Duration::from_secs(10)).expect("the registrar hears the quick answer");
    let second = results.recv_timeout(Duration::from_secs(10)).expect("the registrar hears the later answer");
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(first, ("quick", "quick".to_string()), "the call answered at once comes first");
    assert_eq!(second, ("confirm", "confirmed".to_string()), "the call answered later comes with its answer");
}

/// The program of the reload test: it serves `Wait` on the session bus, which answers after 5 s. Its edition is in its first line.
fn late_program(edition: u32) -> String {
    format!(
        r#"-- edition {edition}
import "kachel/dbus"
import "kachel/shell"
import "std/time"

fn later(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  time.after(5s, fn() answer(Ok([dbus.Str("late")])) end)
end

component Bar()
  Text {{ text = "bar" }}
end

pub fn main()
  print("edition {edition}")
  dbus.own("org.example.Late")
  dbus.serve_on(dbus.Session, "/org/example/Late", {{name = "org.example.Late", methods = [], properties = [], signals = []}},
    [{{name = "Wait", takes = [], gives = [("answer", "s")], handle = later}}])
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 40px}}, Bar {{}})
end
"#
    )
}

/// A call that a method answers later has open at a reload of the edited source is answered with an error, once; the
/// new program does not see the call (#297, point 5).
#[test]
fn a_later_call_open_at_a_reload_is_answered_with_an_error_and_the_new_program_does_not_get_it() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("later_reload", &late_program(1));
    let (mut child, lines) = run_streaming(&dir, &bus.address, &["--headless"]);
    wait_until(|| owner_of(&client, "org.example.Late").is_some(), "the program owns its name");
    let caller = bus_client(&bus.address);
    let asked = thread::spawn(move || {
        zbus::block_on(caller.call_method(
            Some("org.example.Late"),
            "/org/example/Late",
            Some("org.example.Late"),
            "Wait",
            &(),
        ))
        .map(|_| ())
        .map_err(error_name)
    });
    thread::sleep(Duration::from_millis(500));
    fs::write(dir.join("main.kl"), late_program(2)).expect("the edit is written");
    line_starting(&lines, "edition 2");
    let answer = asked.join().expect("the caller returns");
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(answer, Err("org.freedesktop.DBus.Error.Failed".to_string()), "the open call gets the reload's error");
    assert!(!lines.try_iter().any(|line| line == "late"), "the old handler does not answer after the reload");
}

/// Sends `member` of `path` on `service` from `client`, and collects the replies to that call: the first one within 10 s,
/// then every one that comes within `window` after it. An answer is `Ok` with its text, an error is `Err` with its text.
fn replies_to(
    client: &Connection,
    service: &str,
    path: &str,
    interface: &str,
    member: &str,
    window: Duration,
) -> Vec<Result<String, String>> {
    let mut stream = MessageStream::from(client);
    // A thread polls the stream once, which makes it active, and then hands each message over: the call is sent after that.
    let (ready, started) = mpsc::channel();
    let (handed, messages) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            poll_fn(|cx| {
                let _ = Pin::new(&mut stream).poll_next(cx);
                std::task::Poll::Ready(())
            })
            .await;
            let _ = ready.send(());
            loop {
                match poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                    Some(Ok(message)) => {
                        if handed.send(message).is_err() {
                            return;
                        }
                    }
                    _ => return,
                }
            }
        });
    });
    started.recv_timeout(Duration::from_secs(10)).expect("the stream is active within 10 s");
    let call = zbus::Message::method_call(path, member)
        .destination(service)
        .interface(interface)
        .build(&())
        .expect("the call is built");
    let serial = call.primary_header().serial_num();
    zbus::block_on(client.send(&call)).expect("the call is sent");
    let mut replies = Vec::new();
    loop {
        let timeout = if replies.is_empty() { Duration::from_secs(10) } else { window };
        let Ok(message) = messages.recv_timeout(timeout) else { break };
        if message.header().reply_serial() != Some(serial) {
            continue;
        }
        let text: String = message.body().deserialize().unwrap_or_default();
        replies.push(if message.message_type() == zbus::message::Type::Error { Err(text) } else { Ok(text) });
    }
    assert!(!replies.is_empty(), "the call {member} got no reply within 10 s");
    replies
}

/// The program of the later-answer tests on the session bus: `Twice` answers twice at once, `Once` answers once at once, and
/// `Hold` answers 300 ms later from `time.after`, after it has printed `held`.
const LATER_SERVED: &str = "org.example.Later";
const LATER_PATH: &str = "/org/example/Later";

fn twice_program() -> String {
    format!(
        r#"import "kachel/dbus"
import "kachel/shell"

fn twice(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  answer(Ok([dbus.Str("first")]))
  answer(Ok([dbus.Str("second")]))
end

fn once(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  answer(Ok([dbus.Str("once")]))
end

component Bar()
  Text {{ text = "bar" }}
end

pub fn main()
  dbus.own("{LATER_SERVED}")
  dbus.serve_on(dbus.Session, "{LATER_PATH}", {{name = "{LATER_SERVED}", methods = [], properties = [], signals = []}},
    [{{name = "Twice", takes = [], gives = [("answer", "s")], handle = twice}},
     {{name = "Once", takes = [], gives = [("answer", "s")], handle = once}}])
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 40px}}, Bar {{}})
end
"#
    )
}

/// A method answered twice gives its caller one reply, the second answer is ignored with one warning, and the run goes on.
#[test]
fn a_second_answer_is_ignored_with_one_warning_and_the_run_goes_on() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("second_answer", &twice_program());
    let (_program, _lines) = run_streaming(&dir, &bus.address, &["--headless"]);
    wait_until(|| owner_of(&client, LATER_SERVED).is_some(), "the program owns its name");
    let twice = replies_to(&client, LATER_SERVED, LATER_PATH, LATER_SERVED, "Twice", Duration::from_millis(500));
    assert_eq!(twice, vec![Ok("first".to_string())], "the caller gets the first answer and no second reply");
    let once = replies_to(&client, LATER_SERVED, LATER_PATH, LATER_SERVED, "Once", Duration::from_millis(100));
    assert_eq!(once, vec![Ok("once".to_string())], "the run goes on: the next call is answered");
    let stderr = fs::read_to_string(dir.join("stderr.txt")).unwrap_or_default();
    let warnings: Vec<&str> = stderr.lines().filter(|line| line.contains("W0023")).collect();
    assert_eq!(warnings.len(), 1, "one warning for the second answer: {stderr}");
    assert!(warnings[0].contains("a second answer of a call is ignored"), "the warning names it: {stderr}");
}

/// The program of the caller test: `Hold` prints `held`, and answers 300 ms later, printing `answered` after the answer is sent.
fn hold_program() -> String {
    format!(
        r#"import "kachel/dbus"
import "kachel/shell"
import "std/time"

fn hold(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  print("held")
  time.after(300ms, fn()
    answer(Ok([dbus.Str("late")]))
    print("answered")
  end)
end

fn once(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  answer(Ok([dbus.Str("once")]))
end

component Bar()
  Text {{ text = "bar" }}
end

pub fn main()
  dbus.own("{LATER_SERVED}")
  dbus.serve_on(dbus.Session, "{LATER_PATH}", {{name = "{LATER_SERVED}", methods = [], properties = [], signals = []}},
    [{{name = "Hold", takes = [], gives = [("answer", "s")], handle = hold}},
     {{name = "Once", takes = [], gives = [("answer", "s")], handle = once}}])
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 40px}}, Bar {{}})
end
"#
    )
}

/// The caller of a method that answers later disconnects before the answer. The answer is sent to nobody: no warning,
/// the run goes on, and the next call of another client is answered.
#[test]
fn a_caller_that_is_gone_before_the_answer_gives_no_warning_and_the_next_call_is_answered() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("caller_gone", &hold_program());
    let (_program, lines) = run_streaming(&dir, &bus.address, &["--headless"]);
    wait_until(|| owner_of(&client, LATER_SERVED).is_some(), "the program owns its name");
    let caller = bus_client(&bus.address);
    let call = zbus::Message::method_call(LATER_PATH, "Hold")
        .destination(LATER_SERVED)
        .interface(LATER_SERVED)
        .build(&())
        .expect("the call is built");
    zbus::block_on(caller.send(&call)).expect("the call is sent");
    line_starting(&lines, "held");
    drop(caller);
    line_starting(&lines, "answered");
    let once = replies_to(&client, LATER_SERVED, LATER_PATH, LATER_SERVED, "Once", Duration::from_millis(100));
    assert_eq!(once, vec![Ok("once".to_string())], "the next call of another client is answered");
    let stderr = fs::read_to_string(dir.join("stderr.txt")).unwrap_or_default();
    assert!(!stderr.contains("W0023"), "no warning for an answer to a caller that is gone: {stderr}");
}

/// The program of the kept-answer test: `Hold` keeps its answer in a `state`, and `Release` answers it later. The change to compiled code
/// (ADR 0110) keeps the state and the open call.
const KEPT_PROGRAM: &str = r#"import "kachel/dbus"
import "kachel/shell"

fn nothing(r: Result[[dbus.Value], dbus.Error]): ()
end

state pending = nothing

fn hold(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  print("held")
  pending = answer
end

fn release(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  pending(Ok([dbus.Str("released")]))
  Ok([])
end

component Bar()
  Text { text = "bar" }
end

pub fn main()
  dbus.own("org.example.Later")
  dbus.serve_on(dbus.Session, "/org/example/Later", {name = "org.example.Later", methods = [], properties = [], signals = []},
    [{name = "Hold", takes = [], gives = [("answer", "s")], handle = hold}])
  dbus.serve("/org/example/Later/Release", {name = "org.example.Later.Release", methods = [
    {name = "Release", takes = [], gives = [], handle = release}], properties = [], signals = []})
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
end
"#;

/// A call that a method keeps open in a `state` is answered once after a change to compiled code (ADR 0110).
#[test]
fn an_answer_kept_in_a_state_survives_the_change_to_compiled_code_and_is_sent_once() {
    let bus = PrivateBus::start();
    let client = bus_client(&bus.address);
    let dir = scratch("kept_state", KEPT_PROGRAM);
    let live = common::live::Live::start_on_bus(&dir, KEPT_PROGRAM, Some("ask"), &bus.address);
    wait_until(|| owner_of(&client, LATER_SERVED).is_some(), "the program owns its name");
    let caller = bus_client(&bus.address);
    let asked = thread::spawn(move || {
        replies_to(&caller, LATER_SERVED, LATER_PATH, LATER_SERVED, "Hold", Duration::from_millis(500))
    });
    live.wait_for(|| live.lines().iter().any(|l| l == "held"), "the handler keeps the call");
    live.change_now();
    assert!(!asked.is_finished(), "the call is open after the change");
    zbus::block_on(client.call_method(
        Some(LATER_SERVED),
        "/org/example/Later/Release",
        Some("org.example.Later.Release"),
        "Release",
        &(),
    ))
    .expect("Release is answered");
    let replies = asked.join().expect("the caller returns");
    assert_eq!(replies, vec![Ok("released".to_string())], "the caller gets the kept answer once");
}

/// The program of the lost-connection test: it serves `Agent` on the system bus, registers it with the registrar, and registers it again 3 s
/// later, when the system bus has been ended and started again at the same address (the test does that in between).
const AGENT_AGAIN: &str = r#"import "kachel/dbus"
import "std/time"

fn quick(call: dbus.Call, answer: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  answer(Ok([dbus.Str("quick")]))
end

fn register(): ()
  dbus.call({bus = dbus.System, service = "org.example.Reg", path = "/org/example/Reg", interface = "org.example.Reg"},
    "Register", [dbus.Str("/org/example/Agent")], fn(r) print("registered") end)
end

pub fn main()
  dbus.serve_on(dbus.System, "/org/example/Agent", {name = "org.example.Agent", methods = [], properties = [], signals = []},
    [{name = "Quick", takes = [], gives = [("answer", "s")], handle = quick}])
  register()
  time.after(3s, fn() register() end)
end
"#;

/// The system bus ends and starts again at its address. A call that the program makes on it after that reaches the
/// registrar of the new bus, and the registrar calls the object back under the program's new unique name.
#[test]
fn a_call_on_the_system_bus_after_a_lost_connection_reaches_the_new_bus() {
    let mut system = PrivateBus::start();
    let (results_tx, results) = mpsc::channel();
    start_registrar(system.address.clone(), results_tx.clone());
    let dir = scratch("system_lost", AGENT_AGAIN);
    let (mut child, _lines) = run_streaming_on(&dir, NO_BUS, &system.address, &[]);
    let first = next_quick(&results, Duration::from_secs(10));
    assert_eq!(first, "quick", "the first registration is answered");
    system.stop();
    system.restart();
    start_registrar(system.address.clone(), results_tx);
    let second = next_quick(&results, Duration::from_secs(15));
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(second, "quick", "the call after the lost connection is answered on the new bus");
}

/// The text of the next answer of `Quick` that the registrar hears within `within`. The registrar also calls `Confirm`,
/// which the program of the lost-connection test does not serve: its error is skipped.
fn next_quick(results: &mpsc::Receiver<(&'static str, String)>, within: Duration) -> String {
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let (tag, text) = results.recv_timeout(left).expect("the registrar hears the answer within the time");
        if tag == "quick" {
            return text;
        }
    }
}

// Holding a descriptor (ADR 0116, #298). The logind of the test is a service on the private bus, which the
// program reaches as the system bus. Its `Inhibit` answers the write end of a pipe and gives the read end to the test: a
// program that holds the descriptor keeps the pipe open, and the test sees EOF on the read end only when every write end
// is closed.

/// The object of the logind mock: the system bus of the test is the private bus.
const LOGIND: &str = r#"{bus = dbus.System, service = "org.freedesktop.login1", path = "/org/freedesktop/login1", interface = "org.freedesktop.login1.Manager"}"#;

/// The helpers of the programs of the hold tests: `inhibit` calls logind's `Inhibit` (a pipe comes back), and `said`
/// prints whether the first value of the answer is held.
const HOLD_PRELUDE: &str = r#"import "kachel/dbus"
import "std/time"

fn inhibit(callback: fn(Result[[dbus.Value], dbus.Error]) -> ()): ()
  dbus.call(LOGIND, "Inhibit", [dbus.Str("sleep"), dbus.Str("kachel"), dbus.Str("test"), dbus.Str("delay")], callback)
end

fn values_or_none(r: Result[[dbus.Value], dbus.Error]): [dbus.Value]
  match r
    Ok(values) => values
    Err(e) => []
  end
end

fn said(values: [dbus.Value]): ()
  if dbus.hold(values[0]) then print("held") else print("not held") end
end
"#;

/// A program of the hold tests: the helpers, then `body`.
fn hold_test_program(body: &str) -> String {
    format!("{}{body}", HOLD_PRELUDE.replace("LOGIND", LOGIND))
}

/// Serves `org.freedesktop.login1` on `bus`. Each `Inhibit` answers the write end of a new pipe, and sends the read end to
/// `readers`; any other method is refused. Ready when this returns.
fn start_logind(bus: &PrivateBus, readers: mpsc::Sender<fs::File>) {
    let address = bus.address.clone();
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("logind connects");
            let owned: (String, u32) = ("org.freedesktop.login1".to_string(), 0);
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &owned,
                )
                .await
                .expect("logind owns its name");
            ready.send(()).expect("the test waits for logind");
            let mut stream = MessageStream::from(&connection);
            while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let Ok(message) = message else { return };
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                let header = message.header();
                if header.member().map(|m| m.to_string()).as_deref() != Some("Inhibit") {
                    connection
                        .reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &"no such method")
                        .await
                        .expect("the error is sent");
                    continue;
                }
                let (read, write) = std::io::pipe().expect("the pipe is made");
                readers.send(fs::File::from(OwnedFd::from(read))).expect("the test takes the read end");
                connection
                    .reply(&header, &zbus::wire::Fd::from(OwnedFd::from(write)))
                    .await
                    .expect("the descriptor is sent");
            }
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("logind is ready within 2 s");
}

/// Reads `file` to its end on a thread, and reports the end: EOF comes when every write end of the pipe is closed.
fn eof_of(file: fs::File) -> mpsc::Receiver<()> {
    let (done, eof) = mpsc::channel();
    thread::spawn(move || {
        let mut file = file;
        let _ = file.read_to_end(&mut Vec::new());
        let _ = done.send(());
    });
    eof
}

/// The line that starts with `prefix`, within `within`: for a program that waits for its timers.
fn line_within(lines: &mpsc::Receiver<String>, prefix: &str, within: Duration) -> String {
    let deadline = Instant::now() + within;
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(line) = lines.recv_timeout(left) else {
            panic!("no line `{prefix}` within {within:?}; the lines were {seen:?}");
        };
        if line.starts_with(prefix) {
            return line;
        }
        seen.push(line);
    }
}

/// The links of the descriptors of the process `pid` that contain `needle` (a file's path, or `pipe:[INODE]`).
fn descriptors_to(pid: u32, needle: &str) -> Vec<String> {
    fs::read_dir(format!("/proc/{pid}/fd"))
        .map(|dir| {
            dir.flatten()
                .filter_map(|entry| fs::read_link(entry.path()).ok())
                .map(|link| link.display().to_string())
                .filter(|link| link.contains(needle))
                .collect()
        })
        .unwrap_or_default()
}

/// The numbers of the descriptors of the process `pid` whose link is `link` exactly.
fn fd_numbers_to(pid: u32, link: &str) -> Vec<String> {
    fs::read_dir(format!("/proc/{pid}/fd"))
        .map(|dir| {
            dir.flatten()
                .filter(|entry| fs::read_link(entry.path()).map(|l| l.display().to_string() == link).unwrap_or(false))
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Holds the descriptor after its callback has ended: no EOF while it is held, and `release` gives EOF while the program runs.
#[test]
fn a_held_descriptor_stays_open_after_its_callback_and_a_release_closes_it() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    start_logind(&bus, readers);
    let program = hold_test_program(
        r#"state kept: [dbus.Value] = []

fn release_kept(): ()
  dbus.release(kept[0])
  print("released")
end

pub fn main()
  inhibit(fn(r)
    kept = values_or_none(r)
    said(kept)
  end)
  time.after(500ms, fn() release_kept() end)
  time.after(8000ms, fn() print("end") end)
end
"#,
    );
    let dir = scratch("hold_held", &program);
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &[]);
    let reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the call");
    let eof = eof_of(reader);
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    assert!(eof.recv_timeout(Duration::from_millis(300)).is_err(), "no EOF while the descriptor is held");
    assert_eq!(line_within(&lines, "released", Duration::from_secs(5)), "released");
    eof.recv_timeout(Duration::from_secs(5)).expect("the release closes the descriptor");
    assert!(child.try_wait().expect("the child is checked").is_none(), "the program still runs at the EOF");
    assert_eq!(line_within(&lines, "end", Duration::from_secs(10)), "end");
    assert!(child.wait().expect("kachel ends").success());
}

/// A descriptor that the callback does not hold is closed when the callback has ended.
#[test]
fn a_descriptor_that_is_not_held_is_closed_when_its_callback_has_ended() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    start_logind(&bus, readers);
    let program = hold_test_program(
        r#"pub fn main()
  inhibit(fn(r) print("answered") end)
  time.after(3000ms, fn() print("end") end)
end
"#,
    );
    let dir = scratch("hold_not_held", &program);
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &[]);
    let reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the call");
    let eof = eof_of(reader);
    assert_eq!(line_within(&lines, "answered", Duration::from_secs(5)), "answered");
    eof.recv_timeout(Duration::from_secs(2)).expect("the callback's end closes the descriptor");
    assert!(child.try_wait().expect("the child is checked").is_none(), "the program still runs at the EOF");
    assert_eq!(line_within(&lines, "end", Duration::from_secs(10)), "end");
    assert!(child.wait().expect("kachel ends").success());
}

/// A second release does nothing, and it does not close another held descriptor of the process.
#[test]
fn a_second_release_does_nothing_and_closes_no_other_descriptor() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    start_logind(&bus, readers);
    let program = hold_test_program(
        r#"state one: [dbus.Value] = []
state two: [dbus.Value] = []

fn release_one(): ()
  dbus.release(one[0])
  dbus.release(one[0])
  print("released one")
end

fn release_two(): ()
  dbus.release(two[0])
  print("released two")
end

pub fn main()
  inhibit(fn(r)
    one = values_or_none(r)
    said(one)
  end)
  inhibit(fn(r)
    two = values_or_none(r)
    said(two)
  end)
  time.after(500ms, fn() release_one() end)
  time.after(2500ms, fn() release_two() end)
  time.after(6000ms, fn() print("end") end)
end
"#,
    );
    let dir = scratch("hold_twice", &program);
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &[]);
    let first = eof_of(taken.recv_timeout(Duration::from_secs(5)).expect("the first call"));
    let second = eof_of(taken.recv_timeout(Duration::from_secs(5)).expect("the second call"));
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    assert_eq!(line_within(&lines, "released one", Duration::from_secs(5)), "released one");
    first.recv_timeout(Duration::from_secs(5)).expect("the release closes the first descriptor");
    assert!(second.recv_timeout(Duration::from_millis(800)).is_err(), "the second release is not the other's");
    assert_eq!(line_within(&lines, "released two", Duration::from_secs(5)), "released two");
    second.recv_timeout(Duration::from_secs(5)).expect("the release closes the second descriptor");
    assert_eq!(line_within(&lines, "end", Duration::from_secs(10)), "end");
    assert!(child.wait().expect("kachel ends").success());
}

/// A hot reload of the edited source closes the held descriptor; the new program runs on, and a release of the old `Fd`
/// kept in a state does nothing (the table of the generation is gone).
#[test]
fn a_hot_reload_closes_the_held_descriptors_and_a_stale_release_does_nothing() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    start_logind(&bus, readers);
    // The reload runs from a surface on: the bar of the program is what the shell watches (ADR 0034).
    let bar = r#"component Bar()
  Text { text = "bar" }
end
"#;
    let shell = r#"import "kachel/shell"
"#;
    let first_body = r#"state kept: [dbus.Value] = []

BAR
pub fn main()
  inhibit(fn(r)
    kept = values_or_none(r)
    said(kept)
  end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
  time.after(20000ms, fn() print("end") end)
end
"#
    .replace("BAR", bar);
    let second_body = r#"state kept: [dbus.Value] = []

fn stale(): ()
  if dbus.hold(kept[0]) then print("held after reload") else print("stale") end
  dbus.release(kept[0])
  print("released after reload")
end

BAR
pub fn main()
  time.after(300ms, fn() stale() end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
  time.after(1500ms, fn() print("end") end)
end
"#
    .replace("BAR", bar);
    let first = format!("{shell}{}{first_body}", hold_test_program(""));
    let second = format!("{shell}{}{second_body}", hold_test_program(""));
    let dir = scratch("hold_reload", &first);
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &["--headless"]);
    let reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the call");
    let eof = eof_of(reader);
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    // The watch of the project starts with the first frame: the edit comes after it (as the reload test does).
    thread::sleep(Duration::from_millis(500));
    fs::write(dir.join("main.kl"), second).expect("the edit is written");
    assert_eq!(line_within(&lines, "stale", Duration::from_secs(5)), "stale");
    eof.recv_timeout(Duration::from_secs(5)).expect("the reload closes the held descriptor");
    assert_eq!(line_within(&lines, "released after reload", Duration::from_secs(5)), "released after reload");
    assert_eq!(line_within(&lines, "end", Duration::from_secs(10)), "end");
    // The shell with its bar runs on after its timers; the test ends it, as the reload test does.
    let _ = child.kill();
    let _ = child.wait();
}

/// A change to compiled code keeps the held descriptor; a release afterwards closes it (ADR 0110).
#[test]
fn a_change_to_compiled_code_keeps_a_held_descriptor_and_a_release_afterwards_closes_it() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    start_logind(&bus, readers);
    let program = format!(
        "import \"kachel/shell\"\n{}{}",
        HOLD_PRELUDE.replace("LOGIND", LOGIND),
        r#"state kept: [dbus.Value] = []

fn release_kept(): ()
  dbus.release(kept[0])
  print("released")
end

component Bar()
  Box {
    id = "release", width = 100px, height = 40px, paint = [Fill(#334155ff)],
    on_click = fn() release_kept() end,
    Text { id = "release_label", text = "release" },
  }
end

pub fn main()
  inhibit(fn(r)
    kept = values_or_none(r)
    said(kept)
  end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
end
"#
    );
    let dir = scratch("hold_change", &program);
    let live = common::live::Live::start_on_buses(&dir, &program, Some("ask"), NO_BUS, &bus.address);
    let reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the call");
    let eof = eof_of(reader);
    live.wait_for(|| live.lines().iter().any(|l| l == "held"), "the callback holds the descriptor");
    live.change_now();
    assert!(eof.recv_timeout(Duration::from_millis(500)).is_err(), "the change to compiled code keeps the descriptor");
    live.click("release");
    eof.recv_timeout(Duration::from_secs(5)).expect("the release afterwards closes the descriptor");
}

/// A held descriptor ends with the process: the program's end closes it (ADR 0116).
#[test]
fn the_end_of_the_process_closes_a_held_descriptor() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    start_logind(&bus, readers);
    let program = hold_test_program(
        r#"state kept: [dbus.Value] = []

pub fn main()
  inhibit(fn(r)
    kept = values_or_none(r)
    said(kept)
  end)
  time.after(1000ms, fn() print("end") end)
end
"#,
    );
    let dir = scratch("hold_end", &program);
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &[]);
    let eof = eof_of(taken.recv_timeout(Duration::from_secs(5)).expect("logind got the call"));
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    assert_eq!(line_within(&lines, "end", Duration::from_secs(10)), "end");
    assert!(child.wait().expect("kachel ends").success());
    eof.recv_timeout(Duration::from_secs(5)).expect("the end of the process closes the descriptor");
}

/// A held descriptor is close-on-exec, so that a child of `std/proc` does not inherit it (ADR 0116).
#[test]
fn a_held_descriptor_is_close_on_exec() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    start_logind(&bus, readers);
    let program = hold_test_program(
        r#"state kept: [dbus.Value] = []

pub fn main()
  inhibit(fn(r)
    kept = values_or_none(r)
    said(kept)
  end)
  time.after(3000ms, fn() print("end") end)
end
"#,
    );
    let dir = scratch("hold_cloexec", &program);
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &[]);
    let reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the call");
    let link = fs::read_link(format!("/proc/self/fd/{}", reader.as_raw_fd()))
        .expect("the read end's link")
        .display()
        .to_string();
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    let numbers = fd_numbers_to(child.id(), &link);
    assert_eq!(numbers.len(), 1, "the held descriptor is in the process: {numbers:?}");
    let info = fs::read_to_string(format!("/proc/{}/fdinfo/{}", child.id(), numbers[0])).expect("the fdinfo is read");
    let flags = info
        .lines()
        .find_map(|line| line.strip_prefix("flags:"))
        .and_then(|octal| u32::from_str_radix(octal.trim(), 8).ok())
        .expect("the flags are read");
    assert_ne!(flags & 0o2000000, 0, "the held descriptor has O_CLOEXEC: flags {flags:o}");
    assert_eq!(line_within(&lines, "end", Duration::from_secs(10)), "end");
    assert!(child.wait().expect("kachel ends").success());
}

// The lock before a suspend (#313, ADR 0118, `examples/bar/sleep/sleep.kl`) on a private bus. The program is the real packages
// `sleep`, `session` and `settings` of `examples/bar`, copied in by `include_str!` (never a second version). The logind of the
// test answers `Inhibit` with a pipe, `GetSession`, `Properties.Get` of `LockedHint`, and it sends the signals of logind from
// its own connection, which owns the name. `kachel lock` must not run: the fake niri logs the spawn, the directory of the
// program holds a stub `kachel` that is the only thing on PATH, and NIRI_SOCKET is removed.

const LOGIND_MANAGER: &str = "/org/freedesktop/login1";
const LOGIND_SESSION: &str = "/org/freedesktop/login1/session/_32";

/// The packages of the program, as `examples/bar` has them.
const SLEEP_PACKAGE: &str = include_str!("../../../examples/bar/sleep/sleep.kl");
const SESSION_PACKAGE: &str = include_str!("../../../examples/bar/session/session.kl");
const SETTINGS_PACKAGE: &str = include_str!("../../../examples/bar/settings/settings.kl");

/// The outputs of the fake niri: a bar is shown on each of them.
const SLEEP_NIRI: &str = r#"{"outputs": {"DP-1": {"name": "DP-1", "make": "Acme", "model": "One", "modes": [], "current_mode": null, "is_custom_mode": false, "vrr_supported": false, "vrr_enabled": false, "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}}}, "workspaces": [], "windows": [], "events": []}"#;

/// The program with its edition: a reload is an edit of the file, and the edition says which run printed a line.
fn sleep_main(edition: u32) -> String {
    format!(
        r#"import "kachel/shell"
import "session"
import "settings"
import "sleep"

component Bar()
  Text {{ text = "bar" }}
end

pub fn main()
  print("started {edition}")
  settings.read()
  session.start()
  sleep.start()
  shell.each_output(fn(o) shell.bar({{output = o.name, anchor = Top, height = 40px}}, Bar {{}}) end)
end
"#
    )
}

/// A directory for a program of the sleep tests, with the packages, the setting on, the fake niri and the stub `kachel`.
fn sleep_program(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dbus_sleep_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for sub in ["sleep", "session", "settings", "config/kachel-bar", "stub"] {
        fs::create_dir_all(dir.join(sub)).expect("the directory is made");
    }
    fs::write(dir.join("sleep/sleep.kl"), SLEEP_PACKAGE).expect("the package is written");
    fs::write(dir.join("session/session.kl"), SESSION_PACKAGE).expect("the package is written");
    fs::write(dir.join("settings/settings.kl"), SETTINGS_PACKAGE).expect("the package is written");
    fs::write(dir.join("config/kachel-bar/settings.json"), "{\n  \"lock_before_suspend\": true\n}\n")
        .expect("the setting is written");
    fs::write(dir.join("niri.json"), SLEEP_NIRI).expect("the fake niri is written");
    // A `kachel` on PATH that writes its arguments to a file: a spawn that gets past the fake would show there.
    let stub = dir.join("stub/kachel");
    fs::write(&stub, format!("#!/bin/sh\necho \"$@\" >> {}\n", dir.join("stub-ran.txt").display())).expect("the stub");
    fs::set_permissions(&stub, <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755))
        .expect("the stub is executable");
    write_sleep_main(&dir, 1);
    dir
}

/// Writes the program of edition `edition`: an edit of the file that the run reloads.
fn write_sleep_main(dir: &Path, edition: u32) {
    fs::write(dir.join("main.kl"), sleep_main(edition)).expect("the program is written");
}

/// Runs the program of `dir` on `bus` (the session and the system bus of the test), with the fake niri and its log.
fn run_sleep(dir: &Path, bus: &str) -> (Running, mpsc::Receiver<String>) {
    let errors = fs::File::create(dir.join("stderr.txt")).expect("the stderr file is made");
    let mut child = common::kachel()
        .args([
            "run",
            "--real",
            "dbus",
            "--headless",
            "--fake",
            "niri=niri.json",
            "--fake-log",
            "actions.jsonl",
            "main.kl",
        ])
        .env("DBUS_SESSION_BUS_ADDRESS", bus)
        .env("DBUS_SYSTEM_BUS_ADDRESS", bus)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("PATH", dir.join("stub"))
        .current_dir(dir)
        .stdout(std::process::Stdio::piped())
        .stderr(errors)
        .spawn()
        .expect("kachel runs");
    let stdout = child.stdout.take().expect("the stdout is piped");
    let (lines_tx, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in std::io::BufRead::lines(std::io::BufReader::new(stdout)).map_while(Result::ok) {
            if lines_tx.send(line).is_err() {
                return;
            }
        }
    });
    (Running(child), lines)
}

/// The lines of the fake niri log that start with `prefix`.
fn niri_lines(dir: &Path, prefix: &str) -> Vec<String> {
    fs::read_to_string(dir.join("actions.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|line| line.starts_with(prefix))
        .map(str::to_string)
        .collect()
}

/// Waits, for at most 5 s on the real clock, until `condition` holds; `what` names the thing waited for.
fn within_5s(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "{what} did not happen within 5 s");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Serves logind on `bus` for the sleep tests: the Manager (`GetSession`, `Inhibit`) and the session's `LockedHint` (read
/// through `Properties.Get`). `Inhibit` answers the write end of a pipe, whose read end goes to `readers`; while `refuse` is
/// set it answers `OperationInProgress`. The connection of the service comes back, so that the test sends the signals of
/// logind from the connection that owns the name. Ready when this returns.
fn start_sleep_logind(
    bus: &PrivateBus,
    readers: mpsc::Sender<fs::File>,
    locked: Arc<AtomicBool>,
    refuse: Arc<AtomicBool>,
) -> Connection {
    let address = bus.address.clone();
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("logind connects");
            let owned: (String, u32) = ("org.freedesktop.login1".to_string(), 0);
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &owned,
                )
                .await
                .expect("logind owns its name");
            ready.send(connection.clone()).expect("the test waits for logind");
            let mut stream = MessageStream::from(&connection);
            while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let Ok(message) = message else { return };
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                let header = message.header();
                let interface = header.interface().map(|i| i.to_string()).unwrap_or_default();
                let member = header.member().map(|m| m.to_string()).unwrap_or_default();
                match (interface.as_str(), member.as_str()) {
                    ("org.freedesktop.login1.Manager", "GetSession") => {
                        let path = zbus::ObjectPath::try_from(LOGIND_SESSION).expect("a path");
                        connection.reply(&header, &path).await.expect("the session is answered");
                    }
                    ("org.freedesktop.login1.Manager", "Inhibit") if refuse.load(Ordering::SeqCst) => {
                        connection
                            .reply_error(&header, "org.freedesktop.login1.OperationInProgress", &"a suspend is running")
                            .await
                            .expect("the error is sent");
                    }
                    ("org.freedesktop.login1.Manager", "Inhibit") => {
                        let (read, write) = std::io::pipe().expect("the pipe is made");
                        readers.send(fs::File::from(OwnedFd::from(read))).expect("the test takes the read end");
                        connection
                            .reply(&header, &zbus::wire::Fd::from(OwnedFd::from(write)))
                            .await
                            .expect("the descriptor is sent");
                    }
                    ("org.freedesktop.DBus.Properties", "Get") => {
                        let (_, name): (String, String) = message.body().deserialize().expect("Get takes (s, s)");
                        if name == "LockedHint" {
                            let value = zbus::Variant::from(locked.load(Ordering::SeqCst));
                            connection.reply(&header, &value).await.expect("LockedHint is answered");
                        } else {
                            connection
                                .reply_error(&header, "org.freedesktop.DBus.Error.UnknownProperty", &"no such property")
                                .await
                                .expect("the error is sent");
                        }
                    }
                    _ => {
                        connection
                            .reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &"no such method")
                            .await
                            .expect("the error is sent");
                    }
                }
            }
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("logind is ready within 2 s")
}

/// Sends `PrepareForSleep(going)` of logind from its connection.
fn prepare_for_sleep(logind: &Connection, going: bool) {
    zbus::block_on(logind.emit_signal(
        None::<&str>,
        LOGIND_MANAGER,
        "org.freedesktop.login1.Manager",
        "PrepareForSleep",
        &(going,),
    ))
    .expect("the signal is sent");
}

/// Sends the change of `LockedHint` of the session as `PropertiesChanged`, with its new value.
fn locked_hint_changed(logind: &Connection, locked: bool) {
    let changed: std::collections::HashMap<&str, zbus::Variant> =
        std::collections::HashMap::from([("LockedHint", zbus::Variant::from(locked))]);
    zbus::block_on(logind.emit_signal(
        None::<&str>,
        LOGIND_SESSION,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        &("org.freedesktop.login1.Session", changed, Vec::<&str>::new()),
    ))
    .expect("the change is sent");
}

/// Serves `org.freedesktop.Notifications` on `bus`: each summary and body of a notification goes to the returned channel,
/// and the program's notifications are answered. Ready when this returns.
fn start_notifications(bus: &PrivateBus) -> mpsc::Receiver<(String, String)> {
    let address = bus.address.clone();
    let (sent, notes) = mpsc::channel();
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("the notifications connect");
            let owned: (String, u32) = ("org.freedesktop.Notifications".to_string(), 0);
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &owned,
                )
                .await
                .expect("the notifications own their name");
            ready.send(()).expect("the test waits for the notifications");
            let mut stream = MessageStream::from(&connection);
            while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let Ok(message) = message else { return };
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                let header = message.header();
                if header.member().map(|m| m.to_string()).as_deref() != Some("Notify") {
                    continue;
                }
                type Notify = (
                    String,
                    u32,
                    String,
                    String,
                    String,
                    Vec<String>,
                    std::collections::HashMap<String, zbus::OwnedVariant>,
                    i32,
                );
                let (_, _, _, summary, body, _, _, _): Notify =
                    message.body().deserialize().expect("Notify has its eight arguments");
                sent.send((summary, body)).expect("the test takes the notification");
                connection.reply(&header, &1u32).await.expect("the notification is answered");
            }
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("the notifications are ready within 2 s");
    notes
}

/// The order of a suspend (#313): the Inhibit, the lock on `PrepareForSleep(true)`, the release when the session is locked, and
/// the delay taken again after the wake-up.
#[test]
fn a_suspend_locks_the_session_first_and_the_delay_is_taken_again_after_the_wake_up() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    let locked = Arc::new(AtomicBool::new(false));
    let logind = start_sleep_logind(&bus, readers, locked.clone(), Arc::new(AtomicBool::new(false)));
    let _notes = start_notifications(&bus);
    let dir = sleep_program("order");
    let (mut child, lines) = run_sleep(&dir, &bus.address);
    let first = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the first Inhibit");
    let first_eof = eof_of(first);
    assert_eq!(line_within(&lines, "started 1", Duration::from_secs(5)), "started 1");
    // Asleep: the lock is spawned, and the delay is still held (its pipe has no end of file).
    prepare_for_sleep(&logind, true);
    within_5s("the lock is spawned", || !niri_lines(&dir, "{\"Spawn\"").is_empty());
    assert!(first_eof.try_recv().is_err(), "the delay is held until the session is locked");
    assert_eq!(niri_lines(&dir, "{\"Spawn\"").len(), 1, "one lock");
    assert!(niri_lines(&dir, "{\"Spawn\"")[0].contains("\"kachel\",\"lock\""), "the spawn is `kachel lock`");
    // The session is locked: the delay is released, and the pipe ends.
    locked.store(true, Ordering::SeqCst);
    locked_hint_changed(&logind, true);
    first_eof.recv_timeout(Duration::from_secs(5)).expect("the lock releases the delay");
    // The wake-up takes the delay again, and no second lock is spawned.
    prepare_for_sleep(&logind, false);
    let second = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the second Inhibit after the wake-up");
    let _second_eof = eof_of(second);
    assert_eq!(niri_lines(&dir, "{\"Spawn\"").len(), 1, "still one lock");
    assert!(!dir.join("stub-ran.txt").exists(), "the stub `kachel` never ran");
    let _ = child.kill();
    let _ = child.wait();
}

/// An edit of the program reloads it: the delay of the old run ends (its pipe gets its end of file), and the new run takes
/// a delay of its own at once (#313, ADR 0116: a reload closes the held descriptors).
#[test]
fn an_edit_that_reloads_the_program_closes_the_delay_and_the_new_run_takes_one() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    let _logind = start_sleep_logind(&bus, readers, Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let dir = sleep_program("reload");
    let (mut child, lines) = run_sleep(&dir, &bus.address);
    let first = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the first Inhibit");
    let first_eof = eof_of(first);
    assert_eq!(line_within(&lines, "started 1", Duration::from_secs(5)), "started 1");
    // The watch of the project starts with the first frame: the edit comes after it (as the other reload tests do).
    thread::sleep(Duration::from_millis(500));
    write_sleep_main(&dir, 2);
    first_eof.recv_timeout(Duration::from_secs(5)).expect("the reload closes the delay of the old run");
    assert_eq!(line_within(&lines, "started 2", Duration::from_secs(5)), "started 2");
    let _second = taken.recv_timeout(Duration::from_secs(5)).expect("the new run takes a delay of its own");
    assert_eq!(niri_lines(&dir, "{\"Spawn\"").len(), 0, "no suspend is announced, so no lock");
    let _ = child.kill();
    let _ = child.wait();
}

/// A reload between the announcement and the wake-up: the new run's Inhibit is refused with `OperationInProgress` (a suspend is
/// running). That is one line of the log, and no notification. After the wake-up the delay is taken again, and no notification
/// tells the refusal.
#[test]
fn a_reload_during_a_suspend_is_refused_once_quietly_and_takes_the_delay_after_the_wake_up() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    let locked = Arc::new(AtomicBool::new(false));
    let refuse = Arc::new(AtomicBool::new(false));
    let logind = start_sleep_logind(&bus, readers, locked.clone(), refuse.clone());
    let notes = start_notifications(&bus);
    let dir = sleep_program("refused");
    let (mut child, lines) = run_sleep(&dir, &bus.address);
    let first = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the first Inhibit");
    let first_eof = eof_of(first);
    assert_eq!(line_within(&lines, "started 1", Duration::from_secs(5)), "started 1");
    prepare_for_sleep(&logind, true);
    within_5s("the lock is spawned", || !niri_lines(&dir, "{\"Spawn\"").is_empty());
    // The suspend is running: the next Inhibit is refused, and the edit reloads the program.
    refuse.store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(500));
    write_sleep_main(&dir, 2);
    first_eof.recv_timeout(Duration::from_secs(5)).expect("the reload closes the delay of the old run");
    assert_eq!(line_within(&lines, "started 2", Duration::from_secs(5)), "started 2");
    assert!(
        line_within(&lines, "sleep: no delay before a suspend", Duration::from_secs(5))
            .contains("a suspend is running"),
        "the refusal is one line of the log"
    );
    // The session is locked before the wake-up, and the wake-up takes the delay again.
    refuse.store(false, Ordering::SeqCst);
    locked.store(true, Ordering::SeqCst);
    locked_hint_changed(&logind, true);
    prepare_for_sleep(&logind, false);
    let _second = taken.recv_timeout(Duration::from_secs(5)).expect("the wake-up takes the delay again");
    // Nothing was notified: a notification would have come on the bus before the Inhibit of the wake-up.
    assert!(
        notes.recv_timeout(Duration::from_millis(300)).is_err(),
        "no notification tells the refusal or the wake-up"
    );
    let _ = child.kill();
    let _ = child.wait();
}

// The switches of `kachel/power` (#319): the lid and the power key are blocked with logind's `Inhibit` (`handle-lid-switch`
// or `handle-power-key`, who `Kachel`, mode `block`), and the block is the descriptor that the program holds (ADR 0116).

/// The logind of the switch tests: as `start_logind`, and each `Inhibit` sends its `what`, `who` and `mode` to `asked`.
fn start_switch_logind(
    bus: &PrivateBus,
    readers: mpsc::Sender<fs::File>,
    asked: mpsc::Sender<(String, String, String)>,
) {
    let address = bus.address.clone();
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("logind connects");
            let owned: (String, u32) = ("org.freedesktop.login1".to_string(), 0);
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &owned,
                )
                .await
                .expect("logind owns its name");
            ready.send(()).expect("the test waits for logind");
            let mut stream = MessageStream::from(&connection);
            while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let Ok(message) = message else { return };
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                let header = message.header();
                if header.member().map(|m| m.to_string()).as_deref() != Some("Inhibit") {
                    connection
                        .reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &"no such method")
                        .await
                        .expect("the error is sent");
                    continue;
                }
                let (what, who, _why, mode): (String, String, String, String) =
                    message.body().deserialize().expect("Inhibit has four strings");
                asked.send((what, who, mode)).expect("the test takes the arguments");
                let (read, write) = std::io::pipe().expect("the pipe is made");
                readers.send(fs::File::from(OwnedFd::from(read))).expect("the test takes the read end");
                connection
                    .reply(&header, &zbus::wire::Fd::from(OwnedFd::from(write)))
                    .await
                    .expect("the descriptor is sent");
            }
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("logind is ready within 2 s");
}

/// The shell and the helpers of the switch tests: `said` prints whether the lid block is held, `give` gives it back.
const SWITCH_PRELUDE: &str = r#"import "kachel/power"
import "kachel/shell"
import "std/time"

component Bar()
  Text { text = "bar" }
end

fn said(): ()
  if power.taken(power.Lid) then print("held") else print("not held") end
end

fn give(): ()
  power.give_back(power.Lid)
  print("given back")
end

"#;

/// The block of the lid begins with `take` and ends with `give_back`: logind is asked for `handle-lid-switch` with mode `block`,
/// its descriptor is held while the block is wanted, and the descriptor closes at the give_back.
#[test]
fn a_take_holds_the_lid_block_under_logind_name_and_a_give_back_closes_it() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    let (asked_tx, asked) = mpsc::channel();
    start_switch_logind(&bus, readers, asked_tx);
    let program = format!(
        "{SWITCH_PRELUDE}{}",
        r#"pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
  power.start()
  power.take(power.Lid)
  time.after(500ms, fn() said() end)
  time.after(1500ms, fn() give() end)
  time.after(3000ms, fn() print("end") end)
end
"#
    );
    let dir = scratch("switch_take", &program);
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &["--headless"]);
    let reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the call");
    let (what, who, mode) = asked.recv_timeout(Duration::from_secs(5)).expect("logind got the arguments");
    assert_eq!((what.as_str(), who.as_str(), mode.as_str()), ("handle-lid-switch", "Kachel", "block"));
    let eof = eof_of(reader);
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    assert!(eof.recv_timeout(Duration::from_millis(300)).is_err(), "no EOF while the block is held");
    assert_eq!(line_within(&lines, "given back", Duration::from_secs(5)), "given back");
    eof.recv_timeout(Duration::from_secs(5)).expect("the give_back closes the descriptor");
    assert_eq!(line_within(&lines, "end", Duration::from_secs(10)), "end");
    let _ = child.kill();
    let _ = child.wait();
}

/// The block ends with the process, also when it is killed (SIGKILL): the kernel closes the descriptor, and logind's rule holds again.
#[test]
fn a_block_ends_when_the_process_is_killed() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    let (asked_tx, _asked) = mpsc::channel();
    start_switch_logind(&bus, readers, asked_tx);
    let program = format!(
        "{SWITCH_PRELUDE}{}",
        r#"pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
  power.start()
  power.take(power.Lid)
  time.after(500ms, fn() said() end)
  time.after(20000ms, fn() print("end") end)
end
"#
    );
    let dir = scratch("switch_killed", &program);
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &["--headless"]);
    let reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the call");
    let eof = eof_of(reader);
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    assert!(eof.recv_timeout(Duration::from_millis(300)).is_err(), "no EOF while the block is held");
    child.kill().expect("kachel is killed");
    let _ = child.wait();
    eof.recv_timeout(Duration::from_secs(5)).expect("the end of the process closes the descriptor");
}

/// A hot reload closes the block of the old run; the new run takes the block anew, once: logind is asked a second time, and
/// nothing else is asked while the new run holds its block.
#[test]
fn a_reload_takes_the_block_anew_and_the_old_one_is_closed() {
    let bus = PrivateBus::start();
    let (readers, taken) = mpsc::channel();
    let (asked_tx, asked) = mpsc::channel();
    start_switch_logind(&bus, readers, asked_tx);
    let body = |after: &str| {
        format!(
            "{SWITCH_PRELUDE}{}",
            r#"pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
  power.start()
  power.take(power.Lid)
  time.after(500ms, fn() said() end)
  time.after(AFTERms, fn() print("end") end)
end
"#
            .replace("AFTER", after)
        )
    };
    let dir = scratch("switch_reload", &body("20000"));
    let (mut child, lines) = run_streaming_on(&dir, NO_BUS, &bus.address, &["--headless"]);
    let first_reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the first call");
    asked.recv_timeout(Duration::from_secs(5)).expect("logind got the first arguments");
    let first_eof = eof_of(first_reader);
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    // The watch of the project starts with the first frame: the edit comes after it (as the reload test does).
    thread::sleep(Duration::from_millis(500));
    fs::write(dir.join("main.kl"), body("1500")).expect("the edit is written");
    first_eof.recv_timeout(Duration::from_secs(5)).expect("the reload closes the block of the old run");
    let (what, _, _) = asked.recv_timeout(Duration::from_secs(5)).expect("the new run asks logind");
    assert_eq!(what, "handle-lid-switch");
    let second_reader = taken.recv_timeout(Duration::from_secs(5)).expect("logind got the second call");
    let second_eof = eof_of(second_reader);
    assert_eq!(line_within(&lines, "held", Duration::from_secs(5)), "held");
    assert!(second_eof.recv_timeout(Duration::from_millis(300)).is_err(), "the new block is held");
    assert!(asked.recv_timeout(Duration::from_millis(300)).is_err(), "logind is not asked a third time");
    assert_eq!(line_within(&lines, "end", Duration::from_secs(10)), "end");
    let _ = child.kill();
    let _ = child.wait();
}
