//! The agent of `kachel/polkit` (#351) on the private bus (ADR 0102, point 7). A stand-in polkit owns
//! `org.freedesktop.PolicyKit1` on the private bus. It serves the authority (`RegisterAuthenticationAgent`,
//! `UnregisterAuthenticationAgent`, the property `BackendName`), and it asks the registered agent for a password as polkit
//! does (`BeginAuthentication`, `CancelAuthentication`). The helper of polkit is a stand-in, named by `KACHEL_POLKIT_HELPER`:
//! either a program (it gets the user as its argument, the cookie as its first stdin line, and prompts as polkit's helper
//! does), or a unix socket (the user and the cookie as lines, then the same prompts). Each scenario runs with both (`Mode`).
//! The test drives the stand-in through `org.kachel.Test`, and the program runs on a fake clock with a dialog of buttons.
//!
//! Passwords are made up: `made-up-polkit-7Q` (right) and `made-up-polkit-wrong-1` (wrong).

mod common;

use std::collections::HashMap;
use std::future::poll_fn;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::bus::PrivateBus;
use common::live::Live;
use serde_json::json;
use zbus::export::futures_core::Stream;
use zbus::{Connection, MessageStream, Variant as Value};
use zbus::{OwnedObjectPath, OwnedVariant};

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_IF: &str = "org.freedesktop.PolicyKit1.Authority";
const AGENT: &str = "/org/kachel/polkit/agent";
const AGENT_IF: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
const PROPS_IF: &str = "org.freedesktop.DBus.Properties";
const TEST: &str = "/org/kachel/Test";
const TEST_IF: &str = "org.kachel.Test";
const RIGHT: &str = "made-up-polkit-7Q";
const WRONG: &str = "made-up-polkit-wrong-1";
const LOGIND_USER: &str = "/org/freedesktop/login1/user/self";
const LOGIND_SESSION: &str = "9";
const CANCELLED: &str = "org.freedesktop.PolicyKit1.Error.Cancelled";
const FAILED: &str = "org.freedesktop.PolicyKit1.Error.Failed";

/// What the stand-in has seen: its registrations and the agent, the answers of the agent, and the cancels it sent.
#[derive(Default)]
struct Polkit {
    /// The unique name of the stand-in: the test calls `org.kachel.Test` on it.
    own: String,
    /// The unique name that sent each `RegisterAuthenticationAgent`, in order (a refused one too).
    registrations: Vec<String>,
    /// How many `UnregisterAuthenticationAgent` calls came.
    unregistrations: usize,
    /// The session id of each `RegisterAuthenticationAgent`'s subject, in order.
    sessions: Vec<String>,
    /// The unique name of the agent that is registered now.
    agent: Option<String>,
    /// The registrations that are refused (another agent of the session), by the next ones.
    refuse_next: usize,
    /// Each answer of the agent to a `BeginAuthentication`, in order: `<cookie> ok` or `<cookie> err <name>`.
    begun: Vec<String>,
    /// The cookies that the stand-in has cancelled with `CancelAuthentication`, in order.
    cancels: Vec<String>,
    /// The user ids that polkit names in a `BeginAuthentication` (in polkit's order); none means the own user only.
    identities: Vec<u32>,
}

type Shared = Arc<Mutex<Polkit>>;

fn serve_polkit(address: String, shared: Shared) {
    let (ready, started) = mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("polkit connects");
            connection.request_name(POLKIT).await.expect("polkit owns its name");
            // The stand-in is logind too, for the session of the user (its `Display`).
            connection.request_name("org.freedesktop.login1").await.expect("logind's name is the stand-in's");
            shared.lock().expect("the state is free").own =
                connection.unique_name().map(|n| n.to_string()).unwrap_or_default();
            ready.send(()).expect("the test waits for polkit");
            let mut stream = MessageStream::from(&connection);
            while let Some(Ok(message)) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                handle(&connection, &shared, message).await;
            }
        });
    });
    started.recv_timeout(Duration::from_secs(5)).expect("polkit is ready within 5 s");
}

async fn handle(connection: &Connection, shared: &Shared, message: zbus::Message) {
    let header = message.header();
    let interface = header.interface().map(|i| i.to_string()).unwrap_or_default();
    let member = header.member().map(|m| m.to_string()).unwrap_or_default();
    let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
    match (interface.as_str(), member.as_str()) {
        (AUTHORITY_IF, "RegisterAuthenticationAgent") => {
            // The subject (`unix-session` with its dictionary), the locale and the object path of the agent.
            let body = message.body();
            let (subject, _locale, _path): ((String, HashMap<String, OwnedVariant>), String, OwnedObjectPath) =
                body.deserialize().expect("the registration has a subject, a locale and a path");
            let session =
                subject.1.get("session-id").and_then(|v| String::try_from(v.clone()).ok()).unwrap_or_default();
            let refused = {
                let mut p = shared.lock().expect("the state is free");
                p.registrations.push(sender.clone());
                p.sessions.push(session);
                if p.refuse_next > 0 {
                    p.refuse_next -= 1;
                    true
                } else if p.agent.as_ref().is_some_and(|a| *a != sender) {
                    true
                } else {
                    p.agent = Some(sender);
                    false
                }
            };
            if refused {
                connection
                    .reply_error(
                        &header,
                        "org.freedesktop.PolicyKit1.Error.Failed",
                        &"An authentication agent already exists for the given subject",
                    )
                    .await
                    .expect("the refusal is answered");
            } else {
                connection.reply(&header, &()).await.expect("the registration is answered");
            }
        }
        (AUTHORITY_IF, "UnregisterAuthenticationAgent") => {
            {
                let mut p = shared.lock().expect("the state is free");
                p.unregistrations += 1;
                if p.agent.as_deref() == Some(sender.as_str()) {
                    p.agent = None;
                }
            }
            connection.reply(&header, &()).await.expect("Unregister is answered");
        }
        (PROPS_IF, "Get") => {
            // logind's `Display` of the user is the session id and its path; polkit's `BackendName` is a string.
            // `Get` answers with a variant (signature `v`).
            let inner = if header.path().is_some_and(|p| p.as_str() == LOGIND_USER) {
                let session = OwnedObjectPath::try_from("/org/freedesktop/login1/session/_39").expect("a path");
                Value::new((LOGIND_SESSION.to_string(), session))
            } else {
                Value::from("polkit-stand-in")
            };
            let value = Value::Variant(Box::new(inner));
            connection.reply(&header, &value).await.expect("Get is answered");
        }
        (TEST_IF, "Begin") => {
            let cookie: String = message.body().deserialize::<(String,)>().expect("a cookie").0;
            let agent = shared.lock().expect("the state is free").agent.clone();
            let own = connection.clone();
            let shared = shared.clone();
            // The agent answers when the question has ended: the call waits on a thread of its own, from the stand-in's own
            // connection, so that polkit's unique name is the sender (the agent serves polkit's name only).
            thread::spawn(move || ask(&own, &shared, agent, cookie));
            connection.reply(&header, &()).await.expect("Begin is answered");
        }
        (TEST_IF, "Cancel") => {
            let cookie: String = message.body().deserialize::<(String,)>().expect("a cookie").0;
            let agent = shared.lock().expect("the state is free").agent.clone();
            let own = connection.clone();
            let shared = shared.clone();
            thread::spawn(move || {
                if let Some(agent) = agent {
                    let _ = zbus::block_on(own.call_method(
                        Some(agent.as_str()),
                        AGENT,
                        Some(AGENT_IF),
                        "CancelAuthentication",
                        &(cookie.clone(),),
                    ));
                }
                shared.lock().expect("the state is free").cancels.push(cookie);
            });
            connection.reply(&header, &()).await.expect("Cancel is answered");
        }
        (TEST_IF, "Leave") => {
            connection.release_name(POLKIT).await.expect("polkit lets its name go");
            connection.reply(&header, &()).await.expect("Leave is answered");
        }
        (TEST_IF, "Return") => {
            connection.request_name(POLKIT).await.expect("polkit takes its name again");
            connection.reply(&header, &()).await.expect("Return is answered");
        }
        _ => {
            let _ =
                connection.reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &"no such method").await;
        }
    }
}

/// Asks the agent for a password with `cookie` (polkit's `BeginAuthentication`), and records its answer.
fn ask(own: &Connection, shared: &Shared, agent: Option<String>, cookie: String) {
    let outcome = match agent {
        None => format!("{cookie} err no agent"),
        Some(agent) => {
            let details: HashMap<String, String> = HashMap::from([
                // The caller is the service that asks polkit (pid 1 here), the subject the program that wants the rights.
                ("polkit.caller-pid".to_string(), "1".to_string()),
                ("polkit.subject-pid".to_string(), std::process::id().to_string()),
            ]);
            let named = shared.lock().expect("the state is free").identities.clone();
            let named = if named.is_empty() { vec![own_uid()] } else { named };
            let identities: Vec<(String, HashMap<String, Value<'static>>)> = named
                .into_iter()
                .map(|uid| ("unix-user".to_string(), HashMap::from([("uid".to_string(), Value::from(uid))])))
                .collect();
            let args = (
                "org.example.test".to_string(),
                "Make a change".to_string(),
                String::new(),
                details,
                cookie.clone(),
                identities,
            );
            match zbus::block_on(own.call_method(
                Some(agent.as_str()),
                AGENT,
                Some(AGENT_IF),
                "BeginAuthentication",
                &args,
            )) {
                Ok(_) => format!("{cookie} ok"),
                Err(zbus::Error::MethodError(name, _, _)) => format!("{cookie} err {name}"),
                Err(e) => format!("{cookie} err {e}"),
            }
        }
    };
    shared.lock().expect("the state is free").begun.push(outcome);
}

fn own_uid() -> u32 {
    std::fs::metadata("/proc/self").expect("the process has a directory").uid()
}

fn client(address: &str) -> Connection {
    zbus::block_on(async { zbus::connection::Builder::address(address).build().await.expect("the test connects") })
}

/// How the program reaches the stand-in helper of polkit: a program, or a socket (`KACHEL_POLKIT_HELPER` names either).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Program,
    Socket,
}

/// The private bus with the stand-in on it, a test client of the bus, the helper, and the directory of the test.
struct Setup {
    bus: PrivateBus,
    shared: Shared,
    test: Connection,
    dir: PathBuf,
    helper: String,
}

/// The scenario that the stand-in helper plays back on each start: a line of the helper as it is (`PAM_...`), a prompt line
/// (`PAM_PROMPT_...`) that waits for one answer, `RESULT` (`SUCCESS` when every answer was the right password, else `FAILURE`),
/// or nothing more: then the helper waits, as a fingerprint does, until polkit closes it. Without a scenario the helper asks
/// for the password once.
const DEFAULT_SCENARIO: &str = "PAM_PROMPT_ECHO_OFF Password: \nRESULT\n";

/// Writes the stand-in helper program: it reads the cookie, records it and the user it was started for, then plays back the
/// scenario (`DEFAULT_SCENARIO` unless the test writes another). Each answer is recorded as `ok` or `wrong`, never as text.
fn write_helper(dir: &Path) -> PathBuf {
    let helper = dir.join("helper.sh");
    let script = r#"#!/bin/sh
read cookie
printf '%s\n' "$cookie" > "@DIR@/cookie.txt"
printf '%s\n' "$1" >> "@DIR@/users.txt"
echo x >> "@DIR@/attempts.txt"
ok=1
exec 3< "@DIR@/scenario.txt"
while IFS= read -r line <&3; do
  case "$line" in
    RESULT)
      if [ "$ok" = 1 ]; then echo SUCCESS; exit 0; fi
      echo FAILURE; exit 1 ;;
    SUCCESS) echo SUCCESS; exit 0 ;;
    FAILURE) echo FAILURE; exit 1 ;;
    GO) while [ ! -e "@DIR@/go" ]; do sleep 0.05; done ;;
    PAM_PROMPT_*)
      echo "$line"
      read -r answer
      if [ "$answer" = "@RIGHT@" ]; then echo ok >> "@DIR@/answers.txt"; else ok=0; echo wrong >> "@DIR@/answers.txt"; fi ;;
    *) echo "$line" ;;
  esac
done
read -r waiting
"#
    .replace("@DIR@", &dir.display().to_string())
    .replace("@RIGHT@", RIGHT);
    std::fs::write(&helper, script).expect("the helper is written");
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).expect("the helper is executable");
    helper
}

/// A short socket path of the test (a unix socket path is limited to about 100 bytes).
fn socket_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("kpk{}-{name}.sock", std::process::id()))
}

/// Serves the stand-in socket of polkit's helper: each connection reads the user and the cookie, prompts for the password,
/// and answers with `SUCCESS` or `FAILURE`. The cookie is recorded in `cookie.txt` of `dir`, as the program helper does.
fn serve_socket(path: PathBuf, dir: PathBuf) {
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("the stand-in socket is bound");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                break;
            };
            let dir = dir.clone();
            thread::spawn(move || talk_socket(stream, &dir));
        }
    });
}

/// Appends one line to a record file of the stand-in (`answers.txt`, `users.txt`, `attempts.txt`).
fn record(dir: &Path, file: &str, line: &str) {
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(file)).expect("a record file");
    out.write_all(format!("{line}\n").as_bytes()).expect("the record is written");
}

/// Plays the scenario on a socket connection (the same as the program helper): the user comes first, then the cookie.
fn talk_socket(stream: UnixStream, dir: &Path) {
    let mut writer = stream.try_clone().expect("the socket can be cloned");
    let mut reader = BufReader::new(stream);
    let mut user = String::new();
    reader.read_line(&mut user).expect("the user line is read");
    let mut cookie = String::new();
    reader.read_line(&mut cookie).expect("the cookie line is read");
    std::fs::write(dir.join("cookie.txt"), cookie.trim_end()).expect("the cookie is recorded");
    record(dir, "users.txt", user.trim_end());
    record(dir, "attempts.txt", "x");
    let scenario = std::fs::read_to_string(dir.join("scenario.txt")).expect("the scenario is written");
    let mut ok = true;
    for line in scenario.lines() {
        if line == "RESULT" {
            let _ = writer.write_all(if ok { b"SUCCESS\n" } else { b"FAILURE\n" });
            return;
        }
        if line == "GO" {
            while !dir.join("go").exists() {
                thread::sleep(Duration::from_millis(50));
            }
            continue;
        }
        if line == "SUCCESS" || line == "FAILURE" {
            let _ = writer.write_all(format!("{line}\n").as_bytes());
            return;
        }
        if writer.write_all(format!("{line}\n").as_bytes()).is_err() {
            return;
        }
        if line.starts_with("PAM_PROMPT_") {
            let mut answer = String::new();
            if reader.read_line(&mut answer).unwrap_or(0) == 0 {
                return;
            }
            let right = answer.trim_end() == RIGHT;
            ok &= right;
            record(dir, "answers.txt", if right { "ok" } else { "wrong" });
        }
    }
    // Nothing more: the helper waits until polkit closes the conversation.
    let mut rest = String::new();
    let _ = reader.read_line(&mut rest);
}

fn setup(name: &str, mode: Mode, refuse_next: usize) -> Setup {
    let bus = PrivateBus::start();
    let shared: Shared = Arc::new(Mutex::new(Polkit { refuse_next, ..Polkit::default() }));
    serve_polkit(bus.address.clone(), shared.clone());
    let test = client(&bus.address);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("polkit_{name}_{mode:?}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the directory is made");
    std::fs::write(dir.join("scenario.txt"), DEFAULT_SCENARIO).expect("the scenario is written");
    let helper = match mode {
        Mode::Program => write_helper(&dir).display().to_string(),
        Mode::Socket => {
            let path = socket_path(&format!("{name}{}", std::process::id()));
            serve_socket(path.clone(), dir.clone());
            path.display().to_string()
        }
    };
    Setup { bus, shared, test, dir, helper }
}

/// Sets the scenario of the stand-in helper for the next start (the lines of `scenario`, see `DEFAULT_SCENARIO`).
fn scenario(s: &Setup, lines: &[&str]) {
    let mut text = lines.join("\n");
    text.push('\n');
    // A new file takes the place of the old one: a helper that still runs goes on with the one it has open.
    std::fs::write(s.dir.join("scenario.new"), text).expect("the scenario is written");
    std::fs::rename(s.dir.join("scenario.new"), s.dir.join("scenario.txt")).expect("the scenario takes its place");
}

/// The user ids that polkit names in its questions, in polkit's order.
fn identities(s: &Setup, uids: &[u32]) {
    s.shared.lock().expect("the state is free").identities = uids.to_vec();
}

/// The accounts that the helper was started for, in order (the name given as its argument).
fn users_started(s: &Setup) -> Vec<String> {
    std::fs::read_to_string(s.dir.join("users.txt")).map_or(Vec::new(), |t| t.lines().map(str::to_string).collect())
}

/// The answers of the helper in order: `ok` for the right password, `wrong` for any other text.
fn answers(s: &Setup) -> Vec<String> {
    std::fs::read_to_string(s.dir.join("answers.txt")).map_or(Vec::new(), |t| t.lines().map(str::to_string).collect())
}

/// The name of the user `uid` in `/etc/passwd`: the test names the own account by it.
fn user_name_of(uid: u32) -> String {
    let passwd = std::fs::read_to_string("/etc/passwd").expect("the passwd file is read");
    passwd
        .lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() > 2 && f[2].parse::<u32>().ok() == Some(uid)).then(|| f[0].to_string())
        })
        .expect("the own account has a name")
}

/// Calls a method of the stand-in's test interface (`org.kachel.Test`) and waits for its answer.
fn test_call<B: serde::Serialize + zbus::zvariant::DynamicType>(s: &Setup, member: &str, body: &B) {
    let dest = s.shared.lock().expect("the state is free").own.clone();
    zbus::block_on(s.test.call_method(Some(dest.as_str()), TEST, Some(TEST_IF), member, body))
        .expect("the stand-in answers");
}

/// The bar of the program: the question, the problem of the registration, and the buttons.
fn program() -> String {
    r#"import "kachel/polkit"
import "kachel/shell"

fn outcome(p: Option[polkit.Problem]): string
  match p
    Some(f) => "err {f.text}"
    None => "sent"
  end
end

fn answer_with(password: string)
  match polkit.question()
    Some(q) => print("answer {outcome(polkit.answer(q.id, password))}")
    None => print("answer none")
  end
end

fn cancel_open()
  match polkit.question()
    Some(q) => polkit.cancel(q.id)
    None => ()
  end
end

fn step_text(s: polkit.Step): string
  match s
    polkit.Secret(t) => "secret '{t}'"
    polkit.Shown(t) => "shown '{t}'"
    polkit.Wait(t) => "wait '{t}'"
  end
end

fn question_text(): string
  match polkit.question()
    Some(q) => "question {q.id} {q.program} {q.user} waiting {q.waiting} step {step_text(q.step)} error {q.error} note {q.note} accounts {len(q.users)}"
    None => "no question"
  end
end

fn choose_uid(uid: int)
  match polkit.question()
    Some(q) => print("choose {outcome(polkit.choose(q.id, uid))}")
    None => print("choose none")
  end
end

fn problem_text(): string
  match polkit.problem()
    Some(p) => "problem {p.text}"
    None => "no problem"
  end
end

component Bar()
  Column {
    Text { id = "question", text = question_text() },
    Text { id = "problem", text = problem_text() },
    Box { id = "answer-right", width = 120px, height = 24px, on_click = fn() answer_with("made-up-polkit-7Q") end,
      Text { text = "right" } },
    Box { id = "answer-wrong", width = 120px, height = 24px, on_click = fn() answer_with("made-up-polkit-wrong-1") end,
      Text { text = "wrong" } },
    Box { id = "answer-newline", width = 120px, height = 24px, on_click = fn() answer_with("made-up\npolkit") end,
      Text { text = "newline" } },
    Box { id = "cancel-button", width = 120px, height = 24px, on_click = fn() cancel_open() end,
      Text { text = "cancel" } },
    Box { id = "choose-root", width = 120px, height = 24px, on_click = fn() choose_uid(0) end,
      Text { text = "root" } },
    Box { id = "choose-unknown", width = 120px, height = 24px, on_click = fn() choose_uid(4242) end,
      Text { text = "unknown" } },
  }
end

pub fn main()
  polkit.start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
  print("started")
end
"#
    .to_string()
}

/// Starts the program of `setup` on the private bus, with the stand-in helper named by `KACHEL_POLKIT_HELPER`, and session 7
/// in `XDG_SESSION_ID`.
fn start(s: &Setup, program: &str) -> Live {
    start_with_session(s, program, "7")
}

/// Starts the program with `XDG_SESSION_ID` set to `session` (empty: the session is asked of logind).
///
/// The shell changes to compiled code before the test asks anything (`KACHEL_CHANGE_AT=ask`, then `change_now`): a change drops
/// the conversations of the interpreter's generation, so a question is asked only on the compiled code here.
fn start_with_session(s: &Setup, program: &str, session: &str) -> Live {
    let live = start_interpreted(s, program, session);
    live.change_now();
    live
}

/// Starts the program and leaves it on the interpreter: nobody asks for the change to compiled code.
fn start_interpreted(s: &Setup, program: &str, session: &str) -> Live {
    Live::start_on_buses_fake_clock_env(
        &s.dir,
        program,
        &s.bus.address,
        &s.bus.address,
        &[("KACHEL_POLKIT_HELPER", &s.helper), ("XDG_SESSION_ID", session), ("KACHEL_CHANGE_AT", "ask")],
    )
}

/// The session ids that the registrations of the agent named.
fn sessions(s: &Setup) -> Vec<String> {
    s.shared.lock().expect("the state is free").sessions.clone()
}

/// Waits until `condition` holds, for 10 s. The program reads the bus on its fake clock, so the clock goes on meanwhile.
fn until(live: &Live, condition: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "{what} did not happen within 10 s; lines {:?}; stderr {}",
            live.lines(),
            live.stderr()
        );
        live.call("clock.advance", json!({"by": 50}));
        thread::sleep(Duration::from_millis(10));
    }
}

/// Waits until the bar shows a text that contains `needle`.
fn shows(live: &Live, needle: &str) {
    until(
        live,
        || live.texts().iter().any(|t| t.contains(needle)),
        &format!("the bar shows `{needle}`; texts {:?}", live.texts()),
    );
}

/// How many times the stand-in helper of the setup has started (each start records a line).
fn attempts(s: &Setup) -> usize {
    std::fs::read_to_string(s.dir.join("attempts.txt")).map_or(0, |text| text.lines().count())
}

/// Waits until the program has printed a line that contains `needle`.
fn printed(live: &Live, needle: &str) {
    until(live, || live.lines().iter().any(|l| l.contains(needle)), &format!("the program prints `{needle}`"));
}

/// Waits until the stand-in has recorded the answer `line` of a `BeginAuthentication`.
fn begun(s: &Setup, live: &Live, line: &str) {
    until(
        live,
        || s.shared.lock().expect("the state is free").begun.iter().any(|b| b == line),
        &format!("polkit gets `{line}`"),
    );
}

fn agent_registered(s: &Setup, live: &Live) {
    until(live, || s.shared.lock().expect("the state is free").agent.is_some(), "the agent is registered");
}

/// The password is in no output of the program, no bar text and no state the inspector shows (its tree, the state of the bar
/// and the log), as the network agent's test checks them.
fn assert_no_password(live: &Live, what: &str) {
    let tree = live.call("tree", json!({})).to_string();
    let state = live.call("state.get", json!({"path": "Bar"})).to_string();
    let log = live.call("logs", json!({})).to_string();
    for text in [RIGHT, WRONG] {
        assert!(!live.stderr().contains(text), "{what}: the password is in stderr");
        assert!(!live.lines().iter().any(|l| l.contains(text)), "{what}: the password is in the output");
        assert!(!live.texts().iter().any(|t| t.contains(text)), "{what}: the password is in the bar");
        assert!(!tree.contains(text), "{what}: the password is in the inspector's tree");
        assert!(!state.contains(text), "{what}: the password is in state.get");
        assert!(!log.contains(text), "{what}: the password is in the log");
    }
}

/// A question is asked with `cookie`, and its helper prompts for the password.
fn asked_and_prompting(s: &Setup, live: &Live, cookie: &str) {
    test_call(s, "Begin", &(cookie.to_string(),));
    shows(live, "question");
    shows(live, "step secret 'Password: '");
    // The helper waits for its answer, and the clock still moves: a conversation does not hold the fake clock (#351).
    live.call("clock.advance", json!({"by": 1000}));
}

/// Polkit's cookie comes to the helper as its first line (the cookie file is written by the helper on each attempt).
fn helper_got_cookie(s: &Setup, cookie: &str) {
    let got = std::fs::read_to_string(s.dir.join("cookie.txt")).expect("the helper ran");
    assert_eq!(got.trim(), cookie, "the helper got the cookie of polkit on its stdin or socket");
}

fn right(mode: Mode) {
    let s = setup("right", mode, 0);
    let live = start(&s, &program());
    the_right_password_answers(&s, &live);
}

fn right_on_the_interpreter(mode: Mode) {
    let s = setup("right_interpreted", mode, 0);
    let live = start_interpreted(&s, &program(), "7");
    the_right_password_answers(&s, &live);
}

fn the_right_password_answers(s: &Setup, live: &Live) {
    agent_registered(s, live);
    asked_and_prompting(s, live, "c1");
    // The question names the program that asks (the test process) and the user: the own one, which is among the identities.
    shows(live, "question 1 polkit-");
    shows(live, "waiting 0");
    live.click("answer-right");
    printed(live, "answer sent");
    begun(s, live, "c1 ok");
    helper_got_cookie(s, "c1");
    assert_eq!(sessions(s), vec!["7".to_string()], "the registration names the session of the environment");
    assert_no_password(live, "the right password");
}

fn wrong_then_right(mode: Mode) {
    let s = setup("wrong_then_right", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c2");
    live.click("answer-wrong");
    printed(&live, "answer sent");
    shows(&live, "error the password is wrong");
    // A new conversation with the helper prompts again; until it does, the answer would be refused.
    shows(&live, "step secret 'Password: '");
    assert!(s.shared.lock().expect("the state is free").begun.is_empty(), "the question is still open");
    live.click("answer-right");
    printed(&live, "answer sent");
    begun(&s, &live, "c2 ok");
    assert_no_password(&live, "a wrong and a right password");
}

fn three_wrong_passwords_end_the_question(mode: Mode) {
    let s = setup("three_wrong", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c10");
    for attempt in 1..=3 {
        live.click("answer-wrong");
        printed(&live, "answer sent");
        if attempt < 3 {
            // The helper starts again after each failure: its start is waited for, then its prompt.
            until(&live, || attempts(&s) == attempt + 1, "polkit starts the helper again");
            shows(&live, "step secret 'Password: '");
        }
    }
    begun(&s, &live, &format!("c10 err {FAILED}"));
    shows(&live, "no question");
    assert_no_password(&live, "three wrong passwords");
}

fn an_answer_with_a_line_end_is_refused(mode: Mode) {
    let s = setup("newline", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c11");
    live.click("answer-newline");
    printed(&live, "answer err the answer has a line end or a NUL");
    shows(&live, "step secret 'Password: '");
    assert!(s.shared.lock().expect("the state is free").begun.is_empty(), "the question is still open");
    assert_no_password(&live, "a refused answer");
}

fn the_session_comes_from_logind_when_the_environment_has_none(mode: Mode) {
    let s = setup("logind", mode, 0);
    let live = start_with_session(&s, &program(), "");
    agent_registered(&s, &live);
    assert_eq!(sessions(&s), vec![LOGIND_SESSION.to_string()], "logind names the session of the user");
}

fn a_cancel_of_the_user_reaches_polkit_as_cancelled(mode: Mode) {
    let s = setup("user_cancel", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c3");
    live.click("cancel-button");
    begun(&s, &live, &format!("c3 err {CANCELLED}"));
    shows(&live, "no question");
}

fn a_cancel_of_polkit_closes_the_question(mode: Mode) {
    let s = setup("polkit_cancel", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c4");
    test_call(&s, "Cancel", &("c4".to_string(),));
    shows(&live, "no question");
    begun(&s, &live, &format!("c4 err {CANCELLED}"));
}

fn several_questions_wait_in_order(mode: Mode) {
    let s = setup("two", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c5");
    test_call(&s, "Begin", &("c6".to_string(),));
    shows(&live, "waiting 1");
    // The question that waits has no helper yet (#408): one start, for the question that is shown.
    live.call("clock.advance", json!({"by": 1000}));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(attempts(&s), 1, "a waiting question has a helper");
    helper_got_cookie(&s, "c5");
    live.click("answer-right");
    printed(&live, "answer sent");
    begun(&s, &live, "c5 ok");
    // The second question has its own conversation, which opens when it is shown.
    shows(&live, "question 2");
    shows(&live, "step secret 'Password: '");
    helper_got_cookie(&s, "c6");
    live.click("answer-right");
    begun(&s, &live, "c6 ok");
    assert_eq!(attempts(&s), 2, "one helper for each question");
}

fn another_agent_of_the_session_is_told_and_not_pushed_out(mode: Mode) {
    let s = setup("other", mode, 0);
    s.shared.lock().expect("the state is free").agent = Some(":1.77".to_string());
    let live = start(&s, &program());
    until(
        &live,
        || !s.shared.lock().expect("the state is free").registrations.is_empty(),
        "polkit gets the registration",
    );
    shows(&live, "problem another authentication agent");
    let p = s.shared.lock().expect("the state is free");
    assert_eq!(p.agent.as_deref(), Some(":1.77"), "the other agent stays");
    assert_eq!(p.unregistrations, 0, "no Unregister pushes it out");
}

fn polkit_leaves_a_question_ends_and_the_agent_is_registered_again_when_it_returns(mode: Mode) {
    let s = setup("leave", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c7");
    test_call(&s, "Leave", &());
    begun(&s, &live, &format!("c7 err {CANCELLED}"));
    shows(&live, "no question");
    test_call(&s, "Return", &());
    until(&live, || s.shared.lock().expect("the state is free").registrations.len() == 2, "the agent registers again");
    agent_registered(&s, &live);
}

fn a_hot_reload_ends_the_open_question_and_registers_cleanly_again(mode: Mode) {
    let s = setup("reload", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c8");
    live.reload_after(&program());
    // The runtime answers an open call of a reloaded program itself (as the network agent's test shows): one error, once.
    until_begun_any(&s, "c8");
    let answers: Vec<String> =
        s.shared.lock().expect("the state is free").begun.iter().filter(|b| b.starts_with("c8 ")).cloned().collect();
    assert_eq!(answers.len(), 1, "one answer to the open question: {answers:?}");
    assert!(answers[0].starts_with("c8 err "), "the open question is refused: {answers:?}");
    until(&live, || s.shared.lock().expect("the state is free").registrations.len() == 2, "the agent registers again");
    agent_registered(&s, &live);
    let p = s.shared.lock().expect("the state is free");
    assert_eq!(p.unregistrations, 1, "the old registration is undone first");
    assert_eq!(p.registrations.len(), 2, "and registered again");
    assert!(p.agent.is_some(), "the agent is registered after the reload");
    drop(p);
    assert!(!live.stderr().contains("another authentication agent"), "no refusal after the reload: {}", live.stderr());
}

fn the_end_of_the_shell_leaves_no_question_hanging(mode: Mode) {
    let s = setup("end", mode, 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    asked_and_prompting(&s, &live, "c9");
    drop(live);
    until_begun_any(&s, "c9");
}

/// Waits until the stand-in has an answer for `cookie`, whatever it is (the program has ended, so polkit's call fails).
fn until_begun_any(s: &Setup, cookie: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if s.shared.lock().expect("the state is free").begun.iter().any(|b| b.starts_with(&format!("{cookie} "))) {
            return;
        }
        assert!(Instant::now() < deadline, "polkit gets an answer for {cookie} after the end of the shell");
        thread::sleep(Duration::from_millis(20));
    }
}

fn two_accounts_the_own_one_first_and_a_choice_starts_the_helper_for_the_other(mode: Mode) {
    let s = setup("accounts", mode, 0);
    // polkit names root first, and twice: the own account comes first in the dialog and is the one asked for, and root is once.
    identities(&s, &[0, own_uid(), 0]);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("a1".to_string(),));
    let own = user_name_of(own_uid());
    shows(&live, &format!(" {own} waiting 0"));
    shows(&live, "accounts 2");
    shows(&live, "step secret 'Password: '");
    until(&live, || users_started(&s) == vec![own.clone()], "the helper starts for the own account");
    // A choice of another account ends the helper of the own one: a new helper starts for root.
    live.click("choose-root");
    printed(&live, "choose sent");
    shows(&live, " root waiting 0");
    until(&live, || users_started(&s) == vec![own.clone(), "root".to_string()], "the helper starts for root");
    // An account that polkit did not name is refused, and the conversation stays.
    live.click("choose-unknown");
    printed(&live, "choose err polkit did not name this account");
    shows(&live, " root waiting 0");
    shows(&live, "step secret 'Password: '");
    live.click("answer-right");
    begun(&s, &live, "a1 ok");
    assert_eq!(answers(&s), vec!["ok".to_string()], "the right password answers root's helper");
    assert_no_password(&live, "a choice of accounts");
}

fn a_fingerprint_succeeds_without_a_field(mode: Mode) {
    let s = setup("finger_ok", mode, 0);
    scenario(&s, &["PAM_TEXT_INFO Place your finger on the reader", "GO", "SUCCESS"]);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("f1".to_string(),));
    shows(&live, "step wait 'Place your finger on the reader'");
    // No field and no click: the finger is read (the helper goes on when the test lets it), and its success ends the question.
    std::fs::write(s.dir.join("go"), "").expect("the finger is read");
    begun(&s, &live, "f1 ok");
    shows(&live, "no question");
    assert_no_password(&live, "a fingerprint");
}

fn a_failed_fingerprint_goes_on_to_the_password_with_its_error_and_note(mode: Mode) {
    let s = setup("finger_fail", mode, 0);
    scenario(
        &s,
        &[
            "PAM_TEXT_INFO Place your finger on the reader",
            "PAM_ERROR_MSG Failed to read the fingerprint",
            "PAM_PROMPT_ECHO_OFF Password: ",
            "RESULT",
        ],
    );
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("f2".to_string(),));
    // The error and the note of the helper are shown, and the password prompt is the step.
    shows(&live, "note Place your finger on the reader");
    shows(&live, "error Failed to read the fingerprint");
    shows(&live, "step secret 'Password: '");
    live.click("answer-right");
    begun(&s, &live, "f2 ok");
    assert_no_password(&live, "a fingerprint that failed and a password");
}

fn a_fingerprint_that_ends_as_failed_is_told_with_the_text_of_the_helper(mode: Mode) {
    let s = setup("finger_end", mode, 0);
    scenario(
        &s,
        &["PAM_TEXT_INFO Place your finger on the reader", "PAM_ERROR_MSG Verification timed out", "GO", "FAILURE"],
    );
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("f3".to_string(),));
    shows(&live, "error Verification timed out");
    // The helper starts again, now with a password prompt: nobody has typed one, so the error is not "the password is wrong".
    scenario(&s, &["PAM_PROMPT_ECHO_OFF Password: ", "RESULT"]);
    std::fs::write(s.dir.join("go"), "").expect("the finger is not read in time");
    shows(&live, "step secret 'Password: ' error Verification timed out");
    live.click("answer-wrong");
    shows(&live, "step secret 'Password: ' error the password is wrong");
    live.click("answer-right");
    begun(&s, &live, "f3 ok");
    assert_no_password(&live, "a fingerprint that ended as failed");
}

fn a_code_after_the_password_is_asked_and_shown(mode: Mode) {
    let s = setup("code", mode, 0);
    scenario(&s, &["PAM_PROMPT_ECHO_OFF Password: ", "PAM_PROMPT_ECHO_ON Code: ", "RESULT"]);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("k1".to_string(),));
    shows(&live, "step secret 'Password: '");
    live.click("answer-right");
    // The second prompt has its own answer, and its input is shown (not secret).
    shows(&live, "step shown 'Code: '");
    live.click("answer-right");
    begun(&s, &live, "k1 ok");
    assert_eq!(answers(&s), vec!["ok".to_string(), "ok".to_string()], "each prompt got its own answer");
    assert_no_password(&live, "a password and a code with shown input");
}

fn a_cancel_in_a_wait_ends_the_question(mode: Mode) {
    let s = setup("wait_cancel", mode, 0);
    scenario(&s, &["PAM_TEXT_INFO Place your finger on the reader"]);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("w1".to_string(),));
    shows(&live, "step wait 'Place your finger on the reader'");
    live.click("cancel-button");
    begun(&s, &live, &format!("w1 err {CANCELLED}"));
    shows(&live, "no question");
}

fn a_choice_during_a_wait_starts_the_helper_for_the_other_account(mode: Mode) {
    let s = setup("wait_choice", mode, 0);
    identities(&s, &[0, own_uid()]);
    scenario(&s, &["PAM_TEXT_INFO Place your finger on the reader"]);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("w2".to_string(),));
    shows(&live, "step wait 'Place your finger on the reader'");
    let own = user_name_of(own_uid());
    until(&live, || users_started(&s) == vec![own.clone()], "the helper starts for the own account");
    live.click("choose-root");
    until(&live, || users_started(&s) == vec![own.clone(), "root".to_string()], "the helper starts for root");
    shows(&live, " root waiting 0");
    live.click("cancel-button");
    begun(&s, &live, &format!("w2 err {CANCELLED}"));
}

fn a_hot_reload_in_a_wait_ends_the_question_and_registers_again(mode: Mode) {
    let s = setup("wait_reload", mode, 0);
    scenario(&s, &["PAM_TEXT_INFO Place your finger on the reader"]);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("w3".to_string(),));
    shows(&live, "step wait 'Place your finger on the reader'");
    live.reload_after(&program());
    until_begun_any(&s, "w3");
    let answers: Vec<String> =
        s.shared.lock().expect("the state is free").begun.iter().filter(|b| b.starts_with("w3 ")).cloned().collect();
    assert_eq!(answers.len(), 1, "one answer to the open question: {answers:?}");
    assert!(answers[0].starts_with("w3 err "), "the open question is refused: {answers:?}");
    until(&live, || s.shared.lock().expect("the state is free").registrations.len() == 2, "the agent registers again");
    agent_registered(&s, &live);
}

/// The dialog of the sample bar (`examples/bar/polkit.kl`, with its theme) in a small program of its own.
fn sample_dialog(s: &Setup) -> String {
    let bar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bar");
    std::fs::copy(bar.join("polkit.kl"), s.dir.join("polkit.kl")).expect("the dialog is copied");
    for package in ["theme", "catppuccin"] {
        std::fs::create_dir_all(s.dir.join(package)).expect("the package's directory is made");
        for file in std::fs::read_dir(bar.join(package)).expect("the package is read") {
            let file = file.expect("a file of the package");
            std::fs::copy(file.path(), s.dir.join(package).join(file.file_name())).expect("the package is copied");
        }
    }
    r#"import "kachel/shell"

state focused: Option[string] = Some("HEADLESS-1")

component Bar()
  Box { if polkit_on("HEADLESS-1") then PolkitDialog { output = "HEADLESS-1" } end }
end

pub fn main()
  polkit_start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#
    .to_string()
}

/// The right password is typed for the first question, and polkit takes that question back: the second one is shown in the
/// same dialog, and its button sends nothing of what was typed for the first (#356).
fn a_text_typed_for_a_question_never_answers_the_next_one(mode: Mode) {
    let s = setup("typed_for", mode, 0);
    let live = start(&s, &sample_dialog(&s));
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("t1".to_string(),));
    shows(&live, "wants the password of");
    test_call(&s, "Begin", &("t2".to_string(),));
    shows(&live, "1 more waiting");
    let dialog = || live.surfaces_named("panel-").pop().expect("the dialog is open");
    let has_field = || live.call("tree", json!({})).to_string().contains("polkit-password");
    until(&live, has_field, "the first question has its field");
    live.call("click", json!({"surface": dialog(), "node": "#polkit-password"}));
    live.call("type", json!({"surface": dialog(), "text": RIGHT}));
    test_call(&s, "Cancel", &("t1".to_string(),));
    begun(&s, &live, &format!("t1 err {CANCELLED}"));
    let waits = || live.texts().iter().any(|t| t.contains("more waiting"));
    until(&live, || !waits() && has_field(), "the second question has its field");
    live.call("click", json!({"surface": dialog(), "node": "#polkit-authenticate"}));
    until(&live, || answers(&s).len() == 1, "the helper of the second question gets an answer");
    assert_eq!(answers(&s), vec!["wrong".to_string()], "the text of the first question answered the second");
    // The field still works for its own question.
    shows(&live, "the password is wrong");
    until(&live, has_field, "the helper asks again");
    live.call("click", json!({"surface": dialog(), "node": "#polkit-password"}));
    live.call("type", json!({"surface": dialog(), "text": RIGHT}));
    live.call("click", json!({"surface": dialog(), "node": "#polkit-authenticate"}));
    begun(&s, &live, "t2 ok");
}

/// Each scenario runs with the stand-in program and with the stand-in socket of polkit's helper.
macro_rules! both_helpers {
    ($scenario:ident, $by_program:ident, $by_socket:ident) => {
        #[test]
        fn $by_program() {
            $scenario(Mode::Program);
        }

        #[test]
        fn $by_socket() {
            $scenario(Mode::Socket);
        }
    };
}

both_helpers!(
    right,
    a_question_is_answered_with_the_right_password_by_program,
    a_question_is_answered_with_the_right_password_by_socket
);
both_helpers!(
    right_on_the_interpreter,
    the_right_password_answers_on_the_interpreter_by_program,
    the_right_password_answers_on_the_interpreter_by_socket
);
both_helpers!(
    wrong_then_right,
    a_wrong_password_is_told_and_the_right_one_after_it_answers_by_program,
    a_wrong_password_is_told_and_the_right_one_after_it_answers_by_socket
);
both_helpers!(
    three_wrong_passwords_end_the_question,
    three_wrong_passwords_end_the_question_by_program,
    three_wrong_passwords_end_the_question_by_socket
);
both_helpers!(
    an_answer_with_a_line_end_is_refused,
    an_answer_with_a_line_end_is_refused_by_program,
    an_answer_with_a_line_end_is_refused_by_socket
);
both_helpers!(
    a_cancel_of_the_user_reaches_polkit_as_cancelled,
    a_cancel_of_the_user_reaches_polkit_as_cancelled_by_program,
    a_cancel_of_the_user_reaches_polkit_as_cancelled_by_socket
);
both_helpers!(
    a_cancel_of_polkit_closes_the_question,
    a_cancel_of_polkit_closes_the_question_by_program,
    a_cancel_of_polkit_closes_the_question_by_socket
);
both_helpers!(
    several_questions_wait_in_order,
    several_questions_wait_in_order_by_program,
    several_questions_wait_in_order_by_socket
);
both_helpers!(
    another_agent_of_the_session_is_told_and_not_pushed_out,
    another_agent_by_program,
    another_agent_by_socket
);
both_helpers!(
    polkit_leaves_a_question_ends_and_the_agent_is_registered_again_when_it_returns,
    polkit_leaves_by_program,
    polkit_leaves_by_socket
);
both_helpers!(
    a_hot_reload_ends_the_open_question_and_registers_cleanly_again,
    hot_reload_by_program,
    hot_reload_by_socket
);
both_helpers!(the_end_of_the_shell_leaves_no_question_hanging, end_of_shell_by_program, end_of_shell_by_socket);
both_helpers!(
    the_session_comes_from_logind_when_the_environment_has_none,
    session_from_logind_by_program,
    session_from_logind_by_socket
);
both_helpers!(
    two_accounts_the_own_one_first_and_a_choice_starts_the_helper_for_the_other,
    two_accounts_by_program,
    two_accounts_by_socket
);
both_helpers!(a_fingerprint_succeeds_without_a_field, fingerprint_ok_by_program, fingerprint_ok_by_socket);
both_helpers!(
    a_failed_fingerprint_goes_on_to_the_password_with_its_error_and_note,
    fingerprint_fail_by_program,
    fingerprint_fail_by_socket
);
both_helpers!(
    a_fingerprint_that_ends_as_failed_is_told_with_the_text_of_the_helper,
    fingerprint_end_by_program,
    fingerprint_end_by_socket
);
both_helpers!(
    a_code_after_the_password_is_asked_and_shown,
    code_after_password_by_program,
    code_after_password_by_socket
);
both_helpers!(a_cancel_in_a_wait_ends_the_question, wait_cancel_by_program, wait_cancel_by_socket);
both_helpers!(
    a_choice_during_a_wait_starts_the_helper_for_the_other_account,
    wait_choice_by_program,
    wait_choice_by_socket
);
both_helpers!(
    a_hot_reload_in_a_wait_ends_the_question_and_registers_again,
    wait_reload_by_program,
    wait_reload_by_socket
);
both_helpers!(
    a_text_typed_for_a_question_never_answers_the_next_one,
    a_text_typed_for_a_question_never_answers_the_next_one_by_program,
    a_text_typed_for_a_question_never_answers_the_next_one_by_socket
);
