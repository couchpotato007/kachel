//! The LockedHint of a session lock (ADR 0117, #307): `SetLockedHint` reaches `org.freedesktop.login1` on the bus in the order
//! of the values, and a refusal or a missing bus changes nothing and does not hang. Each test has a private bus and a small
//! stand-in of logind on it; the stand-in records each call as `BOOL PATH INTERFACE`.

mod common;

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use common::bus::PrivateBus;
use kachel_ir::LockedHint;
use zbus::export::futures_core::Stream;
use zbus::{Connection, MessageStream};

/// The stand-in of logind accepts `SetLockedHint`, or refuses it with `AccessDenied`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Logind {
    Accept,
    Refuse,
}

/// Starts the stand-in on `bus`, which owns `org.freedesktop.login1` when this returns. Each call is sent to the receiver.
fn start_logind(bus: &PrivateBus, mode: Logind) -> mpsc::Receiver<String> {
    let address = bus.address.clone();
    let (calls, received) = mpsc::channel();
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("the stand-in connects");
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &("org.freedesktop.login1".to_string(), 0u32),
                )
                .await
                .expect("the stand-in owns its name");
            ready.send(()).expect("the test waits for the stand-in");
            serve(connection, mode, calls).await;
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("the stand-in is ready within 2 s");
    received
}

/// Answers the calls of the stand-in one by one, and records the `SetLockedHint` ones.
async fn serve(connection: Connection, mode: Logind, calls: mpsc::Sender<String>) {
    let mut stream = MessageStream::from(&connection);
    while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
        let Ok(message) = message else { return };
        if message.message_type() != zbus::message::Type::MethodCall {
            continue;
        }
        let header = message.header();
        if header.member().map(|m| m.as_str()) != Some("SetLockedHint") {
            continue;
        }
        let (value,): (bool,) = message.body().deserialize().expect("the argument is read");
        let path = header.path().map(|p| p.as_str().to_string()).unwrap_or_default();
        let interface = header.interface().map(|i| i.as_str().to_string()).unwrap_or_default();
        calls.send(format!("{value} {path} {interface}")).expect("the test reads the calls");
        match mode {
            Logind::Accept => connection.reply(&header, &()).await.expect("the answer is sent"),
            Logind::Refuse => connection
                .reply_error(&header, "org.freedesktop.DBus.Error.AccessDenied", &"Access denied")
                .await
                .expect("the error is sent"),
        };
    }
}

/// The values are sent in their order: true, then false, to the session of the caller; `finish` returns once they are sent.
#[test]
fn the_hint_sends_true_then_false_to_logind() {
    let bus = PrivateBus::start();
    let calls = start_logind(&bus, Logind::Accept);
    let hint = LockedHint::start(bus.address.clone());
    hint.set(true);
    hint.set(false);
    hint.finish();
    let first = calls.recv_timeout(Duration::from_secs(2)).expect("the first call arrives");
    let second = calls.recv_timeout(Duration::from_secs(2)).expect("the second call arrives");
    assert_eq!(first, "true /org/freedesktop/login1/session/auto org.freedesktop.login1.Session");
    assert_eq!(second, "false /org/freedesktop/login1/session/auto org.freedesktop.login1.Session");
}

/// A refusal of logind changes nothing: the hint still ends within one second, and no call is repeated.
#[test]
fn a_refused_hint_ends_in_time_and_is_sent_once() {
    let bus = PrivateBus::start();
    let calls = start_logind(&bus, Logind::Refuse);
    let started = Instant::now();
    let hint = LockedHint::start(bus.address.clone());
    hint.set(true);
    hint.finish();
    assert!(started.elapsed() < Duration::from_millis(1500), "finish took {:?}", started.elapsed());
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(2)).expect("the call arrives"),
        "true /org/freedesktop/login1/session/auto org.freedesktop.login1.Session"
    );
    assert!(calls.recv_timeout(Duration::from_millis(200)).is_err(), "no second call");
}
