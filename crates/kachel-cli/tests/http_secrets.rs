//! A secret of a request (a header value, the query, the fragment, the user part of an address) is in no output of a run:
//! not in stdout, stderr, the fake log, nor the answers of the inspector (ADR 0125, #342). The program asks for every kind of
//! answer: a success, a problem, a refused address and a callback that panics. The inspector is asked while a request waits,
//! and after the requests have ended.
mod common;

use std::fs;
use std::process::Command;

use common::live::Live;
use serde_json::json;

const SECRETS: [&str; 8] = [
    "KEY-SECRET",
    "FRAG-SECRET",
    "HEADER-SECRET",
    "USER-SECRET",
    "MISSING-SECRET",
    "PANIC-SECRET",
    "BODY-SECRET",
    "PW/ONE?TWO#THREE",
];

#[test]
fn a_secret_of_a_request_is_in_no_output_of_a_run() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("http_secrets");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    let program = r#"import "std/http"

pub fn main()
  http.get("https://weather.test/now?key=KEY-SECRET#FRAG-SECRET", [{name = "X-Token", value = "HEADER-SECRET"}], http.limits(), fn(r) show("ok", r) end)
  http.get("https://user:PW/ONE?TWO#THREE@refused.test/x", [], http.limits(), fn(r) show("refused", r) end)
  http.get("https://missing.test/x?key=MISSING-SECRET", [], http.limits(), fn(r) show("missing", r) end)
  http.get("https://weather.test/now?key=PANIC-SECRET", [], http.limits(), fn(r) panic("the callback of the answer") end)
  http.send(http.Post, "https://weather.test/set?key=KEY-SECRET#FRAG-SECRET", [{name = "X-Token", value = "HEADER-SECRET"}], http.Text("BODY-SECRET"), http.limits(), fn(r) show("sent", r) end)
  http.send(http.Put, "http://192.168.1.20/set?key=KEY-SECRET", [{name = "X-Token", value = "HEADER-SECRET"}], http.Json("\{\"token\": \"BODY-SECRET\"}"), http.limits(), fn(r) show("lan", r) end)
  print("started")
end

fn show(label: string, r: Result[http.Response, http.Problem])
  match r
    Ok(res) => print("{label} {res.status} {res.body}")
    Err(p) => print("{label} problem: {p.text}")
  end
end
"#;
    fs::write(dir.join("main.kl"), program).expect("the program can be written");
    let fake = r#"{"answers": [
  {"method": "GET", "url": "https://weather.test/now?key=KEY-SECRET#FRAG-SECRET", "status": 200, "body": "{}", "after_ms": 0},
  {"method": "POST", "url": "https://weather.test/set?key=KEY-SECRET#FRAG-SECRET", "sent": "BODY-SECRET", "status": 200, "body": "ok", "after_ms": 0},
  {"method": "PUT", "url": "http://192.168.1.20/set?key=KEY-SECRET", "sent": "{\"token\": \"BODY-SECRET\"}", "address": "192.168.1.20", "status": 200, "body": "ok", "after_ms": 0}
]}"#;
    fs::write(dir.join("http.json"), fake).expect("the fake can be written");

    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .env("VK_ICD_FILENAMES", common::lavapipe_icd())
        .args(["run", "--headless", "--fake", "http=http.json", "--fake-log", "http.log", "main.kl"])
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(&dir)
        .output()
        .expect("kachel runs");
    let log = fs::read_to_string(dir.join("http.log")).expect("the fake log is written");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    // The run did what the test needs: one answer, the problems and the refusal, and the panic of the callback.
    assert!(stdout.contains("ok 200 {}"), "the answer is not in the output: {stdout}");
    assert!(
        stdout.contains("sent 200 ok") && stdout.contains("lan 200 ok"),
        "the answers to the bodies are not in the output: {stdout}"
    );
    assert!(stdout.contains("refused problem: invalid request"), "the refusal is not in the output: {stdout}");
    assert!(stdout.contains("missing problem: no connection"), "the problem is not in the output: {stdout}");
    assert!(log.contains("https://weather.test/now?..."), "the log does not show the address without the query: {log}");

    for secret in SECRETS {
        for (place, text) in [("stdout", stdout.as_ref()), ("stderr", stderr.as_ref()), ("fake log", log.as_str())] {
            assert!(!text.contains(secret), "{secret} is in the {place} of the run: {text}");
        }
    }
}

const BAR: &str = r#"import "kachel/shell"
import "std/http"

component Bar()
  http.get("https://weather.test/now?key=KEY-SECRET#FRAG-SECRET", [{name = "X-Token", value = "HEADER-SECRET"}], http.limits(), fn(r) show("ok", r) end)
  http.get("https://user:PW/ONE?TWO#THREE@refused.test/x", [], http.limits(), fn(r) show("refused", r) end)
  http.get("https://missing.test/x?key=MISSING-SECRET", [], http.limits(), fn(r) show("missing", r) end)
  http.get("https://weather.test/now?key=PANIC-SECRET", [], http.limits(), fn(r) panic("the callback of the answer") end)
  http.send(http.Post, "https://weather.test/set?key=KEY-SECRET#FRAG-SECRET", [{name = "X-Token", value = "HEADER-SECRET"}], http.Text("BODY-SECRET"), http.limits(), fn(r) show("sent", r) end)
  Text { id = "label", text = "bar" }
end

fn show(label: string, r: Result[http.Response, http.Problem])
  match r
    Ok(res) => print("{label} {res.status} {res.body}")
    Err(p) => print("{label} problem: {p.text}")
  end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

#[test]
fn the_inspector_holds_no_secret_of_a_request() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("http_secrets_inspector");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    fs::write(dir.join("clock.json"), r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:05:00Z"}"#)
        .expect("the clock can be written");
    fs::write(
        dir.join("http.json"),
        r#"{"answers": [{"method": "GET", "url": "https://weather.test/now?key=KEY-SECRET#FRAG-SECRET", "status": 200, "body": "{}", "after_ms": 5000}]}"#,
    )
    .expect("the fake can be written");

    let live = Live::start_with_args(&dir, BAR, None, &["--fake", "time=clock.json", "--fake", "http=http.json"]);
    // The slow answer waits for the clock: the inspector lists it as waiting or running, with its address shown and no query.
    let waiting = live.call("http.requests", json!({})).to_string();
    let tree_waiting = live.call("tree", json!({})).to_string();
    assert!(waiting.contains("https://weather.test/now?..."), "the slow request is not listed: {waiting}");
    assert!(waiting.contains("\"state\":\"waiting\"") || waiting.contains("\"state\":\"running\""), "{waiting}");
    live.call("clock.advance", json!({"by": 6000}));
    live.wait_for(|| !live.call("http.requests", json!({})).to_string().contains("waiting"), "the requests to end");
    let ended = live.call("http.requests", json!({})).to_string();
    let tree_ended = live.call("tree", json!({})).to_string();
    assert!(ended.contains("\"state\":\"answered\""), "the answer is not listed: {ended}");
    assert!(ended.contains("\"state\":\"problem\""), "the problems are not listed: {ended}");
    assert!(ended.contains("\"status\":200"), "the status of the answer is not listed: {ended}");

    let stderr = live.stderr();
    for secret in SECRETS {
        for (place, text) in [
            ("the waiting requests", waiting.as_str()),
            ("the tree while waiting", tree_waiting.as_str()),
            ("the ended requests", ended.as_str()),
            ("the tree after the requests", tree_ended.as_str()),
            ("stderr", stderr.as_str()),
        ] {
            assert!(!text.contains(secret), "{secret} is in {place}: {text}");
        }
    }
}
