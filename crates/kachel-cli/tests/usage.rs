//! The command line of `kachel` (M8-01, #185): clap parses every command. Each command's `--help` lists its arguments
//! and exits with 0, the table below holds the behaviour that the change must keep (exit codes, E0010, E0019, the
//! combinations that are usage errors, the forms of a value), and `kachel completions` prints scripts that load in
//! bash, zsh and fish.

use std::path::PathBuf;
use std::process::{Command, Output};

fn kachel(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kachel")).args(args).output().expect("kachel runs")
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

/// Standard output and standard error together.
fn text(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

/// Every command with the arguments its `--help` must list (flags and positional arguments).
const COMMANDS: &[(&str, &[&str])] = &[
    ("check", &["--json", "PATH"]),
    (
        "run",
        &[
            "--json",
            "--backend",
            "--headless",
            "--snapshot",
            "--inspect-socket",
            "--no-reload",
            "--fake",
            "--fake-log",
            "PATH",
        ],
    ),
    (
        "render",
        &[
            "--component",
            "--backend",
            "--props",
            "--state",
            "--size",
            "--out",
            "--scale",
            "--background",
            "--fake",
            "--fake-log",
            "--advance",
            "--at",
            "--settle",
            "--json",
            "PATH",
        ],
    ),
    ("test", &["--json", "--backend", "--filter", "PATH"]),
    ("annotate", &["--pub", "--dry-run", "--json", "PATH"]),
    ("fmt", &["--check", "--json", "PATH"]),
    ("dump", &["--stage", "--function", "--json", "PATH"]),
    ("bench", &["--json", "--runs", "--backend", "--compile-only", "PATH"]),
    ("explain", &["CODE"]),
    ("query", &["--json", "--root", "type-at", "defs", "refs", "complete", "rename", "symbols"]),
    ("doc", &["--json", "guides", "guide", "NAME"]),
    ("inspect", &["--socket", "--pid", "--out", "--json", "METHOD"]),
    ("mcp", &["--attach", "--socket", "--headless", "--backend", "--fake", "--fake-log", "--no-reload"]),
    ("dbus", &["--json", "--interface", "--service", "--path", "--system", "--out", "--serve", "FILE.xml"]),
    ("completions", &["bash", "zsh", "fish"]),
];

#[test]
fn every_command_help_lists_its_arguments_and_exits_0() {
    for (command, names) in COMMANDS {
        let output = kachel(&[command, "--help"]);
        let shown = String::from_utf8_lossy(&output.stdout).into_owned();
        assert_eq!(code(&output), 0, "`{command} --help` exits 0: {}", text(&output));
        for name in names.iter() {
            assert!(shown.contains(name), "`{command} --help` lists `{name}`:\n{shown}");
        }
    }
}

#[test]
fn the_program_help_and_version() {
    let help = kachel(&["--help"]);
    assert_eq!(code(&help), 0, "`kachel --help` exits 0");
    let shown = String::from_utf8_lossy(&help.stdout).into_owned();
    for (command, _) in COMMANDS {
        assert!(shown.contains(command), "`kachel --help` lists `{command}`:\n{shown}");
    }
    let version = kachel(&["--version"]);
    assert_eq!(code(&version), 0);
    assert_eq!(String::from_utf8_lossy(&version.stdout), "kachel 0.1.0\n");
}

#[test]
fn a_bare_program_and_a_bare_query_are_usage_errors() {
    for args in [&[][..], &["query"][..]] {
        let output = kachel(args);
        assert_eq!(code(&output), 2, "`kachel {args:?}` is a usage error");
        assert!(text(&output).starts_with("error[E0024]: "), "{}", text(&output));
    }
}

/// Each row: the arguments, the exit code, and text the output must hold (or the empty string for none).
const BEHAVIOUR: &[(&[&str], i32, &str)] = &[
    // A mistyped flag, a missing value and a missing argument name the argument; the suggestion names the flag.
    (&["check", "--jsn", "x.kl"], 2, "--jsn"),
    (&["check", "--jsn", "x.kl"], 2, "'--json'"),
    (&["render", "x.kl", "--component"], 2, "--component"),
    (&["render", "x.kl", "--component", "Main", "--size", "10x10"], 2, "--out"),
    (&["check"], 2, "PATH"),
    (&["explain"], 2, "CODE"),
    (&["unknown"], 2, "E0024"),
    // The combinations that were usage errors stay exit 2 and name the arguments.
    (&["run", "--backend=both", "--inspect-socket", "s", "x.kl"], 2, "--inspect-socket"),
    (&["run", "--backend=both", "--fake-log", "f", "x.kl"], 2, "--fake-log"),
    (&["bench", "--compile-only", "--runs", "3", "x.kl"], 2, "--runs"),
    (&["mcp", "--attach", "1", "--headless", "x.kl"], 2, "--headless"),
    (&["mcp", "--socket", "s", "--attach", "1"], 2, "--attach"),
    (&["mcp", "--backend=jit"], 2, "--backend"),
    (&["mcp", "--backend=both", "--headless", "x.kl"], 2, "--backend"),
    (&["inspect", "--json"], 2, "METHOD"),
    (&["inspect", "ping", "status"], 2, "status"),
    // Values with a parser: the message says what is expected.
    (&["render", "x.kl", "--component", "Main", "--size", "abc", "--out", "o.png"], 2, "WxH"),
    (&["render", "x.kl", "--component", "Main", "--size", "10x10", "--out", "o.png", "--scale", "0"], 2, "--scale"),
    (
        &["render", "x.kl", "--component", "Main", "--size", "10x10", "--out", "o.png", "--background", "nocolour"],
        2,
        "--background",
    ),
    (&["bench", "--runs", "0", "x.kl"], 2, "--runs"),
    (&["mcp", "--attach", "abc"], 2, "--attach"),
    (&["completions", "tcsh"], 2, "tcsh"),
    // Kept exit codes of the driver errors: E0010 and E0019 are exit 1, `inspect screenshot` without `--out` too.
    (&["render", "x.kl", "--component", "Main", "--size", "10x10", "--out", "o.png", "--at", "5xs"], 1, "E0010"),
    (&["dump", "x.kl"], 1, "E0019"),
    (&["dump", "--stage=bogus", "x.kl"], 1, "E0019"),
    (&["inspect", "screenshot"], 1, "--out"),
    (&["explain", "E9999"], 1, "unknown code"),
    // Accepted forms: `--backend jit` with a space, a value that begins with `-`, and `--socket` with `--pid` (the
    // socket wins).
    (&["run", "--backend", "jit", "no-such-file.kl"], 1, "E0001"),
    (&["test", "--filter", "-x", "no-such-dir"], 1, ""),
    // A repeated single-value flag: the last one counts, and `--stage clif` is the same as `--stage=clif`.
    (&["run", "--backend=jit", "--backend=interp", "no-such-file.kl"], 1, "E0001"),
    (&["dump", "--stage", "clif", "no-such-file.kl"], 1, "E0001"),
    (&["inspect", "--socket", "/no/such/socket", "--pid", "1", "ping"], 1, ""),
];

#[test]
fn the_behaviour_table_holds() {
    for (args, expected, needle) in BEHAVIOUR {
        let output = kachel(args);
        let shown = text(&output);
        assert_eq!(code(&output), *expected, "`kachel {}` exit code; output:\n{shown}", args.join(" "));
        assert!(shown.contains(needle), "`kachel {}` names `{needle}`; output:\n{shown}", args.join(" "));
    }
}

#[test]
fn an_unknown_flag_is_not_a_value_of_the_flag_before() {
    // `--json` takes no value: the path after it is the path, with the same result in any order.
    let before = kachel(&["check", "--json", "no-such-file.kl"]);
    let after = kachel(&["check", "no-such-file.kl", "--json"]);
    assert_eq!(code(&before), 1);
    assert_eq!(code(&after), 1);
    assert_eq!(before.stdout, after.stdout, "flags before and after the path give the same report");
}

#[test]
fn an_error_of_clap_is_e0024_with_the_clap_text_and_no_leading_error_prefix() {
    let output = kachel(&["check", "--jsn", "x.kl"]);
    let shown = text(&output);
    assert!(shown.starts_with("error[E0024]: "), "{shown}");
    assert!(!shown.contains("error[E0024]: error:"), "{shown}");
    assert!(shown.contains("For more information"), "clap's own hint stays:\n{shown}");
}

const SHELLS: &[(&str, &[&str])] = &[("bash", &["-c"]), ("zsh", &["-f", "-c"]), ("fish", &["--no-config", "-c"])];

#[test]
fn the_completions_of_each_shell_load_without_an_error() {
    for (shell, flags) in SHELLS {
        let output = kachel(&["completions", shell]);
        assert_eq!(code(&output), 0, "`kachel completions {shell}` exits 0: {}", text(&output));
        assert!(!output.stdout.is_empty(), "`kachel completions {shell}` prints a script");
        let script: PathBuf = std::env::temp_dir().join(format!("kachel-completions-185.{shell}"));
        std::fs::write(&script, &output.stdout).expect("the script is written");
        let driver = match *shell {
            "bash" => format!("source '{}'", script.display()),
            "zsh" => format!("autoload -U compinit; compinit -D; source '{}'", script.display()),
            _ => format!("source '{}'", script.display()),
        };
        // The shell must be on the PATH: a missing shell fails the test, it is not skipped.
        let loaded = Command::new(shell)
            .args(*flags)
            .arg(driver)
            .output()
            .unwrap_or_else(|e| panic!("`{shell}` is on the PATH of the devshell: {e}"));
        let error = String::from_utf8_lossy(&loaded.stderr).into_owned();
        assert_eq!(code(&loaded), 0, "`{shell}` loads the completions: {error}");
        assert!(error.is_empty(), "`{shell}` loads the completions without a message: {error}");
    }
}

#[test]
fn completions_take_one_of_the_three_shells() {
    let output = kachel(&["completions"]);
    assert_eq!(code(&output), 2);
    assert!(text(&output).contains("<SHELL>"), "the missing argument is named: {}", text(&output));
    let help = kachel(&["completions", "--help"]);
    let shown = String::from_utf8_lossy(&help.stdout).into_owned();
    assert!(shown.contains("bash") && shown.contains("zsh") && shown.contains("fish"), "the three shells: {shown}");
}
