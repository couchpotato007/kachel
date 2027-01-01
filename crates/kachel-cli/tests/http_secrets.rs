//! A secret of a request (a header value, the query, the fragment, the user part of an address) is in no output of a run:
//! not in stdout, stderr, the fake log, nor the answer of the inspector (ADR 0125, #342). The program asks for every kind of
//! answer: a success, a problem, a refused address and a callback that panics.
mod common;

use std::fs;
use std::process::Command;

const SECRETS: [&str; 6] =
    ["KEY-SECRET", "FRAG-SECRET", "HEADER-SECRET", "USER-SECRET", "MISSING-SECRET", "PANIC-SECRET"];

#[test]
fn a_secret_of_a_request_is_in_no_output_of_a_run() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("http_secrets");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    let program = r#"import "std/http"

pub fn main()
  http.get("https://weather.test/now?key=KEY-SECRET#FRAG-SECRET", [{name = "X-Token", value = "HEADER-SECRET"}], http.limits(), fn(r) show("ok", r) end)
  http.get("https://user:USER-SECRET@refused.test/x", [], http.limits(), fn(r) show("refused", r) end)
  http.get("https://missing.test/x?key=MISSING-SECRET", [], http.limits(), fn(r) show("missing", r) end)
  http.get("https://weather.test/now?key=PANIC-SECRET", [], http.limits(), fn(r) panic("the callback of the answer") end)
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
  {"method": "GET", "url": "https://weather.test/now?key=KEY-SECRET#FRAG-SECRET", "status": 200, "body": "{}", "after_ms": 0}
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
    assert!(stdout.contains("refused problem: invalid request"), "the refusal is not in the output: {stdout}");
    assert!(stdout.contains("missing problem: no connection"), "the problem is not in the output: {stdout}");
    assert!(log.contains("https://weather.test/now?..."), "the log does not show the address without the query: {log}");

    for secret in SECRETS {
        for (place, text) in [("stdout", stdout.as_ref()), ("stderr", stderr.as_ref()), ("fake log", log.as_str())] {
            assert!(!text.contains(secret), "{secret} is in the {place} of the run: {text}");
        }
    }
}
