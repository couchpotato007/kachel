//! The agent of `kachel/polkit` (#351) on the private bus (ADR 0102, point 7). A stand-in polkit owns
//! `org.freedesktop.PolicyKit1` on the private bus. It serves the authority (`RegisterAuthenticationAgent`,
//! `UnregisterAuthenticationAgent`, the property `BackendName`), and it asks the registered agent for a password as polkit
//! does (`BeginAuthentication`, `CancelAuthentication`). The helper of polkit is a stand-in script, named by
//! `KACHEL_POLKIT_HELPER`: it reads the cookie and the password from its stdin, and answers `SUCCESS` for one made-up
//! password only. The test drives the stand-in through `org.kachel.Test`, and the program runs on a fake clock with a dialog
//! of three buttons (the right password, a wrong one, and a cancel).
//!
//! Passwords are made up: `made-up-polkit-7Q` (right) and `made-up-polkit-wrong-1` (wrong).

mod common;

use std::collections::HashMap;
use std::future::poll_fn;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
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

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_IF: &str = "org.freedesktop.PolicyKit1.Authority";
const AGENT: &str = "/org/kachel/polkit/agent";
const AGENT_IF: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
const PROPS_IF: &str = "org.freedesktop.DBus.Properties";
const TEST: &str = "/org/kachel/Test";
const TEST_IF: &str = "org.kachel.Test";
const RIGHT: &str = "made-up-polkit-7Q";
const WRONG: &str = "made-up-polkit-wrong-1";
const CANCELLED: &str = "org.freedesktop.PolicyKit1.Error.Cancelled";

/// What the stand-in has seen: its registrations and the agent, the answers of the agent, and the cancels it sent.
#[derive(Default)]
struct Polkit {
    /// The unique name of the stand-in: the test calls `org.kachel.Test` on it.
    own: String,
    /// The unique name that sent each `RegisterAuthenticationAgent`, in order (a refused one too).
    registrations: Vec<String>,
    /// How many `UnregisterAuthenticationAgent` calls came.
    unregistrations: usize,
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
            let refused = {
                let mut p = shared.lock().expect("the state is free");
                p.registrations.push(sender.clone());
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
            let value = Value::from("polkit-stand-in");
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
            let details: HashMap<String, String> =
                HashMap::from([("polkit.caller-pid".to_string(), std::process::id().to_string())]);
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

/// The private bus with the stand-in on it, a test client of the bus, and the helper script.
struct Setup {
    bus: PrivateBus,
    shared: Shared,
    test: Connection,
    dir: PathBuf,
    helper: PathBuf,
}

/// Writes the stand-in helper: it reads the cookie and the password from its stdin, records the cookie, prints the prompt as
/// polkit's helper does, and answers `SUCCESS` for the right password only.
fn write_helper(dir: &Path) -> PathBuf {
    let helper = dir.join("helper.sh");
    let script = format!(
        "#!/bin/sh\nread cookie\nread password\nprintf '%s\\n' \"$cookie\" > \"{dir}/cookie.txt\"\n\
         echo 'PAM_PROMPT_ECHO_OFF Password: '\nif [ \"$password\" = \"{RIGHT}\" ]; then echo SUCCESS; exit 0; fi\necho FAILURE\nexit 1\n",
        dir = dir.display()
    );
    std::fs::write(&helper, script).expect("the helper is written");
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).expect("the helper is executable");
    helper
}

fn setup(name: &str, refuse_next: usize) -> Setup {
    let bus = PrivateBus::start();
    let shared: Shared = Arc::new(Mutex::new(Polkit { refuse_next, ..Polkit::default() }));
    serve_polkit(bus.address.clone(), shared.clone());
    let test = client(&bus.address);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("polkit_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the directory is made");
    let helper = write_helper(&dir);
    Setup { bus, shared, test, dir, helper }
}

/// Calls a method of the stand-in's test interface (`org.kachel.Test`) and waits for its answer.
fn test_call<B: serde::Serialize + zbus::zvariant::DynamicType>(s: &Setup, member: &str, body: &B) {
    let dest = s.shared.lock().expect("the state is free").own.clone();
    zbus::block_on(s.test.call_method(Some(dest.as_str()), TEST, Some(TEST_IF), member, body))
        .expect("the stand-in answers");
}

/// The bar of the program: the question, the problem of the registration, and three buttons.
fn program() -> String {
    r#"import "kachel/polkit"
import "kachel/shell"

fn outcome(r: Result[(), polkit.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => "err {p.text}"
  end
end

fn answer_with(password: string)
  match polkit.question()
    Some(q) => polkit.answer(q.id, password, fn(r) print("answer {outcome(r)}") end)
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
    Some(q) => "question {q.id} {q.program} {q.user} waiting {q.waiting} error {q.error}"
    None => "no question"
  end
end

fn problem_text(): string
  match polkit.problem_of()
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

/// Starts the program of `setup` on the private bus, with the stand-in helper named by `KACHEL_POLKIT_HELPER`.
fn start(s: &Setup, program: &str) -> Live {
    let helper = s.helper.display().to_string();
    Live::start_on_buses_fake_clock_env(
        &s.dir,
        program,
        &s.bus.address,
        &s.bus.address,
        &[("KACHEL_POLKIT_HELPER", &helper)],
    )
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

/// The password is in no output of the program, no bar text and no state the inspector shows.
fn assert_no_password(live: &Live, what: &str) {
    for text in [RIGHT, WRONG] {
        assert!(!live.stderr().contains(text), "{what}: the password is in stderr");
        assert!(!live.lines().iter().any(|l| l.contains(text)), "{what}: the password is in the output");
        assert!(!live.texts().iter().any(|t| t.contains(text)), "{what}: the password is in the bar");
    }
}

#[test]
fn a_question_is_answered_with_the_right_password() {
    let s = setup("right", 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("c1".to_string(),));
    shows(&live, "question 1");
    // The question names the program that asks (the test process) and the user: the own one, which is among the identities.
    shows(&live, "waiting 0");
    live.click("answer-right");
    printed(&live, "answer ok");
    begun(&s, &live, "c1 ok");
    let cookie = std::fs::read_to_string(s.dir.join("cookie.txt")).expect("the helper ran");
    assert_eq!(cookie.trim(), "c1", "the helper got the cookie of polkit on its stdin");
    assert_no_password(&live, "the right password");
}

#[test]
fn a_wrong_password_is_told_and_the_right_one_after_it_answers() {
    let s = setup("wrong_then_right", 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("c2".to_string(),));
    shows(&live, "question 1");
    live.click("answer-wrong");
    printed(&live, "answer err the password is wrong");
    shows(&live, "error the password is wrong");
    assert!(s.shared.lock().expect("the state is free").begun.is_empty(), "the question is still open");
    live.click("answer-right");
    printed(&live, "answer ok");
    begun(&s, &live, "c2 ok");
    assert_no_password(&live, "a wrong and a right password");
}

#[test]
fn a_cancel_of_the_user_reaches_polkit_as_cancelled() {
    let s = setup("user_cancel", 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("c3".to_string(),));
    shows(&live, "question 1");
    live.click("cancel-button");
    begun(&s, &live, &format!("c3 err {CANCELLED}"));
}

#[test]
fn a_cancel_of_polkit_closes_the_question() {
    let s = setup("polkit_cancel", 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("c4".to_string(),));
    shows(&live, "question 1");
    test_call(&s, "Cancel", &("c4".to_string(),));
    shows(&live, "no question");
    begun(&s, &live, &format!("c4 err {CANCELLED}"));
}

#[test]
fn several_questions_wait_in_order() {
    let s = setup("two", 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("c5".to_string(),));
    shows(&live, "question 1");
    test_call(&s, "Begin", &("c6".to_string(),));
    shows(&live, "waiting 1");
    live.click("answer-right");
    printed(&live, "answer ok");
    begun(&s, &live, "c5 ok");
    shows(&live, "question 2");
    live.click("answer-right");
    begun(&s, &live, "c6 ok");
}

#[test]
fn another_agent_of_the_session_is_told_and_not_pushed_out() {
    let s = setup("other", 0);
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

#[test]
fn polkit_leaves_a_question_ends_and_the_agent_is_registered_again_when_it_returns() {
    let s = setup("leave", 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("c7".to_string(),));
    shows(&live, "question 1");
    test_call(&s, "Leave", &());
    begun(&s, &live, &format!("c7 err {CANCELLED}"));
    shows(&live, "no question");
    test_call(&s, "Return", &());
    until(&live, || s.shared.lock().expect("the state is free").registrations.len() == 2, "the agent registers again");
    agent_registered(&s, &live);
}

#[test]
fn a_hot_reload_ends_the_open_question_and_registers_cleanly_again() {
    let s = setup("reload", 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("c8".to_string(),));
    shows(&live, "question 1");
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

#[test]
fn the_end_of_the_shell_leaves_no_question_hanging() {
    let s = setup("end", 0);
    let live = start(&s, &program());
    agent_registered(&s, &live);
    test_call(&s, "Begin", &("c9".to_string(),));
    shows(&live, "question 1");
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
