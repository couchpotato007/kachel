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
            let identities: Vec<(String, HashMap<String, Value<'static>>)> =
                vec![("unix-user".to_string(), HashMap::from([("uid".to_string(), Value::from(own_uid()))]))];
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

/// Writes the stand-in helper program: it reads the cookie, records it, prompts for the password as polkit's helper does,
/// and answers `SUCCESS` for the right password only.
fn write_helper(dir: &Path) -> PathBuf {
    let helper = dir.join("helper.sh");
    let script = format!(
        "#!/bin/sh\nread cookie\nprintf '%s\\n' \"$cookie\" > \"{dir}/cookie.txt\"\n\
         echo x >> \"{dir}/attempts.txt\"\necho 'PAM_PROMPT_ECHO_OFF Password: '\nread password\n\
         if [ \"$password\" = \"{RIGHT}\" ]; then echo SUCCESS; exit 0; fi\necho FAILURE\nexit 1\n",
        dir = dir.display()
    );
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

fn talk_socket(stream: UnixStream, dir: &Path) {
    let mut writer = stream.try_clone().expect("the socket can be cloned");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    // The user comes first, then the cookie.
    reader.read_line(&mut line).expect("the user line is read");
    line.clear();
    reader.read_line(&mut line).expect("the cookie line is read");
    std::fs::write(dir.join("cookie.txt"), line.trim_end()).expect("the cookie is recorded");
    let mut attempts =
        std::fs::OpenOptions::new().create(true).append(true).open(dir.join("attempts.txt")).expect("a file");
    attempts.write_all(b"x\n").expect("the attempt is recorded");
    writer.write_all(b"PAM_PROMPT_ECHO_OFF Password: \n").expect("the prompt is written");
    line.clear();
    reader.read_line(&mut line).expect("the password line is read");
    let answer: &[u8] = if line.trim_end() == RIGHT { b"SUCCESS\n" } else { b"FAILURE\n" };
    let _ = writer.write_all(answer);
}

fn setup(name: &str, mode: Mode, refuse_next: usize) -> Setup {
    let bus = PrivateBus::start();
    let shared: Shared = Arc::new(Mutex::new(Polkit { refuse_next, ..Polkit::default() }));
    serve_polkit(bus.address.clone(), shared.clone());
    let test = client(&bus.address);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("polkit_{name}_{mode:?}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the directory is made");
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

fn question_text(): string
  match polkit.question()
    Some(q) => "question {q.id} {q.program} {q.user} waiting {q.waiting} prompt '{q.prompt}' error {q.error}"
    None => "no question"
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
    shows(live, "prompt 'Password: '");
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
    shows(&live, "prompt 'Password: '");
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
            shows(&live, "prompt 'Password: '");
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
    shows(&live, "prompt 'Password: '");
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
    live.click("answer-right");
    printed(&live, "answer sent");
    begun(&s, &live, "c5 ok");
    // The second question has its own conversation, which prompts when it is shown.
    shows(&live, "question 2");
    shows(&live, "prompt 'Password: '");
    live.click("answer-right");
    begun(&s, &live, "c6 ok");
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
