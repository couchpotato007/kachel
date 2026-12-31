//! The tests of the check. PAM runs only with services of a temporary directory (`pam_start_confdir`): `pam_permit`,
//! `pam_deny` and `pam_exec` with a script of the test. The passwords are invented. Nothing here reads `/etc/pam.d`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::checker::Start;
use crate::pam::{readiness, refusal_text, service_for};
use crate::secret::{wipe, Secret};
use crate::{Answer, Checker, Refused};

/// A directory of the test with its own services; removed by the test that makes it.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let path = std::env::temp_dir().join(format!("kachel-lock-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the test directory");
        Dir(path)
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("a test file");
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A service whose only module is a script: it accepts the password `expected` (read from stdin, up to the NUL byte).
fn compare_service(dir: &Dir, service: &str, expected: &str) {
    let script = dir.file(
        &format!("{service}.sh"),
        &format!("#!/bin/sh\n[ \"$(tr '\\000' '\\n' | head -n 1)\" = '{expected}' ]\n"),
    );
    make_executable(&script);
    // pam_exec turns a failing script into PAM_SYSTEM_ERR; a password that is refused must be PAM_AUTH_ERR, as pam_unix gives.
    // So a failure goes on to pam_deny (requisite, PAM_AUTH_ERR); a success skips only that pam_deny.
    dir.file(
        service,
        &format!(
            "auth [success=1 default=ignore] pam_exec.so expose_authtok quiet {}\nauth requisite pam_deny.so\nauth required pam_permit.so\n",
            script.display()
        ),
    );
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("the script's mode");
}

/// Waits for the answer of the checker, at most 20 s (a PAM check takes the delay after a failure, a second or so).
fn answer_of(checker: &mut Checker) -> Answer {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(answer) = checker.try_answer() {
            return answer;
        }
        assert!(Instant::now() < deadline, "no answer within 20 s");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn text_of(answer: &Answer) -> &str {
    match answer {
        Ok(_) => "granted",
        Err(refused) => refused.text(),
    }
}

#[test]
fn right_then_wrong_then_right_again_with_a_compare_service() {
    let dir = Dir::new("compare");
    compare_service(&dir, "kachel-test-compare", "tango-42");
    let mut checker = Checker::for_test(Start::Confdir(dir.0.clone()), "kachel-test-compare", || {});

    checker.check("tango-42".to_string()).expect("the first check starts");
    assert!(answer_of(&mut checker).is_ok(), "the right password is granted");

    checker.check("wrong-7".to_string()).expect("the second check starts");
    let answer = answer_of(&mut checker);
    assert_eq!(text_of(&answer), "wrong password");

    checker.check("tango-42".to_string()).expect("the third check starts");
    assert!(answer_of(&mut checker).is_ok(), "the right password is granted again");
}

#[test]
fn a_missing_service_is_refused_with_the_text_of_a_failed_check() {
    let dir = Dir::new("missing");
    let mut checker = Checker::for_test(Start::Confdir(dir.0.clone()), "kachel-test-missing", || {});

    checker.check("tango-42".to_string()).expect("the check starts");
    let answer = answer_of(&mut checker);
    assert!(
        text_of(&answer).starts_with("the password cannot be checked: "),
        "a missing service is not a wrong password: {:?}",
        text_of(&answer)
    );
}

#[test]
fn permit_grants_and_deny_refuses_as_wrong_password() {
    let dir = Dir::new("permit");
    dir.file("kachel-test-permit", "auth required pam_permit.so\n");
    dir.file("kachel-test-deny", "auth required pam_deny.so\n");

    let mut permit = Checker::for_test(Start::Confdir(dir.0.clone()), "kachel-test-permit", || {});
    permit.check("any-text".to_string()).expect("the check starts");
    assert!(answer_of(&mut permit).is_ok());

    let mut deny = Checker::for_test(Start::Confdir(dir.0.clone()), "kachel-test-deny", || {});
    deny.check("any-text".to_string()).expect("the check starts");
    assert_eq!(text_of(&answer_of(&mut deny)), "wrong password");
}

#[test]
fn a_second_check_while_one_runs_is_refused() {
    let dir = Dir::new("busy");
    let gate = dir.0.join("gate");
    let script = dir.file(
        "busy.sh",
        &format!(
            "#!/bin/sh\nwhile [ ! -f '{}' ]; do sleep 0.05; done\n[ \"$(tr '\\000' '\\n' | head -n 1)\" = 'tango-42' ]\n",
            gate.display()
        ),
    );
    make_executable(&script);
    dir.file("kachel-test-busy", &format!("auth required pam_exec.so expose_authtok quiet {}\n", script.display()));
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut checker = Checker::for_test(Start::Confdir(dir.0.clone()), "kachel-test-busy", move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    checker.check("tango-42".to_string()).expect("the first check starts");
    assert!(checker.check("tango-42".to_string()).is_err(), "a second check while one runs is refused");

    std::fs::write(&gate, b"").expect("the gate");
    let deadline = Instant::now() + Duration::from_secs(20);
    while wakes.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "no wake within 20 s");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(checker.check("tango-42".to_string()).is_err(), "an answer that nobody took is still a running check");
    assert!(answer_of(&mut checker).is_ok(), "the first check still ends with its answer");
    checker.check("tango-42".to_string()).expect("a check starts once the first has answered");
    assert!(answer_of(&mut checker).is_ok());
}

#[test]
fn a_password_with_a_nul_byte_is_refused_without_a_call() {
    // The service does not exist: a call would answer with "cannot be checked", not with "wrong password".
    let dir = Dir::new("nul");
    let mut checker = Checker::for_test(Start::Confdir(dir.0.clone()), "kachel-test-nothing", || {});
    checker.check("tan\0go".to_string()).expect("the check starts");
    assert_eq!(text_of(&answer_of(&mut checker)), "wrong password");
}

#[test]
fn the_wake_callback_runs_when_the_answer_is_there() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut checker = Checker::fake("tango-42", move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    checker.check("tango-42".to_string()).expect("the check starts");
    assert!(answer_of(&mut checker).is_ok());
    // The wake comes after the answer, so the answer may be taken first.
    let deadline = Instant::now() + Duration::from_secs(20);
    while wakes.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "no wake within 20 s");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
}

#[test]
fn the_fake_accepts_exactly_its_password() {
    let mut checker = Checker::fake("tango-42", || {});
    checker.check("tango-4".to_string()).expect("the check starts");
    let answer = checker.try_answer().expect("the answer of the fake is there at once");
    assert_eq!(text_of(&answer), "wrong password");
    checker.check("tango-42".to_string()).expect("the check starts");
    assert!(answer_of(&mut checker).is_ok());
}

#[test]
fn the_service_is_kachel_only_when_its_file_is_there() {
    let kachel_in_etc = |path: &Path| path == Path::new("/etc/pam.d/kachel");
    let kachel_in_usr = |path: &Path| path == Path::new("/usr/lib/pam.d/kachel");
    assert_eq!(service_for(kachel_in_etc), "kachel");
    assert_eq!(service_for(kachel_in_usr), "kachel");
    assert_eq!(service_for(|_| false), "login");
}

#[test]
fn a_machine_that_would_refuse_every_password_is_not_ready() {
    let nix = Path::new("/nix/store/abc-linux-pam/lib/libpam.so.0");
    let system = Path::new("/usr/lib/libpam.so.0");
    let helper = |path: &Path| path == Path::new("/run/wrappers/bin/unix_chkpwd");
    let login = |path: &Path| path == Path::new("/etc/pam.d/login");
    let kachel = |path: &Path| path == Path::new("/usr/lib/pam.d/kachel");
    assert!(readiness(system, login).is_ok());
    assert!(readiness(system, kachel).is_ok());
    assert!(readiness(nix, |path| helper(path) || login(path)).is_ok(), "NixOS");
    assert!(readiness(nix, login).unwrap_err().text().contains("unix_chkpwd"), "the package of Nix on another system");
    assert!(readiness(system, |_| false).unwrap_err().text().contains("neither"), "no service");
}

#[test]
fn the_refusal_texts_follow_the_pam_codes() {
    assert_eq!(refusal_text(7, || "x".into()), "wrong password");
    assert_eq!(refusal_text(10, || "x".into()), "wrong password");
    assert_eq!(refusal_text(8, || "x".into()), "wrong password");
    assert_eq!(refusal_text(11, || "x".into()), "too many attempts");
    assert_eq!(refusal_text(19, || "Conversation error".into()), "the password cannot be checked: Conversation error");
}

#[test]
fn a_library_that_does_not_exist_is_a_refusal_with_its_name() {
    let refused: Refused = crate::pam::load("libkachel-lock-missing.so.0").err().expect("no library");
    assert_eq!(refused.text(), "the password cannot be checked: libkachel-lock-missing.so.0 cannot be loaded");
}

#[test]
fn wiping_zeroes_every_byte() {
    let mut bytes = b"tango-42".to_vec();
    wipe(&mut bytes);
    assert!(bytes.iter().all(|&byte| byte == 0));
}

#[test]
fn the_password_is_not_in_its_debug_text() {
    let secret = Secret::new("tango-42".to_string());
    assert!(!format!("{secret:?}").contains("tango"));
    assert_eq!(secret.bytes(), b"tango-42");
}

/// A module that hangs does not keep the lock at "checking": the check is refused at its limit and the next one can start. The
/// late grant of the first is dropped: it opens nothing.
#[test]
fn a_check_without_an_answer_is_refused_at_its_limit_and_its_late_grant_is_dropped() {
    let mut checker = Checker::slow(Duration::from_millis(400), Duration::from_millis(50));
    checker.check("x".to_string()).expect("no check runs");
    let Err(refused) = answer_of(&mut checker) else { panic!("the limit refuses the check") };
    assert!(refused.text().contains("no answer in"), "{}", refused.text());
    std::thread::sleep(Duration::from_millis(600));
    assert!(checker.try_answer().is_none(), "the late grant is dropped");
    checker.check("x".to_string()).expect("a new check can start");
    assert!(answer_of(&mut checker).is_err(), "the new check has its own limit");
}
