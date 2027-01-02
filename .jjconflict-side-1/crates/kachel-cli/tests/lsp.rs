//! `kachel lsp` (#203, ADR 0086) as a process: the protocol over stdin and stdout, the unsaved buffers of the overlay, the
//! roots of the projects, the positions in UTF-16, the quick fixes and the changes on disk. Every wait has a time limit.
//! The temporary directories are removed when a test ends.

use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const TIME_LIMIT: Duration = Duration::from_secs(20);

/// A directory of its own under the temporary directory (`dev.sh` points that into the checkout), removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("kachel-lsp-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        // The server names files by their canonical path, so the test does too.
        TempDir(fs::canonicalize(&dir).expect("canonical temp dir"))
    }

    /// The `XDG_CACHE_HOME` of the servers of this test: the embedded standard files are written there.
    fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }

    /// Writes `text` to `name` below the directory (creating its directories).
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        fs::write(&path, text).expect("a file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn uri_of(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// A server process with a reader thread that sends every message it writes.
struct Client {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    /// Messages that were read but not asked for yet.
    pending: Vec<Value>,
    next_id: i64,
}

impl Client {
    /// A server whose `XDG_CACHE_HOME` is `cache`.
    fn start(cache: &Path) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kachel"))
            .arg("lsp")
            .env("XDG_CACHE_HOME", cache)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("kachel lsp starts");
        let stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || loop {
            let mut length = None;
            loop {
                let mut line = String::new();
                match stdout.read_line(&mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some(n) = line.strip_prefix("Content-Length: ") {
                    length = n.parse::<usize>().ok();
                }
            }
            let Some(length) = length else { return };
            let mut body = vec![0u8; length];
            if stdout.read_exact(&mut body).is_err() {
                return;
            }
            if let Ok(value) = serde_json::from_slice::<Value>(&body) {
                if sender.send(value).is_err() {
                    return;
                }
            }
        });
        Client { child, stdin, messages, pending: Vec::new(), next_id: 1 }
    }

    fn send_raw(&mut self, body: &[u8]) {
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len()).expect("header");
        self.stdin.write_all(body).expect("body");
        self.stdin.flush().expect("flush");
    }

    fn send(&mut self, value: &Value) {
        self.send_raw(value.to_string().as_bytes());
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    /// Sends a request and returns its response (the whole message).
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.wait_for(|m| m["id"] == json!(id))
    }

    /// The first message that `wants` accepts, from the pending ones or the server.
    fn wait_for(&mut self, wants: impl Fn(&Value) -> bool) -> Value {
        if let Some(i) = self.pending.iter().position(&wants) {
            return self.pending.remove(i);
        }
        let deadline = Instant::now() + TIME_LIMIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self
                .messages
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no wanted message within the time limit; pending: {:?}", self.pending));
            if wants(&message) {
                return message;
            }
            self.pending.push(message);
        }
    }

    /// The diagnostics of the next `publishDiagnostics` for `uri` whose `version` is `version` (`null`, that is no version,
    /// for a file that is not open).
    fn publish(&mut self, uri: &str, version: Value) -> Vec<Value> {
        let message = self.wait_for(|m| {
            m["method"] == "textDocument/publishDiagnostics"
                && m["params"]["uri"] == json!(uri)
                && m["params"]["version"] == version
        });
        message["params"]["diagnostics"].as_array().expect("an array").clone()
    }

    fn initialize(&mut self, roots: &[&Path]) -> Value {
        let roots: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
        let response = self.request(
            "initialize",
            json!({"processId": null, "rootUri": null, "capabilities": {}, "initializationOptions": {"roots": roots}}),
        );
        self.notify("initialized", json!({}));
        response
    }

    fn open(&mut self, path: &Path, text: &str, version: i64) {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri_of(path), "languageId": "kachel", "version": version, "text": text}}),
        );
    }

    fn change(&mut self, path: &Path, text: &str, version: i64) {
        self.notify(
            "textDocument/didChange",
            json!({"textDocument": {"uri": uri_of(path), "version": version}, "contentChanges": [{"text": text}]}),
        );
    }

    /// Sends `shutdown` and `exit`, and returns the exit status of the process.
    fn shutdown(mut self) -> ExitStatus {
        self.request("shutdown", json!(null));
        self.notify("exit", json!(null));
        self.wait_exit()
    }

    fn wait_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + TIME_LIMIT;
        loop {
            if let Some(status) = self.child.try_wait().expect("wait") {
                return status;
            }
            assert!(Instant::now() < deadline, "the server did not exit");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn code_of(diagnostic: &Value) -> &str {
    diagnostic["code"].as_str().expect("a code")
}

/// The UTF-16 length of `text`, as LSP counts a column.
fn utf16(text: &str) -> usize {
    text.encode_utf16().count()
}

#[test]
fn handshake_and_exit_code_zero_after_shutdown() {
    let dir = TempDir::new("handshake_and_exit_c");
    let mut client = Client::start(&dir.cache());
    let response = client.initialize(&[]);
    assert_eq!(response["result"]["capabilities"]["textDocumentSync"]["change"], json!(1));
    assert_eq!(response["result"]["capabilities"]["textDocumentSync"]["openClose"], json!(true));
    assert_eq!(response["result"]["serverInfo"]["name"], json!("kachel"));
    assert!(response["result"]["serverInfo"]["version"].is_string());
    assert!(!response["result"]["capabilities"]["codeActionProvider"].is_null());
    let status = client.shutdown();
    assert_eq!(status.code(), Some(0));
}

#[test]
fn unknown_request_is_method_not_found_and_exit_without_shutdown_is_one() {
    let dir = TempDir::new("unknown_request_is_m");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    let response = client.request("textDocument/nonsense", json!({}));
    assert_eq!(response["error"]["code"], json!(-32601));
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit().code(), Some(1));
}

#[test]
fn request_before_initialize_is_refused() {
    let dir = TempDir::new("request_before_initi");
    let mut client = Client::start(&dir.cache());
    let response = client.request("shutdown", json!(null));
    assert_eq!(response["error"]["code"], json!(-32002));
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit().code(), Some(1));
}

#[test]
fn invalid_json_is_a_parse_error() {
    let dir = TempDir::new("invalid_json_is_a_pa");
    let mut client = Client::start(&dir.cache());
    client.send_raw(b"{not json");
    let response = client.wait_for(|m| m["error"]["code"] == json!(-32700));
    assert_eq!(response["error"]["code"], json!(-32700));
    client.initialize(&[]);
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn unsaved_type_error_appears_and_disappears_without_a_save() {
    let dir = TempDir::new("unsaved");
    let path = dir.write("lone.kl", "fn f()\n  let x: int = 1\n  print(x)\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, "fn f()\n  let x: int = true\n  print(x)\nend\n", 1);
    let errors = client.publish(&uri_of(&path), json!(1));
    assert!(!errors.is_empty(), "the unsaved error is reported");
    assert_eq!(errors[0]["source"], json!("kachel"));
    client.change(&path, "fn f()\n  let x: int = 1\n  print(x)\nend\n", 2);
    assert!(client.publish(&uri_of(&path), json!(2)).is_empty(), "the fixed text has no error");
    assert_eq!(fs::read_to_string(&path).unwrap(), "fn f()\n  let x: int = 1\n  print(x)\nend\n", "nothing was saved");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn unsaved_change_in_a_package_reaches_the_file_that_imports_it() {
    let dir = TempDir::new("import");
    let main = dir.write("main.kl", "import \"geo\"\n\nfn main()\n  print(geo.size())\nend\n");
    let shapes = dir.write("geo/shapes.kl", "pub fn size(): int\n  1\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[&dir.0]);
    client.open(&main, &fs::read_to_string(&main).unwrap(), 1);
    // `main.kl` is open, the package `geo` is not: the unsaved change of `geo` is seen in `main.kl`.
    client.open(&shapes, "pub fn size(n: int): int\n  n\nend\n", 1);
    let errors = client.publish(&uri_of(&main), json!(1));
    assert!(!errors.is_empty(), "the call in main.kl no longer fits geo");
    client.change(&shapes, "pub fn size(): int\n  1\nend\n", 2);
    assert!(client.publish(&uri_of(&main), json!(1)).is_empty());
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn new_unsaved_file_is_part_of_its_package() {
    let dir = TempDir::new("new-file");
    let main = dir.write("main.kl", "fn main()\n  print(helper())\nend\n");
    let extra = dir.0.join("extra.kl");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[&dir.0]);
    client.open(&main, &fs::read_to_string(&main).unwrap(), 1);
    assert!(!client.publish(&uri_of(&main), json!(1)).is_empty(), "helper is unknown");
    client.open(&extra, "pub fn helper(): int\n  1\nend\n", 1);
    assert!(client.publish(&uri_of(&main), json!(1)).is_empty(), "helper comes from the unsaved file");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn two_roots_are_two_projects() {
    let dir = TempDir::new("two-roots");
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    let a_main = dir.write("a/main.kl", "fn main()\n  print(1)\nend\n");
    let b_main = dir.write("b/main.kl", "fn main()\n  print(2)\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[&a, &b]);
    client.open(&a_main, "fn main()\n  let x: int = true\n  print(x)\nend\n", 1);
    client.open(&b_main, &fs::read_to_string(&b_main).unwrap(), 1);
    assert!(!client.publish(&uri_of(&a_main), json!(1)).is_empty());
    // b's own error is reported for b, and a's error is not in b's list.
    client.change(&b_main, "fn main()\n  let y: int = true\n  print(y)\nend\n", 2);
    let b_errors = client.publish(&uri_of(&b_main), json!(2));
    assert!(!b_errors.is_empty());
    assert!(b_errors.iter().all(|e| e["relatedInformation"][0]["location"]["uri"] != json!(uri_of(&a_main))));
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn change_on_disk_of_a_file_that_is_not_open_is_noticed() {
    let dir = TempDir::new("disk");
    let main = dir.write("main.kl", "import \"geo\"\n\nfn main()\n  print(geo.size())\nend\n");
    let shapes = dir.write("geo/shapes.kl", "pub fn size(): int\n  1\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[&dir.0]);
    client.open(&main, &fs::read_to_string(&main).unwrap(), 1);
    fs::write(&shapes, "pub fn size(n: int): int\n  n\nend\n").unwrap();
    let errors = client.publish(&uri_of(&main), json!(1));
    assert!(!errors.is_empty(), "the file on disk changed under the open main.kl");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn several_changes_in_a_row_give_the_diagnostics_of_the_last_text() {
    let dir = TempDir::new("burst");
    let path = dir.write("lone.kl", "fn f()\n  print(1)\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, "fn f()\n  print(1)\nend\n", 1);
    // Six changes in a row: the check runs once, for the last text. Its error is on line 3, the errors of the
    // intermediate texts (line 2) must not be published.
    for version in 2..=6 {
        client.change(&path, &format!("fn f()\n  let x: int = true\n  print(x) -- {version}\nend\n"), version);
    }
    client.change(&path, "fn f()\n  print(1)\n  let y: int = \"s\"\nend\n", 7);
    let errors = client.publish(&uri_of(&path), json!(7));
    assert_eq!(errors.len(), 1, "one error, of the last text: {errors:?}");
    assert_eq!(errors[0]["range"]["start"]["line"], json!(2));
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn syntax_error_is_reported_in_the_open_file() {
    let dir = TempDir::new("syntax");
    let path = dir.write("lone.kl", "fn f()\n  print(1)\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, "fn f(\n  print(1)\n", 1);
    let errors = client.publish(&uri_of(&path), json!(1));
    assert!(!errors.is_empty(), "the syntax error is reported");
    assert!(errors.iter().all(|e| code_of(e).starts_with('E')));
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn positions_count_utf16_units_after_non_ascii_text() {
    let dir = TempDir::new("utf16");
    // `ä` is one UTF-16 unit, the emoji two; the error is the `"x"` after them on the same line.
    let text = "fn f()\n  let pair = (\"ä😀\", 1 == \"x\")\n  print(pair)\nend\n";
    let path = dir.write("lone.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let errors = client.publish(&uri_of(&path), json!(1));
    assert!(!errors.is_empty(), "the comparison of an int and a string is an error");
    let line = "  let pair = (\"ä😀\", 1 == ";
    let start = utf16(line);
    let range = &errors[0]["range"];
    assert_eq!(range["start"]["line"], json!(1), "the error is on the second line");
    assert_eq!(range["start"]["character"], json!(start), "the column counts UTF-16 units");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn quick_fix_offers_the_fix_and_its_edit_removes_the_diagnostic() {
    let dir = TempDir::new("quickfix");
    let text = "component Pad()\n  Box { paddng = 4px, radus = 2px, Text { text = \"hi\" } }\nend\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let errors = client.publish(&uri_of(&path), json!(1));
    let first =
        errors.iter().find(|e| e["message"].as_str().is_some_and(|m| m.contains("paddng"))).expect("paddng").clone();
    let response = client.request(
        "textDocument/codeAction",
        json!({"textDocument": {"uri": uri_of(&path)}, "range": first["range"], "context": {"diagnostics": [first]}}),
    );
    let actions = response["result"].as_array().expect("actions").clone();
    assert_eq!(actions.len(), 1, "one fix for the diagnostic: {actions:?}");
    assert_eq!(actions[0]["kind"], json!("quickfix"));
    let edits = actions[0]["edit"]["changes"][uri_of(&path)].as_array().expect("edits").clone();
    assert_eq!(edits[0]["newText"], json!("padding"));
    // Apply the edit to the text by hand, as the editor does.
    let fixed = text.replacen("paddng", "padding", 1);
    client.change(&path, &fixed, 2);
    let after = client.publish(&uri_of(&path), json!(2));
    assert!(after.iter().all(|e| !e["message"].as_str().unwrap_or("").contains("paddng")));
    assert!(after.len() < errors.len(), "one diagnostic fewer");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn bad_request_is_answered_and_the_server_lives() {
    // A request with an unusable URI gets an error answer; the server is still there afterwards.
    let dir = TempDir::new("bad_request");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    let response = client.request("textDocument/codeAction", json!({"textDocument": {"uri": "not a uri"}}));
    assert!(response.get("error").is_some() || response.get("result").is_some());
    let again = client.request("shutdown", json!(null));
    assert!(again.get("result").is_some());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit().code(), Some(0));
}

#[test]
fn a_file_on_its_own_is_checked_apart_from_a_file_with_the_same_name() {
    // Neither directory has a `main.kl`, so each file is a project of its own: each reports its own error only.
    let dir = TempDir::new("alone-same-name");
    let one = dir.write("one/lone.kl", "fn f()\n  print(1)\nend\n");
    let two = dir.write("two/lone.kl", "fn f()\n  print(2)\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&one, "fn f()\n  let x: int = true\n  print(x)\nend\n", 1);
    client.open(&two, "fn f()\n  let x: int = \"s\"\n  print(x)\nend\n", 1);
    let first = client.publish(&uri_of(&one), json!(1));
    let second = client.publish(&uri_of(&two), json!(1));
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_eq!(first[0]["message"], json!("expected int, found bool"));
    assert_eq!(second[0]["message"], json!("expected int, found string"));
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn an_open_file_shows_the_diagnostics_of_its_own_project_only() {
    // `tools` is a project below another one. Seen from the outer root its import `geo` does not exist.
    let dir = TempDir::new("nested");
    let outer = dir.write("main.kl", "fn main()\n  print(1)\nend\n");
    let text = "import \"geo\"\n\nfn main()\n  print(geo.size())\nend\n";
    let inner = dir.write("tools/main.kl", text);
    dir.write("tools/geo/geo.kl", "pub fn size(): int\n  1\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&inner, text, 1);
    client.open(&outer, &fs::read_to_string(&outer).unwrap(), 1);
    client.change(&inner, &text.replace("geo.size()", "geo.size() + true"), 2);
    let errors = client.publish(&uri_of(&inner), json!(2));
    assert_eq!(errors.len(), 1, "the type error, without the import error of the outer project: {errors:?}");
    assert_eq!(errors[0]["range"]["start"]["line"], json!(3));
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn an_unsaved_main_kl_makes_the_directory_a_project() {
    let dir = TempDir::new("new-main");
    let text = "fn a()\n  print(helper())\nend\n";
    let a = dir.write("a.kl", text);
    dir.write("b.kl", "fn helper(): int\n  1\nend\n");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&a, text, 1);
    assert!(!client.publish(&uri_of(&a), json!(1)).is_empty(), "a file on its own does not see b.kl");
    client.open(&dir.0.join("main.kl"), "fn main()\n  a()\nend\n", 1);
    assert!(client.publish(&uri_of(&a), json!(1)).is_empty(), "the project has b.kl");
    client.change(&a, "fn a()\n  print(helper() + true)\nend\n", 2);
    let errors = client.publish(&uri_of(&a), json!(2));
    assert_eq!(errors.len(), 1, "the project of its own is gone: {errors:?}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn a_directory_moved_into_the_project_is_noticed() {
    let dir = TempDir::new("moved");
    let text = "import \"geo\"\n\nfn main()\n  print(geo.size())\nend\n";
    let main = dir.write("project/main.kl", text);
    dir.write("outside/geo.kl", "pub fn size(): int\n  1\nend\n");
    let mut client = Client::start(&dir.cache());
    // A root with a slash at its end names the same files.
    client.initialize(&[&dir.0.join("project/")]);
    client.open(&main, text, 1);
    assert!(!client.publish(&uri_of(&main), json!(1)).is_empty(), "there is no geo yet");
    fs::rename(dir.0.join("outside"), dir.0.join("project/geo")).unwrap();
    assert!(client.publish(&uri_of(&main), json!(1)).is_empty(), "geo is there now");
    assert_eq!(client.shutdown().code(), Some(0));
}

/// The LSP position of the first `needle` of `text`, 0-based line and UTF-16 column.
fn at(text: &str, needle: &str) -> Value {
    let byte = text.find(needle).unwrap_or_else(|| panic!("`{needle}` is in the text"));
    let before = &text[..byte];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    json!({"line": line, "character": utf16(&before[start..])})
}

/// The `result` of a request of the document `path` at `position`.
fn at_document(client: &mut Client, method: &str, path: &Path, position: Value) -> Value {
    client.request(method, json!({"textDocument": {"uri": uri_of(path)}, "position": position}))["result"].clone()
}

/// The `window/showMessage` the server sent (the text of its message).
fn shown(client: &mut Client) -> String {
    let message = client.wait_for(|m| m["method"] == "window/showMessage");
    assert_eq!(message["params"]["type"], json!(3), "an information message");
    message["params"]["message"].as_str().expect("a text").to_string()
}

#[test]
fn hover_shows_signature_doc_and_package_of_a_name() {
    let dir = TempDir::new("hover");
    let text =
        "import \"std/str\"\nimport \"kachel/niri\"\n\n--- Doubles a number.\nfn twice(n: int): int\n  n * 2\nend\n\n\
                let total = twice(2)\nlet big = str.len(\"\u{1F600}\") + twice(3)\n\n\
                component Pad()\n  Box { padding = 4px, Text { text = str.trim(\"  x  \") } }\nend\n\n\
                let windows = niri.workspaces\n\
                fn run(): int\n  let inner = twice(2)\n  inner\nend\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let hover_of = |client: &mut Client, needle: &str| {
        let hover = at_document(client, "textDocument/hover", &path, at(text, needle));
        hover["contents"]["value"].as_str().unwrap_or_else(|| panic!("a hover at {needle}: {hover}")).to_string()
    };
    // A function with a doc comment: its source signature and its doc.
    let on_twice = hover_of(&mut client, "twice(2)");
    assert!(on_twice.contains("```kachel\nfn twice(n: int): int\n```"), "{on_twice}");
    assert!(on_twice.contains("Doubles a number."), "{on_twice}");
    // A local binding with an inferred type shows the type.
    let on_inner = hover_of(&mut client, "inner = twice");
    assert!(on_inner.contains("inner: int"), "{on_inner}");
    // A name of a standard package: its package in italics.
    assert!(hover_of(&mut client, "trim(").contains("*std/str*"));
    // A name of `kachel/niri`.
    assert!(hover_of(&mut client, "workspaces").contains("*kachel/niri*"));
    // A property of a built-in element.
    assert!(hover_of(&mut client, "padding = 4px").contains("padding"));
    // A function after an emoji in the same line: the range starts at the UTF-16 column of the name.
    let hover = at_document(&mut client, "textDocument/hover", &path, at(text, "twice(3)"));
    let line = text.lines().find(|l| l.contains("twice(3)")).expect("the line");
    let column = utf16(&line[..line.find("twice(3)").expect("the call")]);
    assert_eq!(hover["range"]["start"]["character"], json!(column), "{hover}");
    assert_eq!(hover["range"]["end"]["character"], json!(column + "twice".len()), "{hover}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn completion_knows_a_package_and_a_name_that_was_just_typed() {
    let dir = TempDir::new("completion");
    let text = "import \"std/math\"\n\nlet wrong: int = true\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    let capabilities = client.initialize(&[]);
    assert_eq!(capabilities["result"]["capabilities"]["completionProvider"]["triggerCharacters"], json!(["."]));
    client.open(&path, text, 1);
    // Typed without a save, with an error above and an unfinished name at the cursor.
    let typed = format!("{text}\nfn f()\n  let fresh_name = 1\n  let a = math.\n  fresh\nend\n");
    client.change(&path, &typed, 2);
    let position = |needle: &str| {
        let mut position = at(&typed, needle);
        position["character"] = json!(position["character"].as_u64().expect("a column") + needle.len() as u64);
        position
    };
    let members = at_document(&mut client, "textDocument/completion", &path, position("let a = math."));
    let items = members["items"].as_array().expect("a list");
    let sqrt = items.iter().find(|i| i["label"] == "sqrt").unwrap_or_else(|| panic!("`sqrt` in {members}"));
    assert_eq!(sqrt["kind"], json!(3), "a function: {sqrt}");
    assert!(sqrt["detail"].as_str().is_some_and(|d| d.contains("sqrt")), "its type: {sqrt}");
    assert!(sqrt["documentation"]["value"].as_str().is_some_and(|d| !d.is_empty()), "its doc: {sqrt}");
    assert!(items.iter().all(|i| i["label"] != "fresh_name"), "only the contents of the package: {members}");
    let locals = at_document(&mut client, "textDocument/completion", &path, position("  fresh\n".trim_end()));
    assert_eq!(locals["items"][0]["label"], json!("fresh_name"), "{locals}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn signature_help_marks_the_parameter_after_a_pipe() {
    let dir = TempDir::new("signature");
    let text = "--- Joins.\nfn join(a: string, b: string): string\n  a .. b\nend\n\nlet joined = \"a\" |> join(\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    let capabilities = client.initialize(&[])["result"]["capabilities"].clone();
    assert_eq!(capabilities["signatureHelpProvider"]["triggerCharacters"], json!(["(", ","]));
    client.open(&path, text, 1);
    let position = json!({"line": 5, "character": "let joined = \"a\" |> join(".len()});
    let help = at_document(&mut client, "textDocument/signatureHelp", &path, position);
    let signature = &help["signatures"][0];
    assert_eq!(signature["label"], json!("fn join(a: string, b: string): string"), "{help}");
    assert_eq!(signature["documentation"]["value"], json!("Joins."), "{help}");
    assert_eq!(help["activeParameter"], json!(1), "the piped value is the first argument: {help}");
    assert_eq!(signature["parameters"][1]["label"], json!([19, 28]), "`b: string`: {help}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn inlay_hints_show_the_types_of_a_function_in_the_range() {
    let dir = TempDir::new("inlay");
    let text = "fn twice(n)\n  let two = 2\n  n * two\nend\n\nfn thrice(n)\n  n * 3\nend\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 4, "character": 0}});
    let params = json!({"textDocument": {"uri": uri_of(&path)}, "range": range});
    let hints = client.request("textDocument/inlayHint", params)["result"].clone();
    let wanted = json!([
        {"position": {"line": 0, "character": 10}, "label": ": int", "kind": 1},
        {"position": {"line": 0, "character": 11}, "label": ": int", "kind": 1},
    ]);
    assert_eq!(hints, wanted);
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn document_colors_are_exact_and_a_picked_color_is_a_literal() {
    let dir = TempDir::new("colors");
    let text = "let solid = #ff8000\nlet clear = #00000040\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let document = json!({"uri": uri_of(&path)});
    let colors = client.request("textDocument/documentColor", json!({"textDocument": document}))["result"].clone();
    assert_eq!(colors[0]["color"], json!({"red": 1.0, "green": 128.0 / 255.0, "blue": 0.0, "alpha": 1.0}), "{colors}");
    assert_eq!(colors[0]["range"]["start"], json!({"line": 0, "character": 12}));
    assert_eq!(colors[0]["range"]["end"], json!({"line": 0, "character": 19}));
    assert_eq!(colors[1]["color"]["alpha"], json!(64.0 / 255.0), "{colors}");
    assert_eq!(colors.as_array().map(Vec::len), Some(2));
    // The editor gives the same color back as the same literal.
    for (i, literal) in ["#ff8000", "#00000040"].iter().enumerate() {
        let params = json!({"textDocument": document, "range": colors[i]["range"], "color": colors[i]["color"]});
        let picked = client.request("textDocument/colorPresentation", params);
        assert_eq!(picked["result"], json!([{"label": literal}]));
    }
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn rename_edits_every_file_of_the_project_and_refuses_with_a_reason() {
    let dir = TempDir::new("rename");
    let shapes = dir.write("geo/shapes.kl", "pub fn area(side: int): int\n  side * side\nend\n");
    let text = "import \"geo\"\n\nfn f(box: {size: int}): string\n  \"ä {geo.area(box.size)}\"\nend\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    let capabilities = client.initialize(&[])["result"]["capabilities"].clone();
    assert_eq!(capabilities["renameProvider"], json!({"prepareProvider": true}));
    client.open(&path, text, 1);
    let place = |needle: &str| json!({"textDocument": {"uri": uri_of(&path)}, "position": at(text, needle)});

    let prepared = client.request("textDocument/prepareRename", place("area(box"));
    assert_eq!(prepared["result"]["placeholder"], json!("area"), "{prepared}");
    let start = json!({"line": 3, "character": "  \"ä {geo.".chars().count()});
    assert_eq!(prepared["result"]["range"]["start"], start, "{prepared}");
    let mut params = place("area(box");
    params["newName"] = json!("surface");
    let changes = client.request("textDocument/rename", params.clone())["result"]["changes"].clone();
    assert_eq!(changes.as_object().map(|c| c.len()), Some(2), "{changes}");
    assert_eq!(changes[uri_of(&path)][0]["range"], prepared["result"]["range"], "{changes}");
    let declared = json!([{"range": {"start": {"line": 0, "character": 7}, "end": {"line": 0, "character": 11}}, "newText": "surface"}]);
    assert_eq!(changes[uri_of(&shapes)], declared);

    // A record field: refused before the user types a name.
    let refused = client.request("textDocument/prepareRename", place("size)"));
    let message = refused["error"]["message"].as_str().unwrap_or_default().to_string();
    assert!(message.starts_with("E0038: cannot rename the record field `size`"), "{refused}");
    params["newName"] = json!("end");
    let invalid = client.request("textDocument/rename", params.clone());
    assert!(invalid["error"]["message"].as_str().is_some_and(|m| m.starts_with("E0039")), "{invalid}");
    // The unsaved text counts: it has an error now.
    client.change(&path, &format!("{text}let broken: int = \"\"\n"), 2);
    params["newName"] = json!("surface");
    let errors = client.request("textDocument/rename", params);
    assert!(errors["error"]["message"].as_str().is_some_and(|m| m.starts_with("E0037")), "{errors}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn formatting_edits_the_unsaved_text_and_leaves_a_broken_one() {
    let dir = TempDir::new("formatting");
    let path = dir.write("main.kl", "let saved = 1\n");
    let mut client = Client::start(&dir.cache());
    let capabilities = client.initialize(&[])["result"]["capabilities"].clone();
    assert_eq!(capabilities["documentFormattingProvider"], json!(true));
    client.open(&path, "let a = \"ä𝄞\"  ..\"b\"\nfn f()\na\nend\n", 1);
    let params = json!({"textDocument": {"uri": uri_of(&path)}, "options": {"tabSize": 8, "insertSpaces": false}});
    let edits = client.request("textDocument/formatting", params.clone())["result"].clone();
    let edit = |from: (u32, u32), to: (u32, u32), text: &str| {
        let position = |(line, character)| json!({"line": line, "character": character});
        json!({"range": {"start": position(from), "end": position(to)}, "newText": text})
    };
    // Columns count UTF-16 units: the clef is two.
    let wanted = json!([
        edit((0, 13), (0, 15), " "),
        edit((0, 17), (0, 17), " "),
        edit((0, 20), (1, 0), "\n\n"),
        edit((1, 6), (2, 0), "\n  "),
    ]);
    assert_eq!(edits, wanted, "the options of the editor change nothing");
    client.change(&path, "let  a = \n", 2);
    assert_eq!(client.request("textDocument/formatting", params)["result"], json!([]));
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn hover_on_nothing_is_null() {
    let dir = TempDir::new("hover_none");
    let text = "let total = 1\n\n--- \n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let hover = at_document(&mut client, "textDocument/hover", &path, json!({"line": 2, "character": 0}));
    assert_eq!(hover, Value::Null);
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn definition_is_a_location_in_the_same_or_another_file() {
    let dir = TempDir::new("definition");
    let cards = dir.write("cards/cards.kl", "pub enum Tone\n  Calm\n  Loud\nend\n");
    let text = "import \"cards\"\n\nfn twice(n: int): int\n  n * 2\nend\n\n\
                let tone: cards.Tone = cards.Calm\nlet again = twice(2)\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let definition =
        |client: &mut Client, needle: &str| at_document(client, "textDocument/definition", &path, at(text, needle));
    // A function of the same file: its name.
    let twice = definition(&mut client, "twice(2)");
    assert_eq!(twice["uri"], json!(uri_of(&path)));
    assert_eq!(twice["range"]["start"], json!({"line": 2, "character": 3}), "{twice}");
    // A variant of an enum of another file of the project: its name in that file.
    let calm = definition(&mut client, "Calm");
    assert_eq!(calm["uri"], json!(uri_of(&cards)));
    assert_eq!(calm["range"]["start"], json!({"line": 1, "character": 2}), "{calm}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn definition_of_an_intrinsic_or_a_built_in_is_null_and_says_why() {
    let dir = TempDir::new("definition_builtin");
    let text =
        "import \"std/str\"\n\ncomponent Pad()\n  Box { Text { text = str.trim(\"x\") } }\nend\n\nlet n = print(1)\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let trim = at_document(&mut client, "textDocument/definition", &path, at(text, "trim("));
    assert_eq!(trim, Value::Null);
    assert_eq!(shown(&mut client), "`str.trim` is built into Kachel and has no source; hover shows its documentation");
    let function = at_document(&mut client, "textDocument/definition", &path, at(text, "print(1)"));
    assert_eq!(function, Value::Null);
    assert_eq!(shown(&mut client), "`print` is a built-in function and has no source; hover shows its documentation");
    let element = at_document(&mut client, "textDocument/definition", &path, at(text, "Box {"));
    assert_eq!(element, Value::Null);
    assert_eq!(shown(&mut client), "`Box` is a built-in element and has no source; hover shows its documentation");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn references_follow_the_unsaved_buffer_with_and_without_the_declaration() {
    let dir = TempDir::new("references");
    let saved = "fn twice(n: int): int\n  n * 2\nend\n\nlet a = twice(1)\n";
    let path = dir.write("main.kl", saved);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, saved, 1);
    // The unsaved buffer adds a use: the references are those of the buffer, not of the disk.
    let unsaved = format!("{saved}let b = twice(2)\n");
    client.change(&path, &unsaved, 2);
    let with = |client: &mut Client, declaration: bool| {
        client.request(
            "textDocument/references",
            json!({
                "textDocument": {"uri": uri_of(&path)},
                "position": at(&unsaved, "twice(1)"),
                "context": {"includeDeclaration": declaration},
            }),
        )["result"]
            .as_array()
            .expect("locations")
            .clone()
    };
    let all = with(&mut client, true);
    let lines: Vec<i64> = all.iter().map(|l| l["range"]["start"]["line"].as_i64().expect("a line")).collect();
    assert_eq!(lines, vec![0, 4, 5], "the declaration and both uses: {all:?}");
    let uses = with(&mut client, false);
    let lines: Vec<i64> = uses.iter().map(|l| l["range"]["start"]["line"].as_i64().expect("a line")).collect();
    assert_eq!(lines, vec![4, 5], "without the declaration: {uses:?}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn references_of_a_component_and_of_an_enum_through_annotations() {
    let dir = TempDir::new("references_types");
    let cards = dir.write(
        "cards/cards.kl",
        "pub enum Tone\n  Calm\n  Loud\nend\n\n\
         pub component Card({title}: {title: string})\n  Text {text = title}\nend\n",
    );
    let text =
        "import \"cards\"\n\nlet tone: cards.Tone = cards.Calm\n\ncomponent Bar()\n  cards.Card {title = \"a\"}\nend\n";
    let main = dir.write("main.kl", text);
    let card_text = fs::read_to_string(&cards).expect("the file");
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&main, text, 1);
    let in_main = |client: &mut Client, file: &Path, file_text: &str, needle: &str| {
        let locations = client.request(
            "textDocument/references",
            json!({
                "textDocument": {"uri": uri_of(file)},
                "position": at(file_text, needle),
                "context": {"includeDeclaration": true},
            }),
        )["result"]
            .as_array()
            .expect("locations")
            .clone();
        locations.iter().filter(|l| l["uri"] == json!(uri_of(&main))).count()
    };
    // The enum: the annotation `cards.Tone` and the variant's type are uses in the main file.
    assert!(in_main(&mut client, &cards, &card_text, "Tone") >= 1, "the annotation is a reference");
    // The component: its use `cards.Card` in the main file.
    assert!(in_main(&mut client, &cards, &card_text, "Card") >= 1, "the element is a reference");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn document_symbol_lists_the_items_with_their_variants_and_tests() {
    let dir = TempDir::new("document_symbol");
    let text = "fn twice(n: int): int\n  n * 2\nend\n\nenum Mode\n  Dark\n  Light(level: int)\nend\n\n\
                component Pad()\n  Box {}\nend\n\n\
                let total = twice(2)\n\ntest \"doubles\"\n  assert(twice(1) == 2)\nend\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let response = client.request("textDocument/documentSymbol", json!({"textDocument": {"uri": uri_of(&path)}}));
    let symbols = response["result"].as_array().expect("symbols").clone();
    let names: Vec<(&str, i64)> =
        symbols.iter().map(|s| (s["name"].as_str().expect("a name"), s["kind"].as_i64().expect("a kind"))).collect();
    assert_eq!(names, vec![("twice", 12), ("Mode", 10), ("Pad", 5), ("total", 13), ("doubles", 6)], "{symbols:?}");
    let mode = &symbols[1];
    let variants: Vec<(&str, i64)> = mode["children"]
        .as_array()
        .expect("variants")
        .iter()
        .map(|v| (v["name"].as_str().expect("a name"), v["kind"].as_i64().expect("a kind")))
        .collect();
    assert_eq!(variants, vec![("Dark", 22), ("Light", 22)]);
    // The selection is the name, inside the range of the whole item.
    assert_eq!(mode["selectionRange"]["start"], json!({"line": 4, "character": 5}));
    assert_eq!(mode["range"]["start"], json!({"line": 4, "character": 0}));
    assert_eq!(mode["range"]["end"]["line"], json!(7));
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn workspace_symbol_matches_letters_in_order_over_the_projects_only() {
    let dir = TempDir::new("workspace_symbol");
    let text = "import \"std/str\"\n\nfn twice(n: int): int\n  n * 2\nend\n\nenum Mode\n  Dark\nend\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let search = |client: &mut Client, query: &str| {
        client.request("workspace/symbol", json!({"query": query}))["result"].as_array().expect("symbols").clone()
    };
    // `twc` is a subsequence of `twice`, in any case.
    let found = search(&mut client, "TWC");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["name"], json!("twice"));
    assert_eq!(found[0]["kind"], json!(12));
    assert_eq!(found[0]["location"]["uri"], json!(uri_of(&path)));
    // A variant names its enum as the container.
    let dark = search(&mut client, "dark");
    assert_eq!(dark.len(), 1, "{dark:?}");
    assert_eq!(dark[0]["kind"], json!(22));
    assert_eq!(dark[0]["containerName"], json!("Mode"));
    // Nothing of the embedded standard packages: every location is a file of the project.
    let everything = search(&mut client, "");
    let root = format!("file://{}/", dir.0.display());
    assert!(
        everything.iter().all(|s| s["location"]["uri"].as_str().is_some_and(|u| u.starts_with(&root))),
        "{everything:?}"
    );
    assert!(search(&mut client, "trim").is_empty(), "a standard function is not a symbol of the project");
    assert_eq!(client.shutdown().code(), Some(0));
}

/// The file name and the text of the first file of an embedded package, as the binary has them.
fn embedded_file(package: &str) -> (&'static str, &'static str) {
    let found = kachel_std::PACKAGES.iter().find(|p| p.path == package).expect("an embedded package");
    found.files[0]
}

#[test]
fn definition_into_a_standard_package_opens_a_read_only_file_with_its_text() {
    let dir = TempDir::new("std_definition");
    let text = "import \"std/str\"\n\nlet empty = str.is_empty(\"\")\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let definition = at_document(&mut client, "textDocument/definition", &path, at(text, "is_empty"));
    let uri = definition["uri"].as_str().expect("a location in the standard package").to_string();
    let file = PathBuf::from(uri.strip_prefix("file://").expect("a file uri"));
    // The file is `std/str/str.kl` in the cache directory of the server, with the embedded text.
    let (name, embedded) = embedded_file("std/str");
    assert!(file.starts_with(dir.cache()), "{uri}");
    assert!(file.ends_with(format!("std/str/{name}")), "{uri}");
    assert_eq!(fs::read_to_string(&file).expect("the file is written"), embedded);
    assert!(fs::metadata(&file).expect("metadata").permissions().readonly(), "{uri} is read-only");
    // The name of `is_empty` in its declaration.
    let declared = at(embedded, "pub fn is_empty");
    let name = json!({"line": declared["line"], "character": declared["character"].as_u64().expect("a column") + 7});
    assert_eq!(definition["range"]["start"], name, "{definition}");
    // Opening the file gives it no diagnostics: nothing is published for it before the hover answers.
    client.open(&file, embedded, 1);
    let hover = at_document(&mut client, "textDocument/hover", &file, at(embedded, "is_empty(s"));
    let shown_hover = hover["contents"]["value"].as_str().unwrap_or_else(|| panic!("a hover in the file: {hover}"));
    assert!(shown_hover.contains("is_empty(s: string): bool"), "{shown_hover}");
    assert!(
        !client
            .pending
            .iter()
            .any(|m| m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == json!(uri)),
        "no diagnostics for the embedded file"
    );
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn an_unwritable_cache_directory_gives_null_and_says_why() {
    let dir = TempDir::new("std_unwritable");
    // The cache directory is below a file: it cannot be created.
    let blocked = dir.write("blocked", "a file, not a directory\n");
    let text = "import \"std/str\"\n\nlet empty = str.is_empty(\"\")\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&blocked.join("cache"));
    client.initialize(&[]);
    client.open(&path, text, 1);
    let definition = at_document(&mut client, "textDocument/definition", &path, at(text, "is_empty"));
    assert_eq!(definition, Value::Null);
    let message = shown(&mut client);
    assert!(message.contains("the standard package cannot be opened"), "{message}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn references_of_a_standard_function_include_its_declaration_in_the_cache() {
    let dir = TempDir::new("std_references");
    let text = "import \"std/str\"\n\nlet empty = str.is_empty(\"\")\n";
    let path = dir.write("main.kl", text);
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&path, text, 1);
    let request = |client: &mut Client, declaration: bool| {
        let params = json!({
            "textDocument": {"uri": uri_of(&path)},
            "position": at(text, "is_empty"),
            "context": {"includeDeclaration": declaration},
        });
        client.request("textDocument/references", params)["result"].as_array().expect("an array").clone()
    };
    let with = request(&mut client, true);
    let without = request(&mut client, false);
    assert!(with.iter().any(|l| l["uri"].as_str().is_some_and(|u| u.ends_with("std/str/str.kl"))), "{with:?}");
    assert_eq!(with.len(), without.len() + 1, "the declaration is the one more: {with:?}");
    assert!(without.iter().all(|l| l["uri"] == json!(uri_of(&path))), "{without:?}");
    assert_eq!(client.shutdown().code(), Some(0));
}

#[test]
fn package_state_is_known_to_the_editor() {
    let dir = TempDir::new("package_state");
    // Saved: the package `theme` with its pub state, a pub derived value, a state of the package and a local state.
    let theme = "--- Whether the dark colors are used.\npub state dark = true\n\n\
                 --- The name of the scheme in use.\npub derived name = if dark then \"dark\" else \"light\" end\n\n\
                 state turns = 0\n\nlocal state hidden = 0\n\n\
                 --- Turns the theme.\npub fn turn()\n  dark = not dark\n  turns += 1\nend\n";
    let theme_path = dir.write("theme/theme.kl", theme);
    // Unsaved: the entry point reads the pub state of `theme` in a function.
    let saved = "import \"theme\"\n\npub fn main()\n  print(1)\nend\n";
    let main_path = dir.write("main.kl", saved);
    let text = "import \"theme\"\n\npub fn main()\n  print(1)\nend\n\nfn show(): bool\n  theme.dark\nend\n";
    let mut client = Client::start(&dir.cache());
    client.initialize(&[]);
    client.open(&main_path, text, 1);
    client.open(&theme_path, theme, 1);

    // Hover on `theme.dark`: the keyword with the type, the doc comment and the package.
    let hover = at_document(&mut client, "textDocument/hover", &main_path, at(text, "dark\nend"));
    let hover = hover["contents"]["value"].as_str().unwrap_or_default().to_string();
    assert!(hover.contains("```kachel\nstate dark: bool\n```"), "{hover}");
    assert!(hover.contains("Whether the dark colors are used."), "{hover}");
    assert!(hover.contains("*theme*"), "{hover}");

    // Rename from the unsaved read: the declaration and the writes and reads of the other file, and the read here.
    let params =
        json!({"textDocument": {"uri": uri_of(&main_path)}, "position": at(text, "dark\nend"), "newName": "lit"});
    let changes = client.request("textDocument/rename", params)["result"]["changes"].clone();
    assert_eq!(changes.as_object().map(|c| c.len()), Some(2), "{changes}");
    assert_eq!(changes[uri_of(&main_path)].as_array().map(|e| e.len()), Some(1), "{changes}");
    let edits = changes[uri_of(&theme_path)].as_array().expect("the edits of the theme").clone();
    assert_eq!(edits.len(), 4, "{changes}");
    let declared = json!({"line": 1, "character": 10});
    assert!(edits.iter().any(|e| e["range"]["start"] == declared), "{changes}");

    // Completion after `theme.` in the unsaved text: the pub state and the pub derived value, not the rest of the package.
    let typed = format!("{text}\nfn more(): bool\n  theme.\nend\n");
    client.change(&main_path, &typed, 2);
    let mut position = at(&typed, "theme.\nend");
    position["character"] = json!(position["character"].as_u64().expect("a column") + "theme.".len() as u64);
    let members = at_document(&mut client, "textDocument/completion", &main_path, position);
    let items = members["items"].as_array().expect("a list").clone();
    let labels: Vec<&str> = items.iter().map(|i| i["label"].as_str().unwrap_or_default()).collect();
    assert!(labels.contains(&"dark") && labels.contains(&"name"), "{labels:?}");
    assert!(!labels.contains(&"turns") && !labels.contains(&"hidden"), "only what is pub: {labels:?}");
    let dark = items.iter().find(|i| i["label"] == "dark").expect("`dark`");
    assert_eq!(dark["kind"], json!(6), "a variable: {dark}");
    assert!(dark["detail"].as_str().is_some_and(|d| d.contains("state dark: bool")), "{dark}");

    // The outline of the theme: state and derived values are variables (13), the function keeps its kind.
    let response = client.request("textDocument/documentSymbol", json!({"textDocument": {"uri": uri_of(&theme_path)}}));
    let names: Vec<(&str, i64)> = response["result"]
        .as_array()
        .expect("symbols")
        .iter()
        .map(|s| (s["name"].as_str().expect("a name"), s["kind"].as_i64().expect("a kind")))
        .collect();
    assert_eq!(names, vec![("dark", 13), ("name", 13), ("turns", 13), ("hidden", 13), ("turn", 12)], "{response}");
    assert_eq!(client.shutdown().code(), Some(0));
}
