//! The LockedHint of the logind session (ADR 0117, #307): `SetLockedHint` on the session of the caller, so that logind shows
//! the session as locked. A lock never waits for it and never ends because of it: every failure changes nothing of the lock.
//! With `KACHEL_LOCK_LOG=1` a failure prints one line on stderr (`lock: LockedHint: REASON`).

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use zbus::Connection;

/// The session of the caller: logind picks it for the `auto` path.
const SESSION: &str = "/org/freedesktop/login1/session/auto";
/// The longest `finish` waits for the last value to be sent.
const LIMIT: Duration = Duration::from_secs(1);

/// The hint of one lock: a thread that sends its values to logind in their order. `set` never waits.
pub struct LockedHint {
    sender: Sender<bool>,
    done: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl LockedHint {
    /// The hint on the bus at `address`. The bus is connected at the first `set`; nothing is sent before it.
    pub fn start(address: String) -> LockedHint {
        let (sender, values) = mpsc::channel::<bool>();
        let (finished, done) = mpsc::channel::<()>();
        let thread = thread::Builder::new().name("locked-hint".to_string()).spawn(move || {
            let log = std::env::var_os("KACHEL_LOCK_LOG").is_some_and(|value| value == "1");
            zbus::block_on(async {
                let mut connection = None;
                for value in values {
                    if let Err(reason) = send(&address, &mut connection, value).await {
                        if log {
                            eprintln!("lock: LockedHint: {reason}");
                        }
                    }
                }
            });
            let _ = finished.send(());
        });
        // Without a thread the channel of `done` is closed at once, and `finish` returns at once.
        match thread {
            Ok(thread) => LockedHint { sender, done, thread: Some(thread) },
            Err(_) => LockedHint { sender, done, thread: None },
        }
    }

    /// Sends `value` (true: locked, false: unlocked) after the values before it.
    pub fn set(&self, value: bool) {
        let _ = self.sender.send(value);
    }

    /// Ends the hint: the values sent so far are delivered when they arrive within one second. A bus that does not answer
    /// is left behind; the thread ends with the process.
    pub fn finish(mut self) {
        drop(self.sender);
        match self.done.recv_timeout(LIMIT) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Sends one value as `SetLockedHint` of the session. The connection is made by the first value that needs it.
async fn send(address: &str, connection: &mut Option<Connection>, value: bool) -> Result<(), String> {
    if connection.is_none() {
        let made = zbus::connection::Builder::address(address)
            .build()
            .await
            .map_err(|e| format!("no bus at `{address}`: {e}"))?;
        *connection = Some(made);
    }
    let Some(connection) = connection.as_ref() else {
        return Err("no connection".to_string());
    };
    connection
        .call_method(
            Some("org.freedesktop.login1"),
            SESSION,
            Some("org.freedesktop.login1.Session"),
            "SetLockedHint",
            &(value,),
        )
        .await
        .map(|_| ())
        .map_err(|e| format!("SetLockedHint({value}) failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Without a bus nothing hangs: the values are sent to a socket that does not exist, and `finish` returns in time.
    #[test]
    fn finish_returns_in_time_without_a_bus() {
        let started = Instant::now();
        let hint = LockedHint::start("unix:path=/nonexistent/kachel-hint-test-no-bus".to_string());
        hint.set(true);
        hint.set(false);
        hint.finish();
        assert!(started.elapsed() < Duration::from_millis(1500), "finish took {:?}", started.elapsed());
    }

    /// A hint that is never given a value ends at once.
    #[test]
    fn a_hint_without_values_finishes_at_once() {
        let started = Instant::now();
        LockedHint::start("unix:path=/nonexistent/kachel-hint-test-idle".to_string()).finish();
        assert!(started.elapsed() < Duration::from_millis(1500));
    }
}
